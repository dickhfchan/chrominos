//! The host side of `__host(op, ...args)`: DOM operations on the
//! [`Document`] (nodes are passed as arena indices), console output and
//! bookkeeping for dynamically inserted scripts.
//!
//! Each op validates its arguments and returns `null`/`undefined` on bad
//! input instead of panicking: script input is untrusted.

use crate::engine::HostValue;
use chrominos_css::selectors::{Selector, parse_selector_list};
use chrominos_css::tokenizer::tokenize;
use chrominos_dom::{Attribute, Document, NodeData, NodeId};
use chrominos_style::DomElement;
use std::collections::HashSet;
use std::fmt::Write as _;
use url::Url;

/// Local name of the element that stands in for a `DocumentFragment`.
pub(crate) const FRAGMENT: &str = "#document-fragment";

/// State shared by the host function and the script runner.
pub(crate) struct Host {
    pub doc: Document,
    pub base: Option<Url>,
    pub viewport: (f64, f64),
    /// Script elements that have started (HTML's "already started" flag).
    pub started: HashSet<NodeId>,
    /// Connected scripts inserted by script, waiting to run.
    pub pending: Vec<NodeId>,
    /// The script being run (`document.currentScript`).
    pub current_script: Option<NodeId>,
    /// Console messages and uncaught errors, in order.
    pub console: Vec<String>,
    /// Print console output to stderr as it happens.
    pub echo: bool,
    /// In-flight `fetch()` / `XMLHttpRequest` requests.
    net: crate::net::Requests,
    /// The latest navigation script asked for (performed by the embedder).
    pub navigation: Option<crate::Navigation>,
    /// Focus moved by script (`el.focus()`, `el.blur()` gives `Some(None)`).
    pub focus_request: Option<Option<NodeId>>,
    /// Whether script changed the document since this was last cleared.
    pub dirty: bool,
    /// The document's new URL after `history.pushState()` & co.
    pub url_change: Option<Url>,
    /// After load: responses are delivered when they arrive, not waited for.
    pub live: bool,
    /// Whether the document is in an `<iframe>`.
    pub framed: bool,
    pub parent_origin: Option<String>,
    /// The initial `window.name`.
    pub window_name: String,
    /// `postMessage` calls to other windows, not yet handed over.
    pub outbox: Vec<crate::OutMessage>,
    /// This context's id in [`crate::mail`]'s registry.
    pub ctx: u64,
    /// Set in a dedicated worker's context.
    pub worker: Option<crate::WorkerInit>,
    /// The workers this context started (`new Worker()`).
    pub workers: Vec<crate::worker::WorkerHandle>,
    /// The default time zone, overriding the system's ([`crate::ScriptOptions::time_zone`]).
    pub time_zone: Option<String>,
    /// Canvas bitmaps and decoded `<img>` images (FR-CANVAS-1).
    pub canvas: crate::canvas::Canvases,
    /// Lays the document out for geometry reads (FR-JS-5).
    pub layout: Option<crate::LayoutHandle>,
    /// The last layout, until the document changes or the task ends.
    laid_out: Option<Box<dyn crate::PageLayout>>,
    /// Scroll offsets script set on scroll containers this task
    /// (`scrollTop = …`), for the embedder to apply.
    pub scrolls: std::collections::HashMap<NodeId, (f32, f32)>,
}

impl Host {
    pub(crate) fn new(doc: Document, base: Option<Url>, viewport: (f64, f64), echo: bool) -> Self {
        Self { doc, base, viewport, started: HashSet::new(), pending: Vec::new(), current_script: None, console: Vec::new(), echo, net: crate::net::Requests::default(), navigation: None, focus_request: None, dirty: false, url_change: None, live: false, framed: false, parent_origin: None, window_name: String::new(), outbox: Vec::new(), ctx: 0, worker: None, workers: Vec::new(), time_zone: None, canvas: crate::canvas::Canvases::default(), layout: None, laid_out: None, scrolls: std::collections::HashMap::new() }
    }

    /// Drops the cached layout: the document, the viewport or a scroll
    /// position changed.
    pub(crate) fn forget_layout(&mut self) {
        self.laid_out = None;
    }

    /// The viewport's scroll position, `(0, 0)` without a layout provider.
    pub(crate) fn viewport_scroll(&self) -> (f32, f32) {
        self.layout.as_ref().map_or((0.0, 0.0), |l| l.0.viewport_scroll())
    }

    /// The document's current layout, laid out on first use after a
    /// change (images script decoded since are published first, so they
    /// size their boxes).
    fn laid_out(&mut self) -> Option<&dyn crate::PageLayout> {
        self.lay_out();
        self.laid_out.as_deref()
    }

    fn lay_out(&mut self) {
        if self.laid_out.is_none()
            && let Some(provider) = self.layout.clone()
        {
            self.canvas.flush(&mut self.doc);
            self.laid_out = Some(provider.0.layout(&self.doc, &self.scrolls));
        }
    }

    /// The `geom` op: an element's boxes as `[clientRects (x, y, w, h,
    /// …), offsetParent, offset[4], client[4], scroll[4]]`, null when it
    /// has none, undefined without a layout provider.
    fn geometry(&mut self, node: Option<NodeId>) -> HostValue {
        let Some(n) = node.filter(|&n| self.is_element(n) && self.is_connected(n)) else { return HostValue::Null };
        self.lay_out();
        let Some(layout) = self.laid_out.as_deref() else { return HostValue::Undefined };
        let Some(b) = layout.element(&self.doc, n) else { return HostValue::Null };
        let nums = |v: &[f32]| HostValue::Array(v.iter().map(|&x| HostValue::Number(f64::from(x))).collect());
        let rects: Vec<f32> = b.client_rects.iter().flatten().copied().collect();
        HostValue::Array(vec![
            nums(&rects),
            b.offset_parent.map_or(HostValue::Null, |p| HostValue::Number(p.index() as f64)),
            nums(&b.offset),
            nums(&b.client),
            nums(&b.scroll),
        ])
    }

    /// The id of a worker this context started, from script.
    fn owned_worker(&self, v: Option<&HostValue>) -> Option<u64> {
        let id = num_id(v)?;
        self.workers.iter().any(|w| w.ctx == id).then_some(id)
    }

    /// Whether a `fetch()` or `XMLHttpRequest` is still in flight.
    pub(crate) fn net_busy(&self) -> bool {
        self.net.busy()
    }

    /// See [`crate::net::Requests::worth_waiting`].
    pub(crate) fn net_worth_waiting(&self, hold: std::time::Duration) -> bool {
        self.net.busy() && self.net.worth_waiting(hold)
    }

    pub(crate) fn log(&mut self, line: String) {
        if self.echo {
            // With the messaging trace on, say which context logged it.
            if crate::mail::tracing() {
                if crate::mail::tracing() {
                    eprintln!("[js {}] (ctx {}) {line}", crate::mail::clock(), self.ctx);
                } else {
                    eprintln!("[js] (ctx {}) {line}", self.ctx);
                }
            } else {
                eprintln!("[js] {line}");
            }
        }
        self.console.push(line);
    }

    fn node(&self, v: Option<&HostValue>) -> Option<NodeId> {
        let n = v?.as_number()?;
        if n < 0.0 || n.fract() != 0.0 {
            return None;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        self.doc.node_id(n as usize)
    }

    fn is_element(&self, n: NodeId) -> bool {
        self.doc.node(n).as_element().is_some()
    }

    fn is_connected(&self, n: NodeId) -> bool {
        self.doc.is_inclusive_ancestor(self.doc.root(), n)
    }

    /// Runs one op.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn call(&mut self, op: &str, args: &[HostValue]) -> HostValue {
        let arg = |i: usize| args.get(i);
        let s = |i: usize| args.get(i).map(|v| v.as_str().into_owned()).unwrap_or_default();
        let id = |n: NodeId| HostValue::Number(n.index() as f64);
        let opt = |n: Option<NodeId>| n.map_or(HostValue::Null, id);
        let ids = |v: Vec<NodeId>| HostValue::Array(v.into_iter().map(id).collect());
        if matches!(op, "insert" | "remove" | "setAttr" | "removeAttr" | "setTextContent" | "setInnerHTML" | "touch" | "imgTake" | "imgBytes" | "imgDrop") {
            self.dirty |= !op.starts_with("img");
            self.laid_out = None;
        }
        match op {
            "documentElement" => opt(self.doc.document_element()),
            "head" => opt(self.doc.find_element("head")),
            "body" => opt(self.doc.body()),
            "byId" => {
                let want = s(0);
                opt(self.doc.descendants(self.doc.root()).find(|&n| self.doc.node(n).as_element().and_then(|e| e.id()) == Some(&want)))
            }
            "qsa" => {
                let (Some(scope), Some(sels)) = (self.node(arg(0)), parse_selectors(&s(1))) else { return HostValue::Null };
                ids(self
                    .doc
                    .descendants(scope)
                    .filter(|&n| n != scope && self.is_element(n) && sels.iter().any(|sel| sel.matches(DomElement::new(&self.doc, n))))
                    .collect())
            }
            "matches" => {
                let (Some(n), Some(sels)) = (self.node(arg(0)), parse_selectors(&s(1))) else { return HostValue::Null };
                HostValue::Bool(self.is_element(n) && sels.iter().any(|sel| sel.matches(DomElement::new(&self.doc, n))))
            }
            "type" => match self.node(arg(0)).map(|n| &self.doc.node(n).data) {
                Some(NodeData::Element(e)) if e.local_name == FRAGMENT => HostValue::Number(11.0),
                Some(NodeData::Element(_)) => HostValue::Number(1.0),
                Some(NodeData::Text(_)) => HostValue::Number(3.0),
                Some(NodeData::Comment(_)) => HostValue::Number(8.0),
                Some(NodeData::Document) => HostValue::Number(9.0),
                Some(NodeData::Doctype { .. }) => HostValue::Number(10.0),
                None => HostValue::Null,
            },
            "name" => match self.node(arg(0)).map(|n| &self.doc.node(n).data) {
                Some(NodeData::Element(e)) => HostValue::String(e.local_name.clone()),
                Some(NodeData::Doctype { name }) => HostValue::String(name.clone()),
                _ => HostValue::Null,
            },
            "parent" => opt(self.node(arg(0)).and_then(|n| self.doc.node(n).parent())),
            "children" => self.node(arg(0)).map_or(HostValue::Null, |n| ids(self.doc.children(n).collect())),
            "create" => {
                let name = s(0).to_ascii_lowercase();
                if name.is_empty() || name.contains(|c: char| c.is_ascii_whitespace() || c == '<' || c == '>') {
                    return HostValue::Null;
                }
                id(self.doc.create_element(&name, Vec::new()))
            }
            "fragment" => id(self.doc.create_element(FRAGMENT, Vec::new())),
            "text" => id(self.doc.create_text(&s(0))),
            "comment" => id(self.doc.create_comment(&s(0))),
            "insert" => {
                // insert(parent, child, reference|null) — appends when the
                // reference is null.
                let (Some(p), Some(c)) = (self.node(arg(0)), self.node(arg(1))) else { return HostValue::Bool(false) };
                let reference = self.node(arg(2));
                if self.doc.is_inclusive_ancestor(c, p) || matches!(self.doc.node(c).data, NodeData::Document) {
                    return HostValue::Bool(false); // HierarchyRequestError
                }
                let moved: Vec<NodeId> = if self.doc.node(c).as_element().is_some_and(|e| e.local_name == FRAGMENT) {
                    self.doc.children(c).collect()
                } else {
                    vec![c]
                };
                for n in &moved {
                    self.doc.insert_before(p, *n, reference);
                }
                for n in moved {
                    self.queue_scripts(n);
                }
                HostValue::Bool(true)
            }
            "remove" => {
                if let Some(n) = self.node(arg(0)) {
                    self.doc.detach(n);
                }
                HostValue::Undefined
            }
            "getAttr" => match self.node(arg(0)).and_then(|n| self.doc.node(n).as_element()) {
                Some(e) => e.attr(&s(1).to_ascii_lowercase()).map_or(HostValue::Null, |v| HostValue::String(v.to_owned())),
                None => HostValue::Null,
            },
            "setAttr" => {
                if let Some(n) = self.node(arg(0))
                    && let NodeData::Element(e) = self.doc.data_mut(n)
                {
                    e.set_attr(&s(1).to_ascii_lowercase(), &s(2));
                }
                HostValue::Undefined
            }
            "removeAttr" => {
                if let Some(n) = self.node(arg(0))
                    && let NodeData::Element(e) = self.doc.data_mut(n)
                {
                    e.remove_attr(&s(1).to_ascii_lowercase());
                }
                HostValue::Undefined
            }
            "attrs" => match self.node(arg(0)).and_then(|n| self.doc.node(n).as_element()) {
                Some(e) => HostValue::Array(
                    e.attributes.iter().flat_map(|a| [HostValue::String(a.name.clone()), HostValue::String(a.value.clone())]).collect(),
                ),
                None => HostValue::Null,
            },
            "textContent" => match self.node(arg(0)) {
                Some(n) => match &self.doc.node(n).data {
                    NodeData::Text(t) | NodeData::Comment(t) => HostValue::String(t.clone()),
                    NodeData::Element(_) => HostValue::String(self.doc.text_content(n)),
                    _ => HostValue::Null,
                },
                None => HostValue::Null,
            },
            "setTextContent" => {
                if let Some(n) = self.node(arg(0)) {
                    let text = s(1);
                    match self.doc.data_mut(n) {
                        NodeData::Text(t) | NodeData::Comment(t) => *t = text,
                        NodeData::Element(_) => {
                            self.remove_children(n);
                            if !text.is_empty() {
                                let t = self.doc.create_text(&text);
                                self.doc.append_child(n, t);
                            }
                        }
                        _ => {}
                    }
                }
                HostValue::Undefined
            }
            "innerHTML" => self.node(arg(0)).map_or(HostValue::Null, |n| {
                let mut out = String::new();
                for c in self.doc.children(n).collect::<Vec<_>>() {
                    serialize(&self.doc, c, &mut out);
                }
                HostValue::String(out)
            }),
            "outerHTML" => self.node(arg(0)).map_or(HostValue::Null, |n| {
                let mut out = String::new();
                serialize(&self.doc, n, &mut out);
                HostValue::String(out)
            }),
            "setInnerHTML" => {
                if let Some(n) = self.node(arg(0))
                    && self.is_element(n)
                {
                    self.remove_children(n);
                    for c in self.parse_fragment(&s(1)) {
                        self.doc.append_child(n, c);
                    }
                }
                HostValue::Undefined
            }
            "parseFragment" => {
                // A fragment holding the parsed nodes (insertAdjacentHTML,
                // outerHTML setter, document.write).
                let f = self.doc.create_element(FRAGMENT, Vec::new());
                for c in self.parse_fragment(&s(0)) {
                    self.doc.append_child(f, c);
                }
                id(f)
            }
            "clone" => self.node(arg(0)).map_or(HostValue::Null, |n| {
                let deep = arg(1).is_some_and(HostValue::truthy);
                id(clone_node(&mut self.doc, n, deep))
            }),
            "currentScript" => opt(self.current_script),
            "log" => {
                let level = s(0);
                let msg = s(1);
                self.log(format!("console.{level}: {msg}"));
                HostValue::Undefined
            }
            "navigate" => {
                if let Ok(u) = Url::parse(&s(0)) {
                    self.navigation = Some(crate::Navigation::Url(u));
                }
                HostValue::Undefined
            }
            "setUrl" => {
                if let Ok(u) = Url::parse(&s(0)) {
                    self.base = Some(u.clone());
                    self.url_change = Some(u);
                }
                HostValue::Undefined
            }
            "submitForm" => {
                if let Some(n) = self.node(arg(0)) {
                    self.navigation = Some(crate::Navigation::SubmitForm(n));
                }
                HostValue::Undefined
            }
            "focus" => {
                self.focus_request = Some(self.node(arg(0)));
                HostValue::Undefined
            }
            "url" => HostValue::String(self.base.as_ref().map_or_else(|| "about:blank".to_owned(), ToString::to_string)),
            "ua" => HostValue::String(chrominos_net::USER_AGENT.to_owned()),
            "viewport" => HostValue::Array(vec![HostValue::Number(self.viewport.0), HostValue::Number(self.viewport.1)]),
            "resolve" => {
                let href = s(0);
                let base = self.base.clone();
                match base.as_ref().map_or_else(|| Url::parse(&href), |b| b.join(&href)) {
                    Ok(u) => HostValue::String(u.to_string()),
                    Err(_) => HostValue::Null,
                }
            }
            "netStart" => self.net.start(self.base.as_ref(), args),
            "netTake" => self.net.take(self.base.as_ref(), args),
            "netReady" => self.net.ready(args),
            "framed" => HostValue::Bool(self.framed),
            op if op.starts_with("crypto") => crate::crypto::call(op, args),
            "parentOrigin" => self.parent_origin.clone().map_or(HostValue::Null, HostValue::String),
            "windowName" => HostValue::String(self.window_name.clone()),
            // ---- workers and transferred ports (see crate::mail) ----
            "isWorker" => HostValue::Bool(self.worker.is_some()),
            "workerName" => HostValue::String(self.worker.as_ref().map(|w| w.name.clone()).unwrap_or_default()),
            // workerStart(url, source|null, name): the new worker's id.
            "workerStart" => {
                crate::mail::trace(|| format!("ctx {} {op} {:?}", self.ctx, args.iter().map(|a| a.as_str().chars().take(160).collect::<String>()).collect::<Vec<_>>()));
                let Ok(url) = Url::parse(&s(0)) else { return HostValue::Null };
                let source = arg(1).filter(|v| !matches!(v, HostValue::Null | HostValue::Undefined)).map(|v| v.as_str().into_owned());
                let ctx = crate::mail::new_context();
                self.workers.push(crate::worker::WorkerHandle::spawn(self.ctx, ctx, url, source, s(2), self.echo));
                HostValue::Number(ctx as f64)
            }
            "workerPost" => {
                crate::mail::trace(|| format!("ctx {} {op} {:?}", self.ctx, args.iter().map(|a| a.as_str().chars().take(160).collect::<String>()).collect::<Vec<_>>()));
                if let Some(ctx) = self.owned_worker(arg(0)) {
                    crate::mail::send(ctx, crate::mail::Mail::FromOwner(s(1)));
                }
                HostValue::Undefined
            }
            "workerTerminate" => {
                crate::mail::trace(|| format!("ctx {} terminates worker {:?}", self.ctx, num_id(arg(0))));
                if let Some(ctx) = self.owned_worker(arg(0)) {
                    self.workers.retain(|w| w.ctx != ctx); // dropping the handle ends the worker
                }
                HostValue::Undefined
            }
            // In a worker: `postMessage()` to the owner, `close()`.
            "ownerPost" => {
                crate::mail::trace(|| format!("ctx {} {op} {:?}", self.ctx, args.iter().map(|a| a.as_str().chars().take(160).collect::<String>()).collect::<Vec<_>>()));
                if let Some(w) = &self.worker {
                    crate::mail::send(w.owner, crate::mail::Mail::FromWorker(self.ctx, s(0)));
                }
                HostValue::Undefined
            }
            "workerClose" => {
                if self.worker.is_some() {
                    crate::mail::end_context(self.ctx);
                }
                HostValue::Undefined
            }
            // importScripts(): the script's text, fetched synchronously.
            "importScript" => match Url::parse(&s(0)).ok().map(|u| crate::fetch(&u)) {
                Some(Ok(text)) => HostValue::String(text),
                _ => HostValue::Null,
            },
            // A line for the `CHROMINOS_MSG_LOG` trace from the prelude.
            "msgTrace" => {
                crate::mail::trace(|| format!("ctx {} {}", self.ctx, s(0)));
                HostValue::Undefined
            }
            "portChannel" => HostValue::Number(crate::mail::new_channel(self.ctx) as f64),
            "portRelease" | "portAdopt" | "portPost" | "portClose" => {
                crate::mail::trace(|| format!("ctx {} {op} {:?}", self.ctx, args.iter().map(|a| a.as_str().chars().take(160).collect::<String>()).collect::<Vec<_>>()));
                let (Some(channel), Some(end)) = (num_id(arg(0)), num_id(arg(1)).or(Some(0))) else { return HostValue::Undefined };
                let end = u8::from(end == 1);
                match op {
                    "portRelease" => crate::mail::release(channel, end),
                    "portAdopt" => crate::mail::adopt(channel, end, self.ctx),
                    "portPost" => crate::mail::post(channel, end, s(2)),
                    _ => crate::mail::close(channel),
                }
                HostValue::Undefined
            }
            // Time zones for `Intl.DateTimeFormat` (from the system's tz
            // database, through jiff).
            "tzDefault" => HostValue::String(match &self.time_zone {
                Some(tz) => tz.clone(),
                None => jiff::tz::TimeZone::system().iana_name().unwrap_or("UTC").to_owned(),
            }),
            // tzCanon(name): the zone's IANA name as the database spells
            // it (case-insensitive lookup), or null.
            "tzCanon" => match jiff::tz::TimeZone::get(&s(0)) {
                Ok(tz) => tz.iana_name().map_or(HostValue::Null, |n| HostValue::String(n.to_owned())),
                Err(_) => HostValue::Null,
            },
            // tzInfo(name, epochMs): [offset seconds, is DST, abbreviation].
            "tzInfo" => {
                let tz = jiff::tz::TimeZone::get(&s(0)).unwrap_or(jiff::tz::TimeZone::UTC);
                let ms = arg(1).and_then(HostValue::as_number).unwrap_or(0.0);
                #[allow(clippy::cast_possible_truncation)]
                let ts = jiff::Timestamp::from_millisecond(ms.clamp(-8.64e15, 8.64e15) as i64).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
                let info = tz.to_offset_info(ts);
                HostValue::Array(vec![
                    HostValue::Number(f64::from(info.offset().seconds())),
                    HostValue::Bool(info.dst().is_dst()),
                    HostValue::String(info.abbreviation().to_owned()),
                ])
            }
            // canvasSource(): canvas.js, which the prelude loads on first use.
            "canvasSource" => HostValue::String(crate::CANVAS.to_owned()),
            // intlSource(): intl.js, which intl-stub.js loads on first use.
            "intlSource" => HostValue::String(crate::INTL.to_owned()),
            "tzList" => HostValue::Array(jiff::tz::db().available().map(|n| HostValue::String(n.as_str().to_owned())).collect()),
            // randomBytes(n): n bytes from the OS's secure random source
            // (`crypto.getRandomValues`), as a Latin-1 string.
            "randomBytes" => {
                let n = args.first().and_then(HostValue::as_number).map_or(0, |v| v.clamp(0.0, 65_536.0) as usize);
                let mut buf = vec![0u8; n];
                if getrandom::getrandom(&mut buf).is_err() {
                    return HostValue::Null;
                }
                HostValue::String(buf.iter().map(|&b| char::from(b)).collect())
            }
            // postMessage(kind 'parent'|'frame', iframe id, json, targetOrigin)
            "postMessage" => {
                let s = |i: usize| args.get(i).map(|v| v.as_str().into_owned()).unwrap_or_default();
                let mut target_origin = s(3);
                if target_origin == "/" {
                    target_origin = self.base.as_ref().map_or_else(|| "null".to_owned(), |b| b.origin().ascii_serialization());
                }
                let (data, kind) = (s(2), s(0));
                let msg = if kind == "parent" {
                    self.framed.then_some(crate::OutMessage::ToParent { data, target_origin })
                } else if kind == "sibling" {
                    self.framed.then(|| crate::OutMessage::ToSibling { name: s(1), data, target_origin })
                } else {
                    self.node(args.get(1)).map(|frame| crate::OutMessage::ToFrame { frame, data, target_origin })
                };
                self.outbox.extend(msg);
                HostValue::Undefined
            }
            // document.cookie (FR-NET-12): the process cookie jar, for the
            // document's URL; HttpOnly cookies stay hidden.
            "cookieGet" => HostValue::String(self.base.as_ref().map(chrominos_net::cookies::script_cookies).unwrap_or_default()),
            "cookieSet" => {
                if let (Some(b), Some(v)) = (&self.base, args.first()) {
                    chrominos_net::cookies::set_from_script(b, &v.as_str());
                }
                HostValue::Undefined
            }
            // Geometry (FR-JS-5, CSSOM View): coordinates relative to the
            // viewport, as scripts see them.
            "geom" => self.geometry(self.node(arg(0))),
            // `getComputedStyle`: [name, value, name, value, …]; null without
            // a computed style, undefined without a layout provider.
            "computedStyle" => {
                let Some(n) = self.node(arg(0)).filter(|&n| self.is_element(n) && self.is_connected(n)) else { return HostValue::Null };
                self.lay_out();
                let Some(layout) = self.laid_out.as_deref() else { return HostValue::Undefined };
                match layout.computed_style(&self.doc, n) {
                    Some(props) => HostValue::Array(props.into_iter().flat_map(|(k, v)| [HostValue::String(k.to_owned()), HostValue::String(v)]).collect()),
                    None => HostValue::Null,
                }
            }
            "geomAt" => {
                let (sx, sy) = self.viewport_scroll();
                #[allow(clippy::cast_possible_truncation)]
                let (x, y) = (arg(0).and_then(HostValue::as_number).unwrap_or(f64::NAN) as f32, arg(1).and_then(HostValue::as_number).unwrap_or(f64::NAN) as f32);
                let Some(layout) = self.laid_out() else { return HostValue::Null };
                opt(layout.element_at(x + sx, y + sy))
            }
            // `scrollTop`/`scrollLeft` set, or `scrollTo()` on an element:
            // either axis may be left as it is (null).
            "scrollSet" => {
                let Some(n) = self.node(arg(0)).filter(|&n| self.is_element(n) && self.is_connected(n)) else { return HostValue::Undefined };
                if self.doc.document_element() == Some(n) || self.doc.body() == Some(n) {
                    return HostValue::Undefined; // the viewport's: not supported yet
                }
                let cur = match self.geometry(Some(n)) {
                    HostValue::Array(g) => match g.get(4) {
                        Some(HostValue::Array(s)) => (s[0].as_number().unwrap_or(0.0), s[1].as_number().unwrap_or(0.0)),
                        _ => return HostValue::Undefined,
                    },
                    _ => return HostValue::Undefined,
                };
                let num = |v: Option<&HostValue>, cur: f64| v.and_then(HostValue::as_number).filter(|x| x.is_finite()).unwrap_or(cur);
                #[allow(clippy::cast_possible_truncation)]
                let to = (num(arg(1), cur.0).max(0.0) as f32, num(arg(2), cur.1).max(0.0) as f32);
                self.scrolls.insert(n, to);
                self.laid_out = None;
                HostValue::Undefined
            }
            "geomDoc" => {
                let Some(layout) = self.laid_out() else { return HostValue::Null };
                let (w, h) = layout.document_size();
                HostValue::Array(vec![HostValue::Number(f64::from(w)), HostValue::Number(f64::from(h))])
            }
            "viewportScroll" => {
                let (x, y) = self.viewport_scroll();
                HostValue::Array(vec![HostValue::Number(f64::from(x)), HostValue::Number(f64::from(y))])
            }
            "touch" => {
                self.dirty = true;
                HostValue::Undefined
            }
            // Canvas 2D (canvas.rs). Most operations take the canvas element
            // first; a few need no canvas.
            "cvColor" | "cvFont" | "cvInPath" | "cvInStroke" | "cvMeasure" => self.canvas.call(op, None, args),
            op if op.starts_with("cv") || op == "imgSize" || op == "imgDrop" => {
                let node = self.node(args.first()).map(NodeId::index);
                let r = self.canvas.call(op, node, args.get(1..).unwrap_or(&[]));
                // A drawn canvas must be repainted.
                self.dirty |= self.canvas.has_changes();
                r
            }
            // imgStart(url, cors) → request id: an `<img>`'s image, a no-cors
            // subresource unless `crossorigin` asks for a CORS request.
            "imgStart" => {
                let href = s(0);
                let url = match &self.base {
                    Some(b) => b.join(&href).ok(),
                    None => Url::parse(&href).ok(),
                };
                match url {
                    Some(u) if matches!(arg(1), Some(HostValue::Bool(true))) => {
                        self.net.start(self.base.as_ref(), &[HostValue::String("GET".into()), HostValue::String(u.to_string()), HostValue::Array(Vec::new()), HostValue::Null])
                    }
                    Some(u) => self.net.start_subresource(&[HostValue::String(u.to_string())]),
                    None => HostValue::Null,
                }
            }
            // imgTake(img, id) → [width, height] once decoded, or null (a
            // network error, error status or undecodable image).
            "imgTake" => {
                let (Some(node), Some(id)) = (self.node(arg(0)), arg(1).and_then(HostValue::as_number)) else { return HostValue::Null };
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let Ok((resp, no_cors)) = self.net.take_raw(self.base.as_ref(), id as u32) else { return HostValue::Null };
                if !(200..300).contains(&resp.status) {
                    return HostValue::Null;
                }
                // A cross-origin image fetched without CORS taints a canvas
                // it is drawn on (HTML §4.12.5.4); data: URLs do not.
                let page = self.base.as_ref().map(|b| b.origin().ascii_serialization());
                let tainted = no_cors && resp.url.scheme() != "data" && Some(resp.url.origin().ascii_serialization()) != page;
                let r = self.canvas.decode_image(node.index(), &resp.body, tainted);
                // The engine paints the image (FR-JS-15): lay out again.
                self.dirty |= self.canvas.has_changes();
                r
            }
            // imgBytes(img, bytes) → [width, height] or null: an image from a
            // blob: URL, whose bytes the prelude holds.
            "imgBytes" => {
                let Some(node) = self.node(arg(0)) else { return HostValue::Null };
                let bytes: Vec<u8> = s(1).chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(0)).collect();
                let r = self.canvas.decode_image(node.index(), &bytes, false);
                self.dirty |= self.canvas.has_changes();
                r
            }
            "subresourceStart" => {
                let href = args.first().map(|v| v.as_str().into_owned()).unwrap_or_default();
                let url = match &self.base {
                    Some(b) => b.join(&href).ok(),
                    None => Url::parse(&href).ok(),
                };
                match url {
                    Some(u) => self.net.start_subresource(&[HostValue::String(u.to_string())]),
                    None => HostValue::Null,
                }
            }
            "live" => HostValue::Bool(self.live),
            "urlParts" => crate::net::url_parts(args),
            "apiLog" => HostValue::Bool(std::env::var_os("CHROMINOS_API_LOG").is_some_and(|v| v != "0")),
            "fullStacks" => HostValue::Bool(std::env::var_os("CHROMINOS_JS_STACK").is_some_and(|v| v != "0")),
            _ => HostValue::Undefined,
        }
    }

    fn remove_children(&mut self, n: NodeId) {
        let kids: Vec<NodeId> = self.doc.children(n).collect();
        for k in kids {
            self.doc.detach(k);
        }
    }

    /// Parses `html` as body content and imports the nodes (detached) into
    /// the document. Scripts parsed this way never run (HTML §8.4).
    fn parse_fragment(&mut self, html: &str) -> Vec<NodeId> {
        let src = chrominos_html::parse_with_scripting(&format!("<body>{html}"), true);
        let Some(body) = src.body() else { return Vec::new() };
        let roots: Vec<NodeId> = src.children(body).collect();
        roots
            .into_iter()
            .map(|r| {
                let n = import(&src, r, &mut self.doc);
                self.mark_scripts_started(n);
                n
            })
            .collect()
    }

    fn mark_scripts_started(&mut self, n: NodeId) {
        let scripts: Vec<NodeId> = self.doc.descendants(n).filter(|&d| is_script(&self.doc, d)).collect();
        self.started.extend(scripts);
    }

    /// Queues connected, not-yet-started scripts in `n`'s subtree (HTML
    /// "prepare the script element" on insertion).
    fn queue_scripts(&mut self, n: NodeId) {
        if !self.is_connected(n) {
            return;
        }
        let scripts: Vec<NodeId> = self.doc.descendants(n).filter(|&d| is_script(&self.doc, d)).collect();
        for sc in scripts {
            let el = self.doc.node(sc).as_element();
            let has_source = el.is_some_and(|e| e.attr("src").is_some()) || !self.doc.text_content(sc).is_empty();
            if has_source && !self.started.contains(&sc) {
                self.started.insert(sc);
                self.pending.push(sc);
            }
        }
    }
}

pub(crate) fn is_script(doc: &Document, n: NodeId) -> bool {
    doc.node(n).as_element().is_some_and(|e| e.local_name == "script")
}

fn parse_selectors(src: &str) -> Option<Vec<Selector>> {
    let tokens = tokenize(src.trim());
    let sels = parse_selector_list(&tokens)?;
    // Pseudo-elements never match an element.
    Some(sels.into_iter().filter(|s| s.pseudo_element.is_none()).collect())
}

/// Copies `node` (and its subtree) from `src` into `dst`, detached.
fn import(src: &Document, node: NodeId, dst: &mut Document) -> NodeId {
    let copy = match &src.node(node).data {
        NodeData::Element(e) => dst.create_element(&e.local_name, e.attributes.clone()),
        NodeData::Text(t) => dst.create_text(t),
        NodeData::Comment(t) => dst.create_comment(t),
        NodeData::Doctype { name } => dst.create_doctype(name),
        NodeData::Document => dst.create_element(FRAGMENT, Vec::new()),
    };
    for c in src.children(node).collect::<Vec<_>>() {
        let cc = import(src, c, dst);
        dst.append_child(copy, cc);
    }
    copy
}

fn clone_node(doc: &mut Document, node: NodeId, deep: bool) -> NodeId {
    let copy = match doc.node(node).data.clone() {
        NodeData::Element(e) => doc.create_element(&e.local_name, e.attributes),
        NodeData::Text(t) => doc.create_text(&t),
        NodeData::Comment(t) => doc.create_comment(&t),
        NodeData::Doctype { name } => doc.create_doctype(&name),
        NodeData::Document => doc.create_element(FRAGMENT, Vec::<Attribute>::new()),
    };
    if deep {
        for c in doc.children(node).collect::<Vec<_>>() {
            let cc = clone_node(doc, c, true);
            doc.append_child(copy, cc);
        }
    }
    copy
}

/// HTML fragment serialization (HTML §13.3), simplified: no namespaces.
fn serialize(doc: &Document, n: NodeId, out: &mut String) {
    match &doc.node(n).data {
        NodeData::Element(e) if e.local_name == FRAGMENT => {
            for c in doc.children(n).collect::<Vec<_>>() {
                serialize(doc, c, out);
            }
        }
        NodeData::Element(e) => {
            let _ = write!(out, "<{}", e.local_name);
            for a in &e.attributes {
                let _ = write!(out, " {}=\"{}\"", a.name, a.value.replace('&', "&amp;").replace('"', "&quot;").replace('\u{a0}', "&nbsp;"));
            }
            out.push('>');
            if chrominos_html::VOID_ELEMENTS.contains(&e.local_name.as_str()) {
                return;
            }
            let raw = matches!(e.local_name.as_str(), "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript");
            for c in doc.children(n).collect::<Vec<_>>() {
                match &doc.node(c).data {
                    NodeData::Text(t) if raw => out.push_str(t),
                    _ => serialize(doc, c, out),
                }
            }
            let _ = write!(out, "</{}>", e.local_name);
        }
        NodeData::Text(t) => out.push_str(&t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\u{a0}', "&nbsp;")),
        NodeData::Comment(t) => {
            let _ = write!(out, "<!--{t}-->");
        }
        NodeData::Doctype { name } => {
            let _ = write!(out, "<!DOCTYPE {name}>");
        }
        NodeData::Document => {}
    }
}

/// A registry id (context, channel, port end) passed from script.
fn num_id(v: Option<&HostValue>) -> Option<u64> {
    let n = v?.as_number()?;
    (n.is_finite() && n >= 0.0 && n.fract() == 0.0 && n < 9.0e15).then_some(n as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(html: &str) -> Host {
        Host::new(chrominos_html::parse_with_scripting(html, true), None, (800.0, 600.0), false)
    }

    fn num(v: &HostValue) -> HostValue {
        v.clone()
    }

    #[test]
    fn query_and_mutate() {
        let mut h = host("<!doctype html><body><div id=a class='x y'><p>1</p><p class=y>2</p></div>");
        let a = h.call("byId", &[HostValue::String("a".into())]);
        let HostValue::Array(found) = h.call("qsa", &[HostValue::Number(0.0), HostValue::String("#a > .y".into())]) else { panic!() };
        assert_eq!(found.len(), 1);
        assert_eq!(h.call("qsa", &[HostValue::Number(0.0), HostValue::String("p:::".into())]), HostValue::Null, "syntax error");
        let p = h.call("create", &[HostValue::String("SPAN".into())]);
        assert_eq!(h.call("name", &[num(&p)]), HostValue::String("span".into()));
        assert_eq!(h.call("insert", &[num(&a), num(&p), HostValue::Null]), HostValue::Bool(true));
        assert_eq!(h.call("insert", &[num(&p), num(&a), HostValue::Null]), HostValue::Bool(false), "cycle");
        h.call("setTextContent", &[num(&p), HostValue::String("<b>".into())]);
        assert_eq!(h.call("innerHTML", &[num(&a)]), HostValue::String("<p>1</p><p class=\"y\">2</p><span>&lt;b&gt;</span>".into()));
        h.call("setInnerHTML", &[num(&a), HostValue::String("<i>x</i><script>bad()</script>".into())]);
        assert_eq!(h.call("textContent", &[num(&a)]), HostValue::String("xbad()".into()));
        assert!(h.pending.is_empty(), "innerHTML scripts never run");
    }

    #[test]
    fn inserted_scripts_are_queued_once() {
        let mut h = host("<!doctype html><body>");
        let body = h.call("body", &[]);
        let s = h.call("create", &[HostValue::String("script".into())]);
        h.call("setAttr", &[num(&s), HostValue::String("src".into()), HostValue::String("a.js".into())]);
        let f = h.call("fragment", &[]);
        h.call("insert", &[num(&f), num(&s), HostValue::Null]);
        assert!(h.pending.is_empty(), "not connected");
        h.call("insert", &[num(&body), num(&f), HostValue::Null]);
        assert_eq!(h.pending.len(), 1, "fragment children are moved and the script queued");
        h.call("insert", &[num(&body), num(&s), HostValue::Null]);
        assert_eq!(h.pending.len(), 1, "already started");
    }

    #[test]
    fn bad_handles_are_harmless() {
        let mut h = host("<p>");
        assert_eq!(h.call("parent", &[HostValue::Number(1e9)]), HostValue::Null);
        assert_eq!(h.call("children", &[HostValue::Number(-1.0)]), HostValue::Null);
        assert_eq!(h.call("getAttr", &[HostValue::String("x".into())]), HostValue::Null);
        assert_eq!(h.call("nonsense", &[]), HostValue::Undefined);
    }
}
