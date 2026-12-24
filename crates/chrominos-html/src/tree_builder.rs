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
//!   the previous `<li>`, `<dt>`/`<dd>`, `<option>`, table cells, rows and
//!   row groups, and nested headings;
//! * implied table structure: `<tbody>` around rows placed directly in a
//!   `<table>`, `<tr>` around cells placed directly in a row group;
//! * `</p>` with no open `<p>` creates an empty paragraph; `</br>` acts as `<br>`;
//! * end tags with no matching open element are ignored.
//!
//! Not yet implemented (tracked in `docs/requirements/SRS.md`, FR-HTML-*):
//! the adoption agency algorithm for mis-nested formatting elements, foster
//! parenting inside tables, `<template>`, MathML and `document.write`.
//!
//! SVG foreign content (§13.2.6.5) is a subset: inside `<svg>`, tag and
//! attribute names get the spec's case adjustments (`viewBox`,
//! `clipPath`), self-closing tags close, end tags close the matching SVG
//! element, and the spec's breakout HTML tags leave the SVG subtree.
//! `<foreignObject>` content is HTML again. The DOM has no namespaces: an
//! element is SVG when its nearest `svg`/`foreignObject` ancestor is `svg`.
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
    scripting: bool,
    /// Fragment parsing: no declarative shadow roots.
    fragment: bool,
    /// The node that stands for the document, if not the document's root
    /// (a frame's document held in another document's tree).
    root: Option<NodeId>,
}

impl Default for TreeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl TreeBuilder {
    /// Whether the builder still refers to `node` (an open element, or
    /// the `html`, `head` or `body` it inserts into).
    #[must_use]
    pub fn holds(&self, node: NodeId) -> bool {
        self.open.contains(&node) || [self.html, self.head, self.body].contains(&Some(node))
    }

    /// Creates a builder with an empty document.
    #[must_use]
    pub fn new() -> Self {
        Self {
            doc: Document::new(),
            open: Vec::new(),
            html: None,
            head: None,
            body: None,
            phase: Phase::BeforeHtml,
            saw_doctype: false,
            scripting: false,
            fragment: false,
            root: None,
        }
    }

    /// Parses as for `innerHTML` (the fragment case): declarative shadow
    /// roots stay plain `<template>`s.
    #[must_use]
    pub fn for_fragment(mut self) -> Self {
        self.fragment = true;
        self
    }

    /// Sets the scripting flag (HTML §13.2.3.5): on when the document will
    /// run script, which makes `<noscript>` content raw text. Off by default.
    #[must_use]
    pub fn with_scripting(mut self, scripting: bool) -> Self {
        self.scripting = scripting;
        self
    }

    /// Parses a whole document.
    #[must_use]
    pub fn parse(mut self, src: &str) -> Document {
        let mut tokenizer = Tokenizer::new(src).with_scripting(self.scripting);
        while let Some(tok) = tokenizer.next_token() {
            self.process(tok);
        }
        self.finish()
    }

    fn finish(mut self) -> Document {
        self.finish_in_place();
        self.doc
    }

    /// The end of input, for a parser driven token by token: the body is
    /// made if no content made it.
    pub fn finish_in_place(&mut self) {
        self.ensure_body();
        if self.root.is_none() {
            self.doc.quirks_mode = !self.saw_doctype;
        }
    }

    /// Builds under `root` (standing for the document) rather than the
    /// document's root.
    pub fn set_root(&mut self, root: NodeId) {
        self.root = Some(root);
    }

    /// Whether the builder builds under a node of its own.
    #[must_use]
    pub fn has_root(&self) -> bool {
        self.root.is_some()
    }

    fn doc_root(&self) -> NodeId {
        self.root.unwrap_or_else(|| self.doc.root())
    }

    /// Processes one token (for a parser driven token by token, see
    /// [`crate::incremental`]).
    pub fn process_token(&mut self, tok: Token) {
        self.process(tok);
        if self.html.is_some() {
            self.doc.quirks_mode = !self.saw_doctype;
        }
    }

    /// The current node: the bottom of the stack of open elements.
    #[must_use]
    pub fn current_node(&self) -> NodeId {
        self.current()
    }

    /// Exchanges the document being built with `doc`: the incremental
    /// parser lends its document to script between tokens.
    pub fn swap_document(&mut self, doc: &mut Document) {
        std::mem::swap(&mut self.doc, doc);
    }

    /// The local name of element `n` (empty for other nodes).
    #[must_use]
    pub fn local_name_of(&self, n: NodeId) -> &str {
        self.local_name(n)
    }

    /// The scripting flag.
    #[must_use]
    pub fn scripting(&self) -> bool {
        self.scripting
    }

    /// Whether the current node is SVG: its nearest `svg` or
    /// `foreignObject` ancestor-or-self is an `svg`.
    fn in_svg(&self) -> bool {
        for &id in self.open.iter().rev() {
            match self.local_name(id) {
                "svg" => return true,
                "foreignObject" => return false,
                _ => {}
            }
        }
        false
    }

    fn current(&self) -> NodeId {
        self.open.last().copied().unwrap_or_else(|| self.doc_root())
    }

    fn local_name(&self, id: NodeId) -> &str {
        self.doc.node(id).as_element().map_or("", |e| e.local_name.as_str())
    }

    fn ensure_html(&mut self) -> NodeId {
        if let Some(h) = self.html {
            return h;
        }
        let html = self.doc.create_element("html", vec![]);
        self.doc.append_child(self.doc_root(), html);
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

    /// Where children of `parent` go: a `<template>`'s go into its content
    /// (HTML §13.2.6.1, "appropriate place for inserting a node").
    fn place(&mut self, parent: NodeId) -> NodeId {
        if self.doc.node(parent).as_element().is_some_and(|e| e.local_name == "template") {
            self.doc.template_content(parent)
        } else {
            parent
        }
    }

    /// HTML §13.2.6.4.4 (`</template>` with `shadowrootmode`): the
    /// template's contents become a shadow root of its parent, and the
    /// template goes away. Ignored when parsing a fragment, or when the
    /// parent already has a shadow root.
    fn declarative_shadow_root(&mut self, t: NodeId) {
        if self.fragment {
            return;
        }
        let Some(mode) = self.doc.node(t).as_element().and_then(|e| e.attr("shadowrootmode")).map(str::to_ascii_lowercase) else { return };
        if mode != "open" && mode != "closed" {
            return;
        }
        let Some(host) = self.doc.parent_element(t) else { return };
        if self.doc.shadow_root(host).is_some() || self.local_name(host) == "template" {
            return;
        }
        let root = self.doc.attach_shadow(host, &mode);
        let content = self.doc.template_content(t);
        for c in self.doc.children(content).collect::<Vec<_>>() {
            self.doc.append_child(root, c);
        }
        self.doc.detach(t);
    }

    /// Whether a `<template>` is open: its contents parse as in body,
    /// wherever it is (the "in template" insertion mode, simplified).
    fn in_template(&self) -> bool {
        self.open.iter().any(|&n| self.doc.node(n).as_element().is_some_and(|e| e.local_name == "template"))
    }

    fn insert_element(&mut self, parent: NodeId, name: &str, attrs: Vec<Attribute>, push: bool) -> NodeId {
        let el = self.doc.create_element(name, attrs);
        let parent = self.place(parent);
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

    /// The innermost open element among `names` inside the current table
    /// ("table scope": only `<table>`, `<html>` and `<template>` bound it,
    /// so open cells do not hide their row).
    fn table_scope(&self, names: &[&str]) -> Option<usize> {
        for (i, &id) in self.open.iter().enumerate().rev() {
            let n = self.local_name(id);
            if names.contains(&n) {
                return Some(i);
            }
            if matches!(n, "table" | "html" | "template") {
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
            Token::Doctype { name, public_id, system_id } => {
                if self.html.is_none() && !self.saw_doctype {
                    self.saw_doctype = name == "html";
                    let dt = self.doc.create_doctype(&name, &public_id, &system_id);
                    self.doc.append_child(self.doc_root(), dt);
                }
            }
            Token::Comment(text) => {
                let parent = if self.html.is_none() { self.doc_root() } else { self.current() };
                let c = self.doc.create_comment(&text);
                let parent = self.place(parent);
                self.doc.append_child(parent, c);
            }
            Token::Text(text) => self.text(&text),
            Token::StartTag { name, attributes, self_closing } => {
                if self.in_svg() {
                    if !breaks_out_of_svg(&name, &attributes) {
                        let parent = self.current();
                        let el = self.doc.create_foreign_element(svg_tag_name(&name), svg_attributes(attributes));
                        let parent = self.place(parent);
                        self.doc.append_child(parent, el);
                        if !self_closing {
                            self.open.push(el);
                        }
                        return;
                    }
                    // Pop back out to the HTML element around the SVG.
                    while self.in_svg() {
                        self.open.pop();
                    }
                    self.start_tag(&name, attributes);
                } else if name == "svg" {
                    self.start_tag("svg", svg_attributes(attributes));
                    if self_closing && self.local_name(self.current()) == "svg" {
                        self.open.pop();
                    }
                } else {
                    self.start_tag(&name, attributes);
                }
            }
            Token::EndTag { name } => {
                // Right inside a `foreignObject` (an HTML integration point)
                // only start tags and text are HTML's (§13.2.6).
                if self.in_svg() || self.local_name(self.current()) == "foreignObject" {
                    // Close the nearest open element of that name inside the
                    // SVG subtree (names compare case-insensitively).
                    for i in (0..self.open.len()).rev() {
                        let n = self.local_name(self.open[i]).to_owned();
                        if n.eq_ignore_ascii_case(&name) {
                            self.open.truncate(i);
                            return;
                        }
                        if n == "svg" {
                            break;
                        }
                    }
                }
                self.end_tag(&name);
            }
        }
    }

    fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if (self.phase != Phase::InBody && self.current_is_head_raw_text()) || self.in_template() {
            let cur = self.current();
            let cur = self.place(cur);
            self.doc.append_text(cur, text);
            return;
        }
        if self.phase != Phase::InBody {
            // Leading whitespace is ignored before the head and kept in the
            // head or, after it, in <html> (HTML §13.2.6.4.2–6: "in head"
            // and "after head" insert whitespace characters); the rest opens
            // the body.
            let trimmed = text.trim_start_matches(is_html_whitespace);
            let space = &text[..text.len() - trimmed.len()];
            if !space.is_empty() && matches!(self.phase, Phase::InHead | Phase::AfterHead) {
                let cur = self.current();
                self.doc.append_text(cur, space);
            }
            if trimmed.is_empty() {
                return;
            }
            self.ensure_body();
            let cur = self.current();
            self.doc.append_text(cur, trimmed);
            return;
        }
        let cur = self.current();
        let cur = self.place(cur);
        self.doc.append_text(cur, text);
    }

    fn current_is_head_raw_text(&self) -> bool {
        match self.local_name(self.current()) {
            "title" | "style" | "script" => true,
            // A raw-text element only with the scripting flag on.
            "noscript" => self.scripting,
            _ => false,
        }
    }

    fn start_tag(&mut self, name: &str, attrs: Vec<Attribute>) {
        let templated = self.in_template();
        if templated && matches!(name, "html" | "head" | "body") {
            return; // ignored inside a template
        }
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

        if self.phase != Phase::InBody && !templated && HEAD_ELEMENTS.contains(&name) {
            let head = self.ensure_head();
            if self.phase == Phase::AfterHead || !self.open.contains(&head) {
                // Re-open head temporarily, as the spec does for "after head".
                self.open.push(head);
            }
            self.phase = Phase::InHead;
            // "In head noscript": metadata nests inside the <noscript>.
            let parent = if self.local_name(self.current()) == "noscript" { self.current() } else { head };
            let el = self.insert_element(parent, name, attrs, true);
            if VOID_ELEMENTS.contains(&name) {
                return;
            }
            // Raw-text head elements stay open until their end tag.
            debug_assert_eq!(self.current(), el);
            return;
        }

        if self.phase != Phase::InBody && !templated {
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
            // Table structure ("in table", "in table body", "in row"):
            // a cell closes the open cell, a row the open row, a row group
            // everything back to its table.
            "td" | "th" => {
                if let Some(i) = self.table_scope(&["tr"]) {
                    self.open.truncate(i + 1);
                }
            }
            "tr" => {
                if let Some(i) = self.table_scope(&["tbody", "thead", "tfoot"]) {
                    self.open.truncate(i + 1);
                }
            }
            "tbody" | "thead" | "tfoot" => {
                if let Some(i) = self.table_scope(&["table"]) {
                    self.open.truncate(i + 1);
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

        // Implied table structure ("in table" / "in table body" modes): a
        // row directly in a table gets a `<tbody>`, a cell a `<tr>`.
        if matches!(name, "tr" | "td" | "th") && self.local_name(self.current()) == "table" {
            let table = self.current();
            self.insert_element(table, "tbody", Vec::new(), true);
        }
        if matches!(name, "td" | "th") && matches!(self.local_name(self.current()), "tbody" | "thead" | "tfoot") {
            let group = self.current();
            self.insert_element(group, "tr", Vec::new(), true);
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
        if name == "template"
            && let Some(i) = self.open.iter().rposition(|&n| self.local_name(n) == "template")
        {
            let t = self.open[i];
            self.open.truncate(i);
            self.declarative_shadow_root(t);
            return;
        }
        match name {
            // "In body" an end tag for head is a parse error and ignored
            // (HTML §13.2.6.4.7): YouTube's watch page has a <div> in its
            // head, which opens the body early, and the scripts after the
            // stray </head> belong in the body, not back in the head.
            "head" if self.phase == Phase::InBody => return,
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
        } else if matches!(name, "table" | "tbody" | "thead" | "tfoot" | "tr") {
            // Open cells and rows inside the table close with it.
            self.table_scope(&[name])
        } else {
            self.in_scope(name, &[])
        };
        if let Some(i) = target {
            self.pop_to(i);
        }
    }
}

/// HTML §13.2.6.5: start tags that end foreign content.
fn breaks_out_of_svg(name: &str, attrs: &[Attribute]) -> bool {
    matches!(
        name,
        "b" | "big"
            | "blockquote"
            | "body"
            | "br"
            | "center"
            | "code"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "em"
            | "embed"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "head"
            | "hr"
            | "i"
            | "img"
            | "li"
            | "listing"
            | "menu"
            | "meta"
            | "nobr"
            | "ol"
            | "p"
            | "pre"
            | "ruby"
            | "s"
            | "small"
            | "span"
            | "strong"
            | "strike"
            | "sub"
            | "sup"
            | "table"
            | "tt"
            | "u"
            | "ul"
            | "var"
    ) || (name == "font" && attrs.iter().any(|a| matches!(a.name.as_str(), "color" | "face" | "size")))
}

/// HTML §13.2.6.5: SVG element names with capitals.
const SVG_TAGS: &[&str] = &[
    "altGlyph",
    "altGlyphDef",
    "altGlyphItem",
    "animateColor",
    "animateMotion",
    "animateTransform",
    "clipPath",
    "feBlend",
    "feColorMatrix",
    "feComponentTransfer",
    "feComposite",
    "feConvolveMatrix",
    "feDiffuseLighting",
    "feDisplacementMap",
    "feDistantLight",
    "feDropShadow",
    "feFlood",
    "feFuncA",
    "feFuncB",
    "feFuncG",
    "feFuncR",
    "feGaussianBlur",
    "feImage",
    "feMerge",
    "feMergeNode",
    "feMorphology",
    "feOffset",
    "fePointLight",
    "feSpecularLighting",
    "feSpotLight",
    "feTile",
    "feTurbulence",
    "foreignObject",
    "glyphRef",
    "linearGradient",
    "radialGradient",
    "textPath",
];

/// HTML §13.2.6.1 "adjust SVG attributes".
const SVG_ATTRIBUTES: &[&str] = &[
    "attributeName",
    "attributeType",
    "baseFrequency",
    "baseProfile",
    "calcMode",
    "clipPathUnits",
    "diffuseConstant",
    "edgeMode",
    "filterUnits",
    "glyphRef",
    "gradientTransform",
    "gradientUnits",
    "kernelMatrix",
    "kernelUnitLength",
    "keyPoints",
    "keySplines",
    "keyTimes",
    "lengthAdjust",
    "limitingConeAngle",
    "markerHeight",
    "markerUnits",
    "markerWidth",
    "maskContentUnits",
    "maskUnits",
    "numOctaves",
    "pathLength",
    "patternContentUnits",
    "patternTransform",
    "patternUnits",
    "pointsAtX",
    "pointsAtY",
    "pointsAtZ",
    "preserveAlpha",
    "preserveAspectRatio",
    "primitiveUnits",
    "refX",
    "refY",
    "repeatCount",
    "repeatDur",
    "requiredExtensions",
    "requiredFeatures",
    "specularConstant",
    "specularExponent",
    "spreadMethod",
    "startOffset",
    "stdDeviation",
    "stitchTiles",
    "surfaceScale",
    "systemLanguage",
    "tableValues",
    "targetX",
    "targetY",
    "textLength",
    "viewBox",
    "viewTarget",
    "xChannelSelector",
    "yChannelSelector",
    "zoomAndPan",
];

fn svg_tag_name(name: &str) -> &str {
    SVG_TAGS.iter().find(|t| t.eq_ignore_ascii_case(name)).copied().unwrap_or(name)
}

fn svg_attributes(mut attrs: Vec<Attribute>) -> Vec<Attribute> {
    for a in &mut attrs {
        if let Some(fixed) = SVG_ATTRIBUTES.iter().find(|t| t.eq_ignore_ascii_case(&a.name)) {
            a.name = (*fixed).to_owned();
        }
    }
    attrs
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
    fn tables_get_implied_row_groups_and_rows() {
        let doc = crate::parse("<table><tr><td>a<td>b</table><table><thead><tr><th>h<tbody><td>c</table>");
        let tables: Vec<_> =
            doc.descendants(doc.root()).filter(|&n| doc.node(n).as_element().is_some_and(|e| e.local_name == "table")).collect();
        let shape = |t| {
            let mut out = String::new();
            for n in doc.descendants(t) {
                if let Some(e) = doc.node(n).as_element() {
                    out.push_str(&e.local_name);
                    out.push(' ');
                }
            }
            out
        };
        assert_eq!(shape(tables[0]), "table tbody tr td td ");
        assert_eq!(shape(tables[1]), "table thead tr th tbody tr td ");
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
    fn whitespace_stays_in_head_and_after_it_but_not_before_it() {
        let t = tree(" <!DOCTYPE html> <html> <head>\n <title>T</title>\n</head>\n <body>x");
        assert_eq!(
            t,
            "| <!DOCTYPE html>\n| <html>\n|   <head>\n|     \"\n \"\n|     <title>\n|       \"T\"\n|     \"\n\"\n|   \"\n \"\n|   <body>\n|     \"x\"\n"
        );
        // Whitespace before text that opens the body goes to the head.
        let t = tree("<head><title>T</title>\n hi");
        assert!(t.contains("|     \"\n \"\n|   <body>\n|     \"hi\"\n"), "{t}");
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

    // Scripting is disabled, so <noscript> holds markup (HTML §13.2.6.4.5,
    // "in head noscript", and §13.2.6.4.7).
    #[test]
    fn noscript_content_is_markup() {
        let t = tree("<!doctype html><body><noscript><div>Enable <a href=x>JS</a></div></noscript>");
        assert!(t.contains("<noscript>\n|       <div>\n|         \"Enable \"\n|         <a>\n|           href=\"x\""), "{t}");
        // In <head>: metadata stays inside; other content ends head.
        let t = tree("<!doctype html><head><noscript><style>p{}</style></noscript><title>T</title></head><p>x");
        assert!(t.contains("|     <noscript>\n|       <style>\n|         \"p{}\"\n|     <title>"), "{t}");
        let t = tree("<!doctype html><noscript><p>hi</p></noscript>");
        assert!(t.contains("|   <body>\n|     <p>\n|       \"hi\""), "{t}");
    }

    // With scripting enabled, <noscript> is raw text and does not end
    // <head>: Baidu's `<noscript><meta http-equiv=refresh></noscript>`
    // must not become a live redirect.
    #[test]
    fn noscript_is_raw_text_when_scripting() {
        let doc = TreeBuilder::new().with_scripting(true).parse("<!doctype html><head><noscript><meta http-equiv=refresh content=0></noscript><title>T</title></head><body><noscript><p>off</p></noscript><p>on");
        let t = doc.debug_tree(doc.root());
        assert!(t.contains("|     <noscript>\n|       \"<meta http-equiv=refresh content=0>\"\n|     <title>"), "{t}");
        assert!(t.contains("|     <noscript>\n|       \"<p>off</p>\"\n|     <p>"), "{t}");
        assert!(doc.descendants(doc.root()).all(|n| doc.node(n).as_element().is_none_or(|e| e.local_name != "meta")));
    }

    #[test]
    fn declarative_shadow_roots_attach_to_the_parent() {
        let doc = crate::parse(
            "<div id=h><template shadowrootmode=open><p>in</p><slot></slot></template><b>light</b></div><div id=k><template shadowrootmode=bogus><i>t</i></template></div>",
        );
        let find = |id: &str| doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.id() == Some(id))).unwrap();
        let h = find("h");
        let r = doc.shadow_root(h).expect("shadow root");
        assert_eq!(doc.children(r).count(), 2);
        assert_eq!(doc.children(h).count(), 1, "the template is gone; <b> stays");
        assert!(doc.shadow_root(find("k")).is_none(), "an unknown mode leaves a template");
        let frag = crate::parse_fragment_document("<div><template shadowrootmode=open><p>x</p></template></div>");
        assert!(!frag.has_shadow_trees(), "fragments keep templates");
    }

    #[test]
    fn template_children_go_into_its_content() {
        let doc = crate::parse(
            "<head><template id=h><style>p{}</style><b>x</b></template></head><body><template id=t><tr><td>c</td></tr><p>y</p></template><i>z</i>",
        );
        let find = |id: &str| doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.id() == Some(id))).unwrap();
        for id in ["h", "t"] {
            let t = find(id);
            assert_eq!(doc.children(t).count(), 0, "{id}: no children in the tree");
            let c = doc.template_content_of(t).expect("content");
            assert!(doc.children(c).count() >= 2, "{id}: {}", doc.debug_tree(c));
        }
        assert!(doc.find_element("style").is_none(), "the template's <style> is not in the document");
        assert_eq!(doc.node(doc.body().unwrap()).as_element().unwrap().local_name, "body");
        assert!(doc.find_element("i").is_some());
    }

    #[test]
    fn svg_is_foreign_content() {
        let d = tree("<div><svg viewbox='0 0 2 2'><path d='M0 0'/><clippath id=c><rect/></clippath><g></g></svg><p>after</p></div>");
        let want = "|       <svg>\n|         viewBox=\"0 0 2 2\"\n|         <path>\n|           d=\"M0 0\"\n|         <clipPath>\n|           id=\"c\"\n|           <rect>\n|         <g>\n|       <p>";
        assert!(d.contains(want), "{d}");
        // An HTML tag breaks out of the SVG subtree.
        let d = tree("<svg><g><div>x</div></g></svg>");
        assert!(d.contains("|     <svg>\n|       <g>\n|     <div>"), "{d}");
        let d = tree("<svg><foreignObject><div>x</div></foreignObject></svg>");
        assert!(d.contains("|       <foreignObject>\n|         <div>"), "{d}");
        // `</foreignObject>` goes back to SVG.
        let d = tree("<svg><foreignObject><div>x</div></foreignObject><clippath></clippath></svg><p>y</p>");
        assert!(d.contains("|       <clipPath>\n|     <p>"), "{d}");
    }

    #[test]
    fn quirks_mode_without_doctype() {
        assert!(TreeBuilder::new().parse("<p>").quirks_mode);
        assert!(!TreeBuilder::new().parse("<!doctype html><p>").quirks_mode);
    }

    #[test]
    fn a_stray_head_end_tag_in_body_is_ignored() {
        // HTML §13.2.6.4.7; matches Chrome: the script stays in the body,
        // after the paragraph.
        let doc = crate::parse("<!DOCTYPE html><head><title>x</title><div id=d></div></head><body dir=ltr><p id=o></p><script>1</script>");
        let body = doc.body().expect("body");
        let names: Vec<_> = doc.children(body).filter_map(|c| doc.node(c).as_element().map(|e| e.local_name.to_string())).collect();
        assert_eq!(names, ["div", "p", "script"]);
        assert_eq!(doc.node(body).as_element().and_then(|e| e.attr("dir")), Some("ltr"));
    }
}
