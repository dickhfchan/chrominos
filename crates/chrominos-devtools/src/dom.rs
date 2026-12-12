//! The DOM domain's view of a document: `DOM.Node` objects and outer
//! HTML. Node ids are arena indexes + 1 (CDP reserves 0), the same for
//! `nodeId` and `backendNodeId`, and stable while the document lives.
//! Whitespace-only text is left out, as Chrome's DOM agent leaves it.

use chrominos_dom::{Document, NodeData, NodeId};
use serde_json::{Value, json};

/// The protocol id of `n`.
#[must_use]
pub fn id(n: NodeId) -> usize {
    n.index() + 1
}

/// The node with protocol id `id`, if the document has it.
#[must_use]
pub fn node(doc: &Document, id: u64) -> Option<NodeId> {
    let index = usize::try_from(id.checked_sub(1)?).ok()?;
    doc.node_id(index)
}

/// The children DevTools shows: shadow-including is separate
/// (`shadowRoots`), whitespace-only text is left out.
pub fn children(doc: &Document, n: NodeId) -> Vec<NodeId> {
    doc.children(n).filter(|&c| !matches!(&doc.node(c).data, NodeData::Text(t) if t.trim().is_empty())).collect()
}

/// `n` as a `DOM.Node`, with its children to `depth` levels (`-1`: all).
pub fn describe(doc: &Document, n: NodeId, depth: i64, url: &str) -> Value {
    let kids = children(doc, n);
    let (node_type, node_name, local_name, node_value) = match &doc.node(n).data {
        NodeData::Document => (9, "#document".to_owned(), String::new(), String::new()),
        NodeData::Doctype { name, .. } => (10, name.clone(), String::new(), String::new()),
        NodeData::Element(e) => {
            let html = !matches!(e.local_name.as_str(), "svg" | "math") && !doc.node(n).parent().is_some_and(|p| is_foreign(doc, p));
            (1, if html { e.local_name.to_ascii_uppercase() } else { e.local_name.clone() }, e.local_name.clone(), String::new())
        }
        NodeData::Text(t) => (3, "#text".to_owned(), String::new(), t.clone()),
        NodeData::Comment(t) => (8, "#comment".to_owned(), String::new(), t.clone()),
    };
    let mut v = json!({
        "nodeId": id(n),
        "backendNodeId": id(n),
        "nodeType": node_type,
        "nodeName": node_name,
        "localName": local_name,
        "nodeValue": node_value,
    });
    if let Some(p) = doc.node(n).parent() {
        v["parentId"] = json!(id(p));
    }
    match &doc.node(n).data {
        NodeData::Document => {
            v["documentURL"] = json!(url);
            v["baseURL"] = json!(doc.base_href().unwrap_or(url));
            v["xmlVersion"] = json!("");
            v["compatibilityMode"] = json!("NoQuirksMode");
        }
        NodeData::Doctype { .. } => {
            v["publicId"] = json!("");
            v["systemId"] = json!("");
        }
        NodeData::Element(e) => {
            v["attributes"] = e.attributes.iter().flat_map(|a| [json!(a.name), json!(a.value)]).collect();
            if let Some(root) = doc.shadow_root(n) {
                let mut shadow = describe(doc, root, depth, url);
                shadow["nodeType"] = json!(11);
                shadow["nodeName"] = json!("#document-fragment");
                shadow["shadowRootType"] = json!("open");
                v["shadowRoots"] = json!([shadow]);
            }
        }
        _ => {}
    }
    if node_type == 1 || node_type == 9 || node_type == 11 {
        v["childNodeCount"] = json!(kids.len());
        // A lone text child comes with its parent, as in Chrome, so the
        // panel shows `<p>text</p>` on one line.
        let lone_text = kids.len() == 1 && matches!(doc.node(kids[0]).data, NodeData::Text(_));
        if depth != 0 || lone_text {
            v["children"] = kids.iter().map(|&c| describe(doc, c, if depth > 0 { depth - 1 } else { depth }, url)).collect();
        }
    }
    v
}

fn is_foreign(doc: &Document, n: NodeId) -> bool {
    let mut a = Some(n);
    while let Some(x) = a {
        if let Some(e) = doc.node(x).as_element() {
            if matches!(e.local_name.as_str(), "svg" | "math") {
                return true;
            }
            if e.local_name == "foreignObject" {
                return false;
            }
        }
        a = doc.node(x).parent();
    }
    false
}

const VOID: [&str; 14] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr", "param"];

/// `n`'s outer HTML (HTML §13.3 serialization).
pub fn outer_html(doc: &Document, n: NodeId) -> String {
    let mut out = String::new();
    serialize(doc, n, &mut out);
    out
}

fn escape(s: &str, attr: bool, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '"' if attr => out.push_str("&quot;"),
            '<' if !attr => out.push_str("&lt;"),
            '>' if !attr => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

fn serialize(doc: &Document, n: NodeId, out: &mut String) {
    match &doc.node(n).data {
        NodeData::Document => {
            for c in doc.children(n) {
                serialize(doc, c, out);
            }
        }
        NodeData::Doctype { name, .. } => {
            out.push_str("<!DOCTYPE ");
            out.push_str(name);
            out.push('>');
        }
        NodeData::Comment(t) => {
            out.push_str("<!--");
            out.push_str(t);
            out.push_str("-->");
        }
        NodeData::Text(t) => {
            let raw = doc.node(n).parent().and_then(|p| doc.node(p).as_element()).is_some_and(|e| {
                matches!(e.local_name.as_str(), "style" | "script" | "xmp" | "iframe" | "noembed" | "noframes" | "plaintext" | "noscript")
            });
            if raw { out.push_str(t) } else { escape(t, false, out) }
        }
        NodeData::Element(e) => {
            out.push('<');
            out.push_str(&e.local_name);
            for a in &e.attributes {
                out.push(' ');
                out.push_str(&a.name);
                out.push_str("=\"");
                escape(&a.value, true, out);
                out.push('"');
            }
            out.push('>');
            if VOID.contains(&e.local_name.as_str()) {
                return;
            }
            let content = doc.template_content_of(n).unwrap_or(n);
            for c in doc.children(content) {
                serialize(doc, c, out);
            }
            out.push_str("</");
            out.push_str(&e.local_name);
            out.push('>');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nodes_are_described_as_chrome_describes_them() {
        let doc = chrominos_html::parse("<!doctype html><html><head></head><body>\n  <p id=a class=b>hi &amp; bye</p>\n  <br></body></html>");
        let root = describe(&doc, doc.root(), 2, "file:///t.html");
        assert_eq!(root["nodeName"], "#document");
        assert_eq!(root["documentURL"], "file:///t.html");
        assert_eq!(root["children"][0]["nodeName"], "html");
        assert_eq!(root["children"][0]["nodeType"], 10);
        let html = &root["children"][1];
        assert_eq!((html["nodeName"].as_str(), html["localName"].as_str()), (Some("HTML"), Some("html")));
        assert_eq!(html["childNodeCount"], 2);
        let body = doc.body().unwrap();
        let b = describe(&doc, body, 1, "");
        assert_eq!(b["childNodeCount"], 2, "whitespace-only text is left out");
        let p = &b["children"][0];
        assert_eq!(p["attributes"], json!(["id", "a", "class", "b"]));
        assert_eq!(p["children"][0]["nodeValue"], "hi & bye", "a lone text child comes along");
        assert_eq!(node(&doc, p["nodeId"].as_u64().unwrap()).map(|n| outer_html(&doc, n)), Some("<p id=\"a\" class=\"b\">hi &amp; bye</p>".to_owned()));
    }
}
