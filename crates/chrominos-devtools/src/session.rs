//! One client's protocol session with one tab: messages are read here and
//! sent on to where each domain is served; replies and events go out
//! through one writer. When the tab navigates, the new page is attached
//! and the client told, as Chrome tells it (contexts cleared and created,
//! the document updated, the frame navigated).

use crate::{Backend, Job, dom, network, ws};
use chrominos_engine::{EditKey, Page, PageAction};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// The socket, written whole frames at a time by the writer thread and
/// the reader's pongs.
#[derive(Clone)]
struct Out(Arc<Mutex<TcpStream>>);

impl Write for Out {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).write(buf)
    }
    fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).write_all(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).flush()
    }
}

/// What the client turned on.
#[derive(Default)]
struct State {
    page: u64,
    runtime: bool,
    log: bool,
    page_events: bool,
    dom: bool,
    closed: bool,
}

/// Ids of the requests the session makes of the page's agent itself;
/// their replies are not the client's.
const INTERNAL: i64 = -1;

fn log_enabled() -> bool {
    std::env::var_os("CHROMINOS_DEVTOOLS_LOG").is_some_and(|v| v != "0")
}

pub(crate) fn run(mut reader: impl Read, socket: TcpStream, target: &str, backend: Arc<dyn Backend>) {
    let out = Out(Arc::new(Mutex::new(socket)));
    let (tx, rx) = mpsc::channel::<String>();
    let log = log_enabled();
    let mut w = out.clone();
    std::thread::spawn(move || {
        for m in rx {
            if m.starts_with("{\"id\":-") {
                continue;
            }
            if log {
                eprintln!("[devtools] ← {}", m.chars().take(300).collect::<String>());
            }
            if ws::write_text(&mut w, &m).is_err() {
                break;
            }
        }
    });
    let page = backend.targets().iter().find(|t| t.id == target).map_or(0, |t| t.page);
    let state = Arc::new(Mutex::new(State { page, ..State::default() }));
    let url = backend.targets().into_iter().find(|t| t.id == target).map(|t| t.url).unwrap_or_default();
    let loader = Arc::new(Mutex::new((network::FRAME_ID.to_owned(), url)));
    let net = Arc::new(network::Network::new(tx.clone(), Arc::clone(&loader)));
    let s = Session { target: target.to_owned(), backend: Arc::clone(&backend), tx: tx.clone(), state: Arc::clone(&state), net, loader };
    s.attach();
    // Navigations: a new page is attached as the tab shows it.
    {
        let s = s.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(200));
                if s.lock().closed {
                    return;
                }
                let Some(t) = s.backend.targets().into_iter().find(|t| t.id == s.target) else { return };
                let changed = {
                    let mut st = s.lock();
                    std::mem::replace(&mut st.page, t.page) != t.page
                };
                if changed {
                    s.navigated(&t.url);
                }
            }
        });
    }
    let mut pong = out;
    while let Ok(ws::Incoming::Text(text)) = ws::read_message(&mut reader, &mut pong) {
        if log {
            eprintln!("[devtools] → {}", text.chars().take(300).collect::<String>());
        }
        s.dispatch(text);
    }
    s.lock().closed = true;
    s.net.disable();
    // The agent stops sending, so the next client's replay is not
    // doubled by what it sent meanwhile.
    s.page(Box::new(|p| {
        p.devtools_message(json!({"id": INTERNAL, "method": "Runtime.disable"}).to_string());
        p.devtools_message(json!({"id": INTERNAL, "method": "Log.disable"}).to_string());
        p.set_devtools(None);
        p.devtools_inspect(false);
        p.devtools_highlight(None)
    }));
}

#[derive(Clone)]
struct Session {
    target: String,
    backend: Arc<dyn Backend>,
    tx: Sender<String>,
    state: Arc<Mutex<State>>,
    /// The Network domain (ADR-0072).
    net: Arc<network::Network>,
    /// The tab's document as the Network domain last saw it start: its
    /// loader id and URL.
    loader: Arc<Mutex<(String, String)>>,
}

fn reply(id: &Value, result: Value) -> String {
    json!({"id": id, "result": result}).to_string()
}

fn error(id: &Value, code: i64, message: &str) -> String {
    json!({"id": id, "error": {"code": code, "message": message}}).to_string()
}

fn event(method: &str, params: Value) -> String {
    json!({"method": method, "params": params}).to_string()
}

impl Session {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, m: String) {
        let _ = self.tx.send(m);
    }

    /// Runs `job` on the page's thread; false when there is no page.
    fn page(&self, job: Job) -> bool {
        self.backend.run(&self.target, job)
    }

    /// Runs `f` on the page's thread and replies with what it returns.
    fn on_page(&self, id: Value, f: impl FnOnce(&mut Page) -> Result<Value, String> + Send + 'static) {
        let tx = self.tx.clone();
        let fallback = self.tx.clone();
        let id2 = id.clone();
        let ran = self.page(Box::new(move |p| {
            let m = match f(p) {
                Ok(v) => reply(&id, v),
                Err(e) => error(&id, -32000, &e),
            };
            let _ = tx.send(m);
            PageAction::Ignored
        }));
        if !ran {
            let _ = fallback.send(error(&id2, -32000, "Target has no page"));
        }
    }

    /// Like [`Session::on_page`], for work that may change what is shown.
    fn on_page_action(&self, id: Value, f: impl FnOnce(&mut Page) -> (Result<Value, String>, PageAction) + Send + 'static) {
        let tx = self.tx.clone();
        let ran = self.page(Box::new(move |p| {
            let (r, action) = f(p);
            let _ = tx.send(match r {
                Ok(v) => reply(&id, v),
                Err(e) => error(&id, -32000, &e),
            });
            action
        }));
        if !ran {
            self.send(json!({"error": {"code": -32000, "message": "Target has no page"}}).to_string());
        }
    }

    fn attach(&self) {
        let tx = self.tx.clone();
        self.page(Box::new(move |p| {
            p.set_devtools(Some(tx));
            PageAction::Ignored
        }));
    }

    /// The tab shows a new page: attach it and tell the client what
    /// Chrome tells it.
    fn navigated(&self, url: &str) {
        self.attach();
        let (runtime, log, page_events, dom) = {
            let st = self.lock();
            (st.runtime, st.log, st.page_events, st.dom)
        };
        if runtime {
            self.send(event("Runtime.executionContextsCleared", json!({})));
            self.agent(json!({"id": INTERNAL, "method": "Runtime.enable"}).to_string());
        }
        if log {
            self.agent(json!({"id": INTERNAL, "method": "Log.enable"}).to_string());
        }
        if page_events {
            // Unless the Network domain told it when the document's
            // response arrived, as Chrome does (ADR-0072).
            let loader = self.loader_id();
            if !self.net.frame_told(&loader) {
                self.send(event("Page.frameNavigated", json!({"frame": frame(url, &loader), "type": "Navigation"})));
            }
            let ts = timestamp();
            self.send(event("Page.domContentEventFired", json!({"timestamp": ts})));
            self.send(event("Page.loadEventFired", json!({"timestamp": ts})));
        }
        if dom {
            self.send(event("DOM.documentUpdated", json!({})));
        }
    }

    /// The current document's loader id.
    fn loader_id(&self) -> String {
        self.loader.lock().unwrap_or_else(PoisonError::into_inner).0.clone()
    }

    /// A message for the page's scripts' agent.
    fn agent(&self, text: String) {
        let tx = self.tx.clone();
        let id = serde_json::from_str::<Value>(&text).map(|m| m["id"].clone()).unwrap_or_default();
        if !self.page(Box::new(move |p| p.devtools_message(text))) {
            let _ = tx.send(error(&id, -32000, "Cannot find default execution context"));
        }
    }

    #[allow(clippy::too_many_lines)]
    fn dispatch(&self, text: String) {
        let Ok(m) = serde_json::from_str::<Value>(&text) else { return };
        let id = m["id"].clone();
        let method = m["method"].as_str().unwrap_or_default().to_owned();
        let params = m["params"].clone();
        let node_param = |p: &Value| p["nodeId"].as_u64().or_else(|| p["backendNodeId"].as_u64());
        match method.as_str() {
            "Runtime.enable" => {
                self.lock().runtime = true;
                self.agent(text);
            }
            "Log.enable" => {
                self.lock().log = true;
                self.agent(text);
            }
            m if m.starts_with("Runtime.") || m.starts_with("Log.") || matches!(m, "DOM.resolveNode" | "DOM.requestNode" | "DOM.setInspectedNode") => {
                self.agent(text);
            }
            "DOM.enable" => {
                self.lock().dom = true;
                self.send(reply(&id, json!({})));
            }
            "DOM.getDocument" => {
                self.lock().dom = true;
                let depth = params["depth"].as_i64().unwrap_or(1);
                self.on_page(id, move |p| {
                    let url = p.url().map(ToString::to_string).unwrap_or_default();
                    Ok(json!({"root": dom::describe(p.document(), p.document().root(), depth, &url)}))
                });
            }
            "DOM.requestChildNodes" => {
                let depth = params["depth"].as_i64().unwrap_or(1);
                let tx = self.tx.clone();
                let target = node_param(&params);
                self.on_page(id, move |p| {
                    let doc = p.document();
                    let n = target.and_then(|t| dom::node(doc, t)).ok_or("Could not find node with given id")?;
                    let url = p.url().map(ToString::to_string).unwrap_or_default();
                    let nodes: Vec<Value> = dom::children(doc, n).into_iter().map(|c| dom::describe(doc, c, depth - 1, &url)).collect();
                    let _ = tx.send(event("DOM.setChildNodes", json!({"parentId": dom::id(n), "nodes": nodes})));
                    Ok(json!({}))
                });
            }
            "DOM.describeNode" => {
                let depth = params["depth"].as_i64().unwrap_or(0);
                let target = node_param(&params);
                self.on_page(id, move |p| {
                    let doc = p.document();
                    let n = target.and_then(|t| dom::node(doc, t)).ok_or("Could not find node with given id")?;
                    Ok(json!({"node": dom::describe(doc, n, depth, "")}))
                });
            }
            "DOM.getOuterHTML" => {
                let target = node_param(&params);
                self.on_page(id, move |p| {
                    let doc = p.document();
                    let n = target.and_then(|t| dom::node(doc, t)).ok_or("Could not find node with given id")?;
                    Ok(json!({"outerHTML": dom::outer_html(doc, n)}))
                });
            }
            "DOM.pushNodesByBackendIdsToFrontend" => {
                let ids: Vec<u64> = params["backendNodeIds"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
                let tx = self.tx.clone();
                self.on_page(id, move |p| {
                    for &n in &ids {
                        if let Some(n) = dom::node(p.document(), n) {
                            push_path(p, n, &tx);
                        }
                    }
                    Ok(json!({"nodeIds": ids}))
                });
            }
            "DOM.pushNodeByPathToFrontend" => self.send(error(&id, -32000, "Node path is not supported")),
            "DOM.getBoxModel" => {
                let target = node_param(&params);
                self.on_page(id, move |p| {
                    let n = target.and_then(|t| dom::node(p.document(), t)).ok_or("Could not find node with given id")?;
                    let [content, padding, border, margin] = p.devtools_box_model(n).ok_or("Could not compute box model.")?;
                    let (sx, sy) = p.devtools_scroll();
                    let quad = |r: chrominos_layout::Rect| {
                        let (x0, y0, x1, y1) = (r.x - sx, r.y - sy, r.x + r.width - sx, r.y + r.height - sy);
                        json!([x0, y0, x1, y0, x1, y1, x0, y1])
                    };
                    Ok(json!({"model": {
                        "content": quad(content), "padding": quad(padding), "border": quad(border), "margin": quad(margin),
                        "width": border.width.round(), "height": border.height.round(),
                    }}))
                });
            }
            "DOM.getNodeForLocation" => {
                let (x, y) = (params["x"].as_f64().unwrap_or(0.0), params["y"].as_f64().unwrap_or(0.0));
                let tx = self.tx.clone();
                self.on_page(id, move |p| {
                    let (sx, sy) = p.devtools_scroll();
                    #[allow(clippy::cast_possible_truncation)]
                    let n = p.devtools_node_at(x as f32 + sx, y as f32 + sy).ok_or("No node found at given location")?;
                    push_path(p, n, &tx);
                    Ok(json!({"backendNodeId": dom::id(n), "nodeId": dom::id(n), "frameId": "main"}))
                });
            }
            "CSS.enable" => self.send(reply(&id, json!({}))),
            "CSS.getComputedStyleForNode" => {
                let target = node_param(&params);
                self.on_page(id, move |p| {
                    let n = target.and_then(|t| dom::node(p.document(), t)).ok_or("Could not find node with given id")?;
                    let style = p.devtools_computed_style(n).unwrap_or_default();
                    Ok(json!({"computedStyle": style.into_iter().map(|(name, value)| json!({"name": name, "value": value})).collect::<Vec<_>>()}))
                });
            }
            "CSS.getInlineStylesForNode" | "CSS.getMatchedStylesForNode" => {
                let target = node_param(&params);
                let matched = method == "CSS.getMatchedStylesForNode";
                self.on_page(id, move |p| {
                    let n = target.and_then(|t| dom::node(p.document(), t)).ok_or("Could not find node with given id")?;
                    let style = p.document().node(n).as_element().and_then(|e| e.attr("style")).unwrap_or_default().to_owned();
                    let inline = inline_style(dom::id(n), &style);
                    Ok(if matched {
                        json!({"inlineStyle": inline, "matchedCSSRules": [], "pseudoElements": [], "inherited": [], "cssKeyframesRules": []})
                    } else {
                        json!({"inlineStyle": inline})
                    })
                });
            }
            "CSS.getPlatformFontsForNode" => self.send(reply(&id, json!({"fonts": []}))),
            "CSS.getBackgroundColors" => self.send(reply(&id, json!({}))),
            "Overlay.highlightNode" | "DOM.highlightNode" => {
                let target = node_param(&params);
                self.on_page_action(id, move |p| {
                    let n = target.and_then(|t| dom::node(p.document(), t));
                    (Ok(json!({})), p.devtools_highlight(n))
                });
            }
            "Overlay.hideHighlight" | "DOM.hideHighlight" => self.on_page_action(id, |p| (Ok(json!({})), p.devtools_highlight(None))),
            "Overlay.setInspectMode" => {
                let on = params["mode"].as_str().is_some_and(|m| m != "none");
                self.on_page_action(id, move |p| (Ok(json!({})), p.devtools_inspect(on)))
            }
            // Mouse input as Chrome's automation sends it: viewport CSS px,
            // the left button; `clickCount` makes double clicks.
            "Input.dispatchMouseEvent" => {
                let kind = params["type"].as_str().unwrap_or_default().to_owned();
                #[allow(clippy::cast_possible_truncation)]
                let (x, y) = (params["x"].as_f64().unwrap_or(0.0) as f32, params["y"].as_f64().unwrap_or(0.0) as f32);
                let left = params["button"].as_str().is_none_or(|b| b == "left" || b == "none");
                let clicks = params["clickCount"].as_u64().and_then(|c| u8::try_from(c).ok()).unwrap_or(1);
                let buttons = params["buttons"].as_u64().and_then(|b| u16::try_from(b).ok()).unwrap_or(0);
                #[allow(clippy::cast_possible_truncation)]
                let (dx, dy) = (params["deltaX"].as_f64().unwrap_or(0.0) as f32, params["deltaY"].as_f64().unwrap_or(0.0) as f32);
                let modifiers = modifiers(&params);
                self.on_page_action(id, move |p| {
                    let (sx, sy) = p.viewport_scroll();
                    let (x, y) = (x + sx, y + sy);
                    let action = match kind.as_str() {
                        "mousePressed" if left => {
                            p.set_click_count(clicks);
                            p.pointer_down(x, y)
                        }
                        "mouseReleased" if left => p.pointer_up(x, y),
                        "mouseMoved" => p.pointer_move(x, y, buttons),
                        // `wheel` at the element there, then (uncanceled)
                        // the scroll; the reply comes once both are done.
                        "mouseWheel" => p.wheel(x, y, dx, dy, modifiers),
                        _ => PageAction::Ignored,
                    };
                    (Ok(json!({})), action)
                });
            }
            // Keys as Chrome's automation sends them: a focused text field
            // takes text (`keyDown`/`char` with `text`) and the editing
            // keys (`keyDown`/`rawKeyDown`); elsewhere the keys that scroll
            // scroll the viewport. `keyUp` is part of the `keyDown`.
            "Input.dispatchKeyEvent" => {
                let kind = params["type"].as_str().unwrap_or_default().to_owned();
                let key = params["key"].as_str().unwrap_or_default().to_owned();
                let text = params["text"].as_str().filter(|t| !t.is_empty() && !t.chars().any(char::is_control)).map(str::to_owned);
                let shift = modifiers(&params) & 8 != 0;
                self.on_page_action(id, move |p| (Ok(json!({})), key_event(p, &kind, &key, text, shift)));
            }
            // Text as an IME commits it, into the focused field.
            "Input.insertText" => {
                let text = params["text"].as_str().unwrap_or_default().to_owned();
                self.on_page_action(id, move |p| {
                    let action = if p.focused_control().is_some() && !text.is_empty() { p.edit(EditKey::Text(text)) } else { PageAction::Ignored };
                    (Ok(json!({})), action)
                });
            }
            // A scroll gesture with the mouse wheel (Chrome's default
            // source on the desktop): the distances are the content's
            // movement, so the page scrolls the other way; `repeatCount`
            // repeats it.
            "Input.synthesizeScrollGesture" => {
                #[allow(clippy::cast_possible_truncation)]
                let (x, y) = (params["x"].as_f64().unwrap_or(0.0) as f32, params["y"].as_f64().unwrap_or(0.0) as f32);
                #[allow(clippy::cast_possible_truncation)]
                let (dx, dy) = (-params["xDistance"].as_f64().unwrap_or(0.0) as f32, -params["yDistance"].as_f64().unwrap_or(0.0) as f32);
                let times = params["repeatCount"].as_u64().unwrap_or(0).min(100) + 1;
                self.on_page_action(id, move |p| {
                    let mut action = PageAction::Ignored;
                    for _ in 0..times {
                        let (sx, sy) = p.viewport_scroll();
                        let a = p.wheel(x + sx, y + sy, dx, dy, 0);
                        if !matches!(a, PageAction::Ignored) {
                            action = a;
                        }
                    }
                    (Ok(json!({})), action)
                });
            }
            // A tap: a press and release there, `tapCount` times.
            "Input.synthesizeTapGesture" => {
                #[allow(clippy::cast_possible_truncation)]
                let (x, y) = (params["x"].as_f64().unwrap_or(0.0) as f32, params["y"].as_f64().unwrap_or(0.0) as f32);
                let taps = params["tapCount"].as_u64().and_then(|c| u8::try_from(c).ok()).unwrap_or(1).max(1);
                self.on_page_action(id, move |p| {
                    let mut action = PageAction::Ignored;
                    for n in 1..=taps {
                        let (sx, sy) = p.viewport_scroll();
                        p.set_click_count(n);
                        let _ = p.pointer_down(x + sx, y + sy);
                        action = p.pointer_up(x + sx, y + sy);
                    }
                    (Ok(json!({})), action)
                });
            }
            "Page.enable" => {
                self.lock().page_events = true;
                self.net.set_page_events(true);
                self.send(reply(&id, json!({})));
            }
            "Page.getResourceTree" => {
                let loader = self.loader_id();
                self.on_page(id, move |p| {
                    let url = p.url().map(ToString::to_string).unwrap_or_default();
                    Ok(json!({"frameTree": {"frame": frame(&url, &loader), "resources": []}}))
                });
            }
            "Page.getFrameTree" => {
                let loader = self.loader_id();
                self.on_page(id, move |p| {
                    let url = p.url().map(ToString::to_string).unwrap_or_default();
                    Ok(json!({"frameTree": {"frame": frame(&url, &loader)}}))
                });
            }
            "Network.enable" => {
                self.net.enable(self.backend.network_context(&self.target), &params);
                self.send(reply(&id, json!({})));
            }
            "Network.disable" => {
                self.net.disable();
                self.send(reply(&id, json!({})));
            }
            "Network.getResponseBody" | "Network.getRequestPostData" => {
                let rid = params["requestId"].as_str().unwrap_or_default();
                let r = if method == "Network.getResponseBody" { self.net.response_body(rid) } else { self.net.post_data(rid) };
                self.send(match r {
                    Ok(v) => reply(&id, v),
                    Err(e) => error(&id, -32000, &e),
                });
            }
            "Network.canClearBrowserCache" | "Network.canClearBrowserCookies" => self.send(reply(&id, json!({"result": true}))),
            "Network.clearBrowserCache" => {
                chrominos_net::delete_cache_since(std::time::UNIX_EPOCH);
                self.send(reply(&id, json!({})));
            }
            "Network.clearBrowserCookies" => {
                chrominos_net::cookies::delete_since(std::time::UNIX_EPOCH);
                self.send(reply(&id, json!({})));
            }
            "Page.navigate" => {
                let url = params["url"].as_str().unwrap_or_default().to_owned();
                self.backend.navigate(&self.target, &url);
                self.send(reply(&id, json!({"frameId": network::FRAME_ID, "loaderId": self.loader_id()})));
            }
            // The viewport as shown (scrolled), PNG (`format` other than
            // png and `clip` are not offered).
            "Page.captureScreenshot" => self.on_page(id, |p| {
                let (_, y) = p.viewport_scroll();
                let canvas = p.render_viewport(y).map_err(|e| e.to_string())?;
                let png = canvas.encode_png().map_err(|e| e.to_string())?;
                Ok(json!({"data": ws::base64(&png)}))
            }),
            "Page.printToPDF" => {
                let backend = Arc::clone(&self.backend);
                self.on_page(id, move |p| backend.print_to_pdf(p, &params).map(|pdf| json!({"data": ws::base64(&pdf)})));
            }
            "Page.reload" => {
                self.backend.reload(&self.target);
                self.send(reply(&id, json!({})));
            }
            "Page.getNavigationHistory" => {
                let t = self.backend.targets().into_iter().find(|t| t.id == self.target);
                let (url, title) = t.map(|t| (t.url, t.title)).unwrap_or_default();
                self.send(reply(&id, json!({"currentIndex": 0, "entries": [{"id": 0, "url": url, "userTypedURL": url, "title": title, "transitionType": "typed"}]})));
            }
            "Target.getTargets" => {
                let infos: Vec<Value> = self.backend.targets().iter().map(|t| target_info(&t.id, &t.title, &t.url, t.id == self.target)).collect();
                self.send(reply(&id, json!({"targetInfos": infos})));
            }
            "Target.getTargetInfo" => {
                let t = self.backend.targets().into_iter().find(|t| t.id == self.target);
                let (url, title) = t.map(|t| (t.url, t.title)).unwrap_or_default();
                self.send(reply(&id, json!({"targetInfo": target_info(&self.target, &title, &url, true)})));
            }
            "Browser.getVersion" => self.send(reply(
                &id,
                json!({"protocolVersion": crate::PROTOCOL_VERSION, "product": crate::PRODUCT, "revision": "", "userAgent": crate::PRODUCT, "jsVersion": ""}),
            )),
            "Debugger.enable" => self.send(reply(&id, json!({"debuggerId": "chrominos"}))),
            "Schema.getDomains" => {
                let names = ["Runtime", "Log", "DOM", "CSS", "Overlay", "Page", "Target", "Browser", "Network"];
                let domains: Vec<Value> = names.iter().map(|d| json!({"name": d, "version": "1.3"})).collect();
                self.send(reply(&id, json!({"domains": domains})));
            }
            // Switches and settings with nothing to change here: accepted,
            // as Chrome accepts them, so the front-end carries on.
            m if m.ends_with(".enable") || m.ends_with(".disable") || is_setting(m) => self.send(reply(&id, json!({}))),
            _ => self.send(error(&id, -32601, &format!("'{method}' wasn't found"))),
        }
    }
}

/// Methods the front-end sends to set things up that Chrominos accepts
/// without acting on them.
fn is_setting(m: &str) -> bool {
    let (domain, name) = m.split_once('.').unwrap_or((m, ""));
    name.starts_with("set")
        && matches!(
            domain,
            "Emulation"
                | "Network"
                | "Page"
                | "Debugger"
                | "Overlay"
                | "Target"
                | "Audits"
                | "Autofill"
                | "Profiler"
                | "Runtime"
                | "DOMDebugger"
                | "Log"
                | "Storage"
                | "Input"
        )
        || matches!(m, "Target.setAutoAttach" | "Page.startScreencast" | "Page.stopScreencast" | "Page.addScriptToEvaluateOnNewDocument" | "Network.clearAcceptedEncodingsOverride")
}

/// The `modifiers` of an Input event: Alt 1, Ctrl 2, Meta 4, Shift 8.
fn modifiers(params: &Value) -> u8 {
    params["modifiers"].as_u64().and_then(|m| u8::try_from(m & 15).ok()).unwrap_or(0)
}

/// One Input.dispatchKeyEvent on the page's thread.
fn key_event(p: &mut Page, kind: &str, key: &str, text: Option<String>, shift: bool) -> PageAction {
    if kind == "keyUp" {
        return PageAction::Ignored;
    }
    if p.focused_control().is_some() {
        let edit = match key {
            "Backspace" => Some(EditKey::Backspace),
            "Delete" => Some(EditKey::Delete),
            "ArrowLeft" => Some(EditKey::Left),
            "ArrowRight" => Some(EditKey::Right),
            "Home" | "ArrowUp" => Some(EditKey::Home),
            "End" | "ArrowDown" => Some(EditKey::End),
            "Enter" if kind != "char" => Some(EditKey::Enter),
            _ if kind != "rawKeyDown" => text.map(EditKey::Text),
            _ => None,
        };
        return match edit {
            Some(e) if shift => p.edit_extending(e),
            Some(e) => p.edit(e),
            None => PageAction::Ignored,
        };
    }
    if kind == "char" {
        return PageAction::Ignored;
    }
    // Chrome's page step: seven eighths of the viewport, or all of it
    // less 40 px if that is more.
    #[allow(clippy::cast_precision_loss)]
    let h = p.viewport().height as f32;
    let page = (h * 0.875).max(h - 40.0);
    let (_, y) = p.viewport_scroll();
    let to = match key {
        "ArrowDown" => y + 40.0,
        "ArrowUp" => y - 40.0,
        "PageDown" | " " if !shift => y + page,
        "PageUp" | " " => y - page,
        "Home" => 0.0,
        "End" => f32::MAX,
        _ => return PageAction::Ignored,
    };
    if p.scroll_viewport_to(0.0, to) { PageAction::Repaint } else { PageAction::Ignored }
}

/// Tells the front-end about the nodes from the document down to `n`:
/// each ancestor's children, as Chrome pushes a path.
fn push_path(p: &Page, n: chrominos_dom::NodeId, tx: &Sender<String>) {
    let doc = p.document();
    let mut chain = Vec::new();
    let mut a = doc.node(n).parent();
    while let Some(x) = a {
        chain.push(x);
        a = doc.node(x).parent();
    }
    for parent in chain.into_iter().rev() {
        let nodes: Vec<Value> = dom::children(doc, parent).into_iter().map(|c| dom::describe(doc, c, 0, "")).collect();
        let _ = tx.send(event("DOM.setChildNodes", json!({"parentId": dom::id(parent), "nodes": nodes})));
    }
}

/// The page's one frame, as Page.getResourceTree describes it; `loader`
/// is its document's loader id (the Network domain's).
pub(crate) fn frame(url: &str, loader: &str) -> Value {
    let origin = url::Url::parse(url).map(|u| u.origin().ascii_serialization()).unwrap_or_default();
    json!({
        "id": network::FRAME_ID,
        "loaderId": loader,
        "url": url,
        "domainAndRegistry": "",
        "securityOrigin": origin,
        "mimeType": "text/html",
        "secureContextType": if url.starts_with("https:") || url.starts_with("file:") || url.starts_with("http://localhost") { "Secure" } else { "InsecureScheme" },
        "crossOriginIsolatedContextType": "NotIsolated",
        "gatedAPIFeatures": [],
        "adFrameStatus": {"adFrameType": "none"},
    })
}

fn target_info(id: &str, title: &str, url: &str, attached: bool) -> Value {
    json!({"targetId": id, "type": "page", "title": title, "url": url, "attached": attached, "canAccessOpener": false, "browserContextId": "default"})
}

/// The `style` attribute as a CSS.CSSStyle, its declarations split as
/// written.
fn inline_style(node: usize, text: &str) -> Value {
    let props: Vec<Value> = text
        .split(';')
        .filter_map(|d| d.split_once(':'))
        .map(|(k, v)| {
            let (v, important) = v.trim().strip_suffix("!important").map_or((v.trim(), false), |v| (v.trim(), true));
            json!({"name": k.trim().to_ascii_lowercase(), "value": v, "important": important, "implicit": false, "text": format!("{}: {};", k.trim(), v), "disabled": false})
        })
        .collect();
    json!({"styleSheetId": format!("inline-{node}"), "cssProperties": props, "shorthandEntries": [], "cssText": text})
}

/// Seconds on the Network domain's monotonic clock, so the panel lines
/// up the page's load events with its requests.
fn timestamp() -> f64 {
    chrominos_net::observe::monotonic_now()
}
