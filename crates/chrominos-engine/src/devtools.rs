//! The page's end of the Chrome DevTools Protocol (ADR-0041): messages
//! for the scripts' agent (Runtime, Log, DOM ↔ Runtime) go to the script
//! session as an input; its replies and events, and those of the
//! embedder-side domains, go to the attached client's channel.

use crate::{Page, PageAction};
use chrominos_dom::NodeId;
use chrominos_gfx::{Color, DisplayItem, RectF};
use chrominos_layout::Rect;
use std::sync::mpsc::Sender;
use std::sync::Arc;

/// Chrome's highlight colours (`InspectorOverlayAgent` defaults the
/// front-end sends): content, padding, border, margin.
const HIGHLIGHT: [Color; 4] =
    [Color::rgba(111, 168, 220, 168), Color::rgba(147, 196, 125, 140), Color::rgba(255, 229, 153, 168), Color::rgba(246, 178, 107, 168)];

impl Page {
    /// Attaches a DevTools client (`Some`) or detaches it (`None`): what
    /// the page sends for the protocol goes to `sink`.
    ///
    /// The page's thread then makes its requests in the page's network
    /// context, so DevTools' Network panel sees those too (ADR-0072).
    pub fn set_devtools(&mut self, sink: Option<Sender<String>>) {
        if sink.is_some() && self.net_context.is_some() {
            chrominos_net::observe::set_context(self.net_context);
        }
        self.devtools = sink;
    }

    /// Whether a DevTools client is attached.
    #[must_use]
    pub fn devtools_attached(&self) -> bool {
        self.devtools.is_some()
    }

    /// Sends a protocol message (a reply or an event) to the client.
    pub fn devtools_send(&self, message: String) {
        if let Some(tx) = &self.devtools {
            let _ = tx.send(message);
        }
    }

    fn resolver<'a>(&'a self, index: &'a crate::FragmentIndex) -> crate::computed_style::Resolver<'a> {
        let (w, h) = (self.viewport.width, self.viewport.height);
        #[allow(clippy::cast_precision_loss)]
        let viewport = (w as f32, h as f32);
        crate::computed_style::Resolver { doc: &self.document, styles: &self.styles, root: self.layout.root.as_ref(), index, viewport }
    }

    fn fragment_index(&self) -> crate::FragmentIndex {
        self.layout.root.as_ref().map(crate::FragmentIndex::new).unwrap_or_default()
    }

    /// `node`'s content, padding, border and margin boxes in document
    /// coordinates, if it has a box (DOM.getBoxModel).
    #[must_use]
    pub fn devtools_box_model(&self, node: NodeId) -> Option<[Rect; 4]> {
        self.resolver(&self.fragment_index()).boxes(node)
    }

    /// `node`'s resolved style, as `getComputedStyle()` reads it
    /// (CSS.getComputedStyleForNode).
    #[must_use]
    pub fn devtools_computed_style(&self, node: NodeId) -> Option<Vec<(&'static str, String)>> {
        self.resolver(&self.fragment_index()).resolve(node)
    }

    /// The element whose box is at document position `(x, y)`.
    #[must_use]
    pub fn devtools_node_at(&self, x: f32, y: f32) -> Option<NodeId> {
        self.layout.root.as_ref()?.hit_test(x, y)
    }

    /// The viewport's scroll position (document coordinates of its top
    /// left), to turn document positions into the viewport's.
    #[must_use]
    pub fn devtools_scroll(&self) -> (f32, f32) {
        self.viewport_scroll
    }

    /// Turns DevTools' "select an element" mode on or off.
    pub fn devtools_inspect(&mut self, on: bool) -> PageAction {
        self.devtools_inspect = on;
        if on { PageAction::Ignored } else { self.devtools_highlight(None) }
    }

    /// A press in "select an element" mode: picks the element under it
    /// (Overlay.inspectNodeRequested) and ends the mode. The page sees
    /// neither the press nor its release.
    pub(crate) fn devtools_pick(&mut self, x: f32, y: f32) -> PageAction {
        self.devtools_inspect = false;
        if let Some(n) = self.devtools_node_at(x, y) {
            let id = n.index() + 1;
            self.devtools_send(serde_json::json!({"method": "Overlay.inspectNodeRequested", "params": {"backendNodeId": id}}).to_string());
            self.devtools_send(serde_json::json!({"method": "Overlay.inspectModeCanceled", "params": {}}).to_string());
        }
        self.devtools_highlight(None);
        PageAction::Repaint
    }

    /// Highlights `node`'s boxes over the page, or nothing.
    pub fn devtools_highlight(&mut self, node: Option<NodeId>) -> PageAction {
        if self.devtools_highlight == node {
            return PageAction::Ignored;
        }
        self.devtools_highlight = node;
        self.repaint();
        PageAction::Repaint
    }

    /// Draws the highlight: margin, border, padding and content, each the
    /// ring between it and the next box in, as Chrome's overlay does.
    pub(crate) fn paint_devtools_highlight(&mut self) {
        let Some(node) = self.devtools_highlight else { return };
        let Some(boxes) = self.devtools_box_model(node) else { return };
        let list = Arc::make_mut(&mut self.display_list);
        let r = |b: Rect| RectF::new(b.x, b.y, b.width, b.height);
        // Outermost first; each ring is its box minus the one inside.
        for i in (0..4).rev() {
            let outer = r(boxes[i]);
            if i == 0 {
                list.push(DisplayItem::FillRect { rect: outer, color: HIGHLIGHT[0] });
                continue;
            }
            let inner = r(boxes[i - 1]);
            let (ox1, oy1, ix1, iy1) = (outer.x + outer.w, outer.y + outer.h, inner.x + inner.w, inner.y + inner.h);
            for band in [
                RectF::new(outer.x, outer.y, outer.w, inner.y - outer.y),
                RectF::new(outer.x, iy1, outer.w, oy1 - iy1),
                RectF::new(outer.x, inner.y, inner.x - outer.x, inner.h),
                RectF::new(ix1, inner.y, ox1 - ix1, inner.h),
            ] {
                if band.w > 0.0 && band.h > 0.0 {
                    list.push(DisplayItem::FillRect { rect: band, color: HIGHLIGHT[i] });
                }
            }
        }
    }

    /// Hands a protocol message to the page's scripts' agent. Its replies
    /// and events arrive on the sink given to [`Page::set_devtools`].
    /// Without scripts, the request fails as Chrome's does for a context
    /// that is gone.
    pub fn devtools_message(&mut self, message: String) -> PageAction {
        if self.script.is_none() {
            let id = serde_json::from_str::<serde_json::Value>(&message).ok().and_then(|m| m["id"].as_i64()).unwrap_or(0);
            self.devtools_send(serde_json::json!({"id": id, "error": {"code": -32000, "message": "Cannot find default execution context"}}).to_string());
            return PageAction::Ignored;
        }
        let r = self.script_input(chrominos_js::UserInput::DevTools(message));
        r.action.unwrap_or(if r.changed { PageAction::Repaint } else { PageAction::Ignored })
    }
}

#[cfg(test)]
mod tests {
    use crate::{Page, Viewport};
    use serde_json::{Value, json};
    use std::sync::mpsc;

    /// Sends `method` with `params` and returns the reply, collecting the
    /// events that came before it.
    fn call(p: &mut Page, rx: &mpsc::Receiver<String>, events: &mut Vec<Value>, id: i64, method: &str, params: Value) -> Value {
        p.devtools_message(json!({"id": id, "method": method, "params": params}).to_string());
        while let Ok(m) = rx.try_recv() {
            let v: Value = serde_json::from_str(&m).expect("JSON");
            if v["id"] == id {
                return v;
            }
            events.push(v);
        }
        panic!("no reply to {method}")
    }

    #[test]
    fn the_console_evaluates_and_shows_logged_values() {
        let mut p = Page::from_html(
            "<!doctype html><p id=x class='a b'>hi</p><script>console.log('hello', {a: 1, b: [1, 2]}); console.warn(42); setTimeout(() => {}, 0)</script>",
            None,
            Viewport::new(800, 600),
        );
        let (tx, rx) = mpsc::channel();
        p.set_devtools(Some(tx));
        let mut events = Vec::new();
        let r = call(&mut p, &rx, &mut events, 1, "Runtime.enable", json!({}));
        assert_eq!(r["result"], json!({}));
        while let Ok(m) = rx.try_recv() {
            events.push(serde_json::from_str(&m).unwrap());
        }
        // The context, then what was logged before DevTools came.
        assert_eq!(events[0]["method"], "Runtime.executionContextCreated");
        let logs: Vec<&Value> = events.iter().filter(|e| e["method"] == "Runtime.consoleAPICalled").collect();
        assert_eq!(logs.len(), 2, "{events:?}");
        assert_eq!(logs[0]["params"]["type"], "log");
        assert_eq!(logs[0]["params"]["args"][0], json!({"type": "string", "value": "hello"}));
        let obj = &logs[0]["params"]["args"][1];
        assert_eq!((obj["type"].as_str(), obj["className"].as_str(), obj["description"].as_str()), (Some("object"), Some("Object"), Some("Object")));
        let preview: Vec<(String, String)> =
            obj["preview"]["properties"].as_array().unwrap().iter().map(|p| (p["name"].as_str().unwrap().to_owned(), p["value"].as_str().unwrap().to_owned())).collect();
        assert_eq!(preview, [("a".to_owned(), "1".to_owned()), ("b".to_owned(), "Array(2)".to_owned())]);
        assert_eq!(logs[1]["params"]["type"], "warning");
        assert_eq!(logs[1]["params"]["args"][0], json!({"type": "number", "value": 42, "description": "42"}));

        // Declarations stay for later input, as in Chrome's console.
        let mut ev = Vec::new();
        let r = call(&mut p, &rx, &mut ev, 2, "Runtime.evaluate", json!({"expression": "let z = 41; z + 1", "objectGroup": "console", "replMode": true}));
        assert_eq!(r["result"]["result"], json!({"type": "number", "value": 42, "description": "42"}));
        let r = call(&mut p, &rx, &mut ev, 3, "Runtime.evaluate", json!({"expression": "z * 2", "objectGroup": "console"}));
        assert_eq!(r["result"]["result"]["value"], 82);
        // REPL mode: declaring it again replaces it.
        let r = call(&mut p, &rx, &mut ev, 30, "Runtime.evaluate", json!({"expression": "let z = 1; z", "replMode": true}));
        assert_eq!(r["result"]["result"]["value"], 1, "{r}");
        // A second client sees the earlier messages too.
        let mut again = Vec::new();
        call(&mut p, &rx, &mut again, 31, "Runtime.enable", json!({}));
        while let Ok(m) = rx.try_recv() {
            again.push(serde_json::from_str(&m).unwrap());
        }
        assert_eq!(again.iter().filter(|e| e["method"] == "Runtime.consoleAPICalled").count(), 2);
        // Nodes, as the console shows them.
        let r = call(&mut p, &rx, &mut ev, 4, "Runtime.evaluate", json!({"expression": "$('p')", "includeCommandLineAPI": true}));
        let node = &r["result"]["result"];
        assert_eq!((node["subtype"].as_str(), node["className"].as_str(), node["description"].as_str()), (Some("node"), Some("HTMLParagraphElement"), Some("p#x.a.b")));
        let r = call(&mut p, &rx, &mut ev, 5, "Runtime.evaluate", json!({"expression": "typeof $"}));
        assert_eq!(r["result"]["result"]["value"], "undefined", "the command-line API is gone afterwards");
        // Exceptions.
        let r = call(&mut p, &rx, &mut ev, 6, "Runtime.evaluate", json!({"expression": "throw new TypeError('boom')"}));
        assert_eq!(r["result"]["exceptionDetails"]["exception"]["className"], "TypeError");
        assert!(r["result"]["exceptionDetails"]["exception"]["description"].as_str().unwrap().starts_with("TypeError: boom"));
        // Expanding an object.
        let r = call(&mut p, &rx, &mut ev, 7, "Runtime.evaluate", json!({"expression": "({k: 'v', n: null})", "generatePreview": true}));
        let id = r["result"]["result"]["objectId"].as_str().unwrap().to_owned();
        let r = call(&mut p, &rx, &mut ev, 8, "Runtime.getProperties", json!({"objectId": id, "ownProperties": true}));
        let props: Vec<(&str, &Value)> = r["result"]["result"].as_array().unwrap().iter().map(|p| (p["name"].as_str().unwrap(), &p["value"])).collect();
        assert_eq!(props, [("k", &json!({"type": "string", "value": "v"})), ("n", &json!({"type": "object", "subtype": "null", "value": null}))]);
        assert_eq!(r["result"]["internalProperties"][0]["name"], "[[Prototype]]");
        // A function called on it, the value returned by value.
        let r = call(&mut p, &rx, &mut ev, 9, "Runtime.callFunctionOn", json!({"objectId": id, "functionDeclaration": "function() { return Object.keys(this) }", "returnByValue": true}));
        assert_eq!(r["result"]["result"]["value"], json!(["k", "n"]));
        // Unknown methods fail as Chrome's do.
        let r = call(&mut p, &rx, &mut ev, 10, "Runtime.nope", json!({}));
        assert_eq!(r["error"]["code"], -32601);
        // Console input changes the page.
        let r = call(&mut p, &rx, &mut ev, 11, "Runtime.evaluate", json!({"expression": "document.getElementById('x').textContent = 'changed'"}));
        assert_eq!(r["result"]["result"]["value"], "changed");
        let para = p.document().find_element("p").unwrap();
        assert_eq!(p.document().text_content(para), "changed");
    }
}
