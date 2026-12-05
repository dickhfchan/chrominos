//! Tree construction: turns the token stream into a [`Document`].
//!
//! This is a deliberately reduced version of the WHATWG [tree construction]
//! algorithm. It implements the rules that change the *shape* of ordinary
//! documents, which is what layout parity with Chromium depends on:
//!
//! * implied `<html>`, `<head>` and `<body>` elements;
//! * metadata elements (`<title>`, `<style>`, `<link>`, …) routed to `<head>`;
//! * void elements (`<br>`, `<img>`, …) never take children;
//! * implied end tags: a block start tag closes an open `<p>`, `<li>` closes
//!   the previous `<li>`, `<dt>`/`<dd>`, `<option>`, table cells and rows, and
//!   nested headings;
//! * `</p>` with no open `<p>` creates an empty paragraph; `</br>` acts as `<br>`;
//! * end tags with no matching open element are ignored.
//!
//! Not yet implemented (tracked in `docs/requirements/SRS.md`, FR-HTML-*):
//! the adoption agency algorithm for mis-nested formatting elements, foster
//! parenting inside tables, `<template>`, foreign content (SVG/MathML) and
//! `document.write`.
//!
//! [tree construction]: https://html.spec.whatwg.org/multipage/parsing.html#tree-construction

use crate::tokenizer::{Token, Tokenizer, is_html_whitespace};
use chrominos_dom::{Attribute, Document, NodeData, NodeId};

/// Elements that never have content.
pub const VOID_ELEMENTS: &[&str] =
    &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

/// Elements that belong in `<head>` when they appear before body content.
const HEAD_ELEMENTS: &[&str] = &["base", "basefont", "bgsound", "link", "meta", "noscript", "script", "style", "template", "title"];

/// Start tags that close an open `<p>` element ("close a p element").
const CLOSES_P: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "li",
    "dd",
    "dt",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "ul",
    "xmp",
    "plaintext",
    "listing",
];

const HEADINGS: &[&str] = &["h1", "h2", "h3", "h4", "h5", "h6"];

/// Elements that bound the "has an element in scope" search.
const SCOPE_BOUNDARIES: &[&str] = &["applet", "caption", "html", "table", "td", "th", "marquee", "object", "template"];

/// Where tree construction currently is (a coarse version of the spec's
/// insertion modes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    BeforeHtml,
    BeforeHead,
    InHead,
    AfterHead,
    InBody,
}

/// Builds a [`Document`] from tokens.
pub struct TreeBuilder {
    doc: Document,
    open: Vec<NodeId>,
    html: Option<NodeId>,
    head: Option<NodeId>,
    body: Option<NodeId>,
    phase: Phase,
    saw_doctype: bool,
}

impl Default for TreeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl TreeBuilder {
    /// Creates a builder with an empty document.
    #[must_use]
    pub fn new() -> Self {
        Self { doc: Document::new(), open: Vec::new(), html: None, head: None, body: None, phase: Phase::BeforeHtml, saw_doctype: false }
    }

    /// Parses a whole document.
    #[must_use]
    pub fn parse(mut self, src: &str) -> Document {
        let mut tokenizer = Tokenizer::new(src);
        while let Some(tok) = tokenizer.next_token() {
            self.process(tok);
        }
        self.finish()
    }

    fn finish(mut self) -> Document {
        self.ensure_body();
        self.doc.quirks_mode = !self.saw_doctype;
        self.doc
    }

    fn current(&self) -> NodeId {
        *self.open.last().unwrap_or(&self.doc.root())
    }

    fn local_name(&self, id: NodeId) -> &str {
        self.doc.node(id).as_element().map_or("", |e| e.local_name.as_str())
    }

    fn ensure_html(&mut self) -> NodeId {
        if let Some(h) = self.html {
            return h;
        }
        let html = self.doc.create_element("html", vec![]);
        self.doc.append_child(self.doc.root(), html);
        self.open = vec![html];
        self.html = Some(html);
        self.phase = Phase::BeforeHead;
        html
    }

    fn ensure_head(&mut self) -> NodeId {
        let html = self.ensure_html();
        if let Some(h) = self.head {
            return h;
        }
        let head = self.doc.create_element("head", vec![]);
        self.doc.append_child(html, head);
        self.head = Some(head);
        self.phase = Phase::AfterHead;
        head
    }

    fn ensure_body(&mut self) -> NodeId {
        if let Some(b) = self.body {
            return b;
        }
        let html = self.ensure_html();
        self.ensure_head();
        let body = self.doc.create_element("body", vec![]);
        self.doc.append_child(html, body);
        self.open = vec![html, body];
        self.body = Some(body);
        self.phase = Phase::InBody;
        body
    }

    /// Adds attributes from a repeated `<html>`/`<body>` tag that the element
    /// doesn't already have (spec behaviour).
    fn merge_attributes(&mut self, target: NodeId, attrs: Vec<Attribute>) {
        if let NodeData::Element(e) = self.doc.data_mut(target) {
            for a in attrs {
                if e.attr(&a.name).is_none() {
                    e.attributes.push(a);
                }
            }
        }
    }

    fn insert_element(&mut self, parent: NodeId, name: &str, attrs: Vec<Attribute>, push: bool) -> NodeId {
        let el = self.doc.create_element(name, attrs);
        self.doc.append_child(parent, el);
        if push && !VOID_ELEMENTS.contains(&name) {
            self.open.push(el);
        }
        el
    }

    /// Index in the open-element stack of `name` if it is "in scope".
    fn in_scope(&self, name: &str, extra_boundaries: &[&str]) -> Option<usize> {
        for (i, &id) in self.open.iter().enumerate().rev() {
            let n = self.local_name(id);
            if n == name {
                return Some(i);
            }
            if SCOPE_BOUNDARIES.contains(&n) || extra_boundaries.contains(&n) {
                return None;
            }
        }
        None
    }

    /// Pops elements up to and including the one at stack index `i`.
    fn pop_to(&mut self, i: usize) {
        // Never pop <html> (index 0) or <body>.
        let floor = usize::from(self.html.is_some()) + usize::from(self.body.is_some());
        self.open.truncate(i.max(floor));
    }

    fn close_p_if_in_button_scope(&mut self) {
        if let Some(i) = self.in_scope("p", &["button"]) {
            self.pop_to(i);
        }
    }

    fn process(&mut self, tok: Token) {
        match tok {
            Token::Doctype { name } => {
                if self.html.is_none() && !self.saw_doctype {
                    self.saw_doctype = name == "html";
                    let dt = self.doc.create_doctype(&name);
                    self.doc.append_child(self.doc.root(), dt);
                }
            }
            Token::Comment(text) => {
                let parent = if self.html.is_none() { self.doc.root() } else { self.current() };
                let c = self.doc.create_comment(&text);
                self.doc.append_child(parent, c);
            }
            Token::Text(text) => self.text(&text),
            Token::StartTag { name, attributes, .. } => self.start_tag(&name, attributes),
            Token::EndTag { name } => self.end_tag(&name),
        }
    }

    fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.phase != Phase::InBody && self.current_is_head_raw_text() {
            let cur = self.current();
            self.doc.append_text(cur, text);
            return;
        }
        if self.phase != Phase::InBody {
            // Leading whitespace before body content is dropped (it would be
            // inserted into <head>/<html>, where it never renders).
            let trimmed = text.trim_start_matches(is_html_whitespace);
            if trimmed.is_empty() {
                return;
            }
            self.ensure_body();
            let cur = self.current();
            self.doc.append_text(cur, trimmed);
            return;
        }
        let cur = self.current();
        self.doc.append_text(cur, text);
    }

    fn current_is_head_raw_text(&self) -> bool {
        matches!(self.local_name(self.current()), "title" | "style" | "script" | "noscript")
    }

    fn start_tag(&mut self, name: &str, attrs: Vec<Attribute>) {
        match name {
            "html" => {
                let html = self.ensure_html();
                self.merge_attributes(html, attrs);
                return;
            }
            "head" => {
                if self.head.is_none() {
                    let html = self.ensure_html();
                    let head = self.insert_element(html, "head", attrs, true);
                    self.head = Some(head);
                    self.phase = Phase::InHead;
                }
                return;
            }
            "body" => {
                match self.body {
                    Some(b) => self.merge_attributes(b, attrs),
                    None => {
                        let html = self.ensure_html();
                        self.ensure_head();
                        self.open = vec![html];
                        let body = self.insert_element(html, "body", attrs, true);
                        self.body = Some(body);
                        self.phase = Phase::InBody;
                    }
                }
                return;
            }
            _ => {}
        }

        if self.phase != Phase::InBody && HEAD_ELEMENTS.contains(&name) {
            let head = self.ensure_head();
            if self.phase == Phase::AfterHead || !self.open.contains(&head) {
                // Re-open head temporarily, as the spec does for "after head".
                self.open.push(head);
            }
            self.phase = Phase::InHead;
            let el = self.insert_element(head, name, attrs, true);
            if VOID_ELEMENTS.contains(&name) {
                return;
            }
            // Raw-text head elements stay open until their end tag.
            debug_assert_eq!(self.current(), el);
            return;
        }

        if self.phase != Phase::InBody {
            self.ensure_body();
        }

        // Implied end tags.
        if CLOSES_P.contains(&name) {
            self.close_p_if_in_button_scope();
        }
        match name {
            n if HEADINGS.contains(&n) => {
                if HEADINGS.contains(&self.local_name(self.current())) {
                    self.open.pop();
                }
            }
            "li" => self.close_list_item(&["li"], &["ol", "ul"]),
            "dd" | "dt" => self.close_list_item(&["dd", "dt"], &[]),
            "option" => {
                if self.local_name(self.current()) == "option" {
                    self.open.pop();
                }
            }
            "td" | "th" => {
                for cell in ["td", "th"] {
                    if let Some(i) = self.in_scope(cell, &["tr"]) {
                        self.pop_to(i);
                    }
                }
            }
            "tr" => {
                if let Some(i) = self.in_scope("tr", &["tbody", "thead", "tfoot"]) {
                    self.pop_to(i);
                }
            }
            "a" => {
                // Nested <a> is not allowed: close the outer one.
                if let Some(i) = self.in_scope("a", &[]) {
                    self.pop_to(i);
                }
            }
            _ => {}
        }

        let parent = self.current();
        self.insert_element(parent, name, attrs, true);
    }

    /// Closes the nearest open element among `names`, unless one of
    /// `boundaries` (or a normal scope boundary) is reached first.
    fn close_list_item(&mut self, names: &[&str], boundaries: &[&str]) {
        for i in (0..self.open.len()).rev() {
            let n = self.local_name(self.open[i]);
            if names.contains(&n) {
                self.pop_to(i);
                return;
            }
            if boundaries.contains(&n) || SCOPE_BOUNDARIES.contains(&n) || !matches!(n, "address" | "div" | "p") && is_special(n) {
                return;
            }
        }
    }

    fn end_tag(&mut self, name: &str) {
        match name {
            "head" => {
                if let Some(head) = self.head
                    && let Some(i) = self.open.iter().position(|&n| n == head)
                {
                    self.open.truncate(i);
                }
                self.phase = Phase::AfterHead;
                return;
            }
            "body" | "html" => return, // Kept open until EOF; harmless.
            "br" => {
                self.start_tag("br", vec![]);
                return;
            }
            "p" if self.phase == Phase::InBody && self.in_scope("p", &["button"]).is_none() => {
                let parent = self.current();
                self.insert_element(parent, "p", vec![], false);
                return;
            }
            _ => {}
        }
        if self.phase != Phase::InBody {
            // End of a head element.
            if let Some(i) = self.open.iter().rposition(|&n| self.local_name(n) == name) {
                self.open.truncate(i);
                if self.head.is_some_and(|h| !self.open.contains(&h)) {
                    self.phase = Phase::AfterHead;
                }
            }
            return;
        }
        let target = if HEADINGS.contains(&name) {
            (0..self.open.len()).rev().find(|&i| HEADINGS.contains(&self.local_name(self.open[i])))
        } else {
            self.in_scope(name, &[])
        };
        if let Some(i) = target {
            self.pop_to(i);
        }
    }
}

/// The spec's "special" category (subset): elements that stop implied-end-tag
/// searches.
fn is_special(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "body"
            | "button"
            | "center"
            | "dd"
            | "details"
            | "dir"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "html"
            | "li"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "th"
            | "thead"
            | "tr"
            | "ul"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(src: &str) -> String {
        let d = TreeBuilder::new().parse(src);
        d.debug_tree(d.root())
    }

    #[test]
    fn implies_html_head_body() {
        assert_eq!(tree("hi"), "| <html>\n|   <head>\n|   <body>\n|     \"hi\"\n");
    }

    #[test]
    fn metadata_goes_to_head() {
        let t = tree("<!DOCTYPE html><title>T</title><style>p{}</style><p>x");
        assert_eq!(
            t,
            "| <!DOCTYPE html>\n| <html>\n|   <head>\n|     <title>\n|       \"T\"\n|     <style>\n|       \"p{}\"\n|   <body>\n|     <p>\n|       \"x\"\n"
        );
    }

    #[test]
    fn block_closes_paragraph() {
        let t = tree("<p>a<div>b</div>");
        assert!(t.contains("|     <p>\n|       \"a\"\n|     <div>\n|       \"b\"\n"), "{t}");
    }

    #[test]
    fn list_items_autoclose() {
        let t = tree("<ul><li>a<li>b</ul>");
        assert!(t.contains("|       <li>\n|         \"a\"\n|       <li>\n|         \"b\"\n"), "{t}");
    }

    #[test]
    fn nested_list_items_do_not_close_outer() {
        let t = tree("<ul><li>a<ul><li>b</ul></ul>");
        assert!(t.contains("<li>\n|         \"a\"\n|         <ul>\n|           <li>"), "{t}");
    }

    #[test]
    fn void_elements_do_not_nest() {
        let t = tree("<p>a<br>b");
        assert!(t.contains("|       \"a\"\n|       <br>\n|       \"b\"\n"), "{t}");
    }

    #[test]
    fn stray_end_p_creates_paragraph() {
        assert!(tree("<body></p>").contains("<body>\n|     <p>\n"));
    }

    #[test]
    fn stray_end_tags_ignored() {
        let t = tree("<div>a</span>b</div>");
        assert!(t.contains("<div>\n|       \"ab\"\n"), "{t}");
    }

    #[test]
    fn quirks_mode_without_doctype() {
        assert!(TreeBuilder::new().parse("<p>").quirks_mode);
        assert!(!TreeBuilder::new().parse("<!doctype html><p>").quirks_mode);
    }
}
