//! Inline SVG (SRS FR-LAYOUT-15, ADR-0018): an outer `<svg>` element is a
//! replaced box (`chrominos-layout`), and its subtree is drawn by `resvg`
//! (`chrominos_gfx::Bitmap::from_svg`) into the bitmap paint scales into
//! the content box.
//!
//! The subtree is written out as a standalone SVG document:
//!
//! * The viewport is the content box: `width`/`height` are replaced by its
//!   size, so `viewBox` and `preserveAspectRatio` map onto it as in a
//!   browser.
//! * The cascade's `fill`, `stroke`, `stroke-width`, `opacity` and
//!   `visibility` (author CSS, presentation attributes, inheritance) are
//!   written into each element's
//!   `style`, after its own declarations so they win; `currentcolor` is
//!   resolved against the element's `color`. Elements without a style
//!   (`display: none` subtrees) are left out.
//! * Elements referenced from outside the subtree (`<use href="#icon">`
//!   sprites, `url(#gradient)`) are copied into a `<defs>`.
//! * `<image>` elements' remote `href`s are replaced by `data:` URLs of the
//!   images once loaded (`images`): resvg reads only `data:` URLs and
//!   files. Facebook draws avatars this way, masked into circles.

use chrominos_css::properties::SvgPaint;
use chrominos_dom::{Document, NodeData, NodeId};
use chrominos_style::{ComputedStyle, StyleMap};
use std::collections::HashSet;
use std::fmt::Write as _;

/// The standalone SVG document for the outer `<svg>` element `node`, with a
/// `width`×`height` viewport.
/// `images` gives a loaded image's `data:` URL for an `<image>`'s `href`.
pub(crate) fn serialize(
    doc: &Document,
    styles: &StyleMap,
    node: NodeId,
    width: f32,
    height: f32,
    images: &mut dyn FnMut(&str) -> Option<String>,
) -> String {
    let mut w = Writer {
        doc,
        styles,
        images,
        out: String::new(),
        ids: HashSet::new(),
        refs: Vec::new(),
        in_defs: false,
        initial: ComputedStyle::initial(),
    };
    w.element(node, Some((width, height)));
    // Pull in what the subtree refers to but doesn't contain.
    let mut defs = String::new();
    let mut done: HashSet<String> = HashSet::new();
    while let Some(id) = w.refs.pop() {
        if w.ids.contains(&id) || !done.insert(id.clone()) {
            continue;
        }
        if let Some(target) = find_id(doc, &id) {
            let body = std::mem::take(&mut w.out);
            w.in_defs = true;
            w.element(target, None);
            defs.push_str(&std::mem::replace(&mut w.out, body));
        }
    }
    if defs.is_empty() {
        return w.out;
    }
    // Insert the definitions right after the root's start tag.
    let at = w.out.find('>').map_or(w.out.len(), |i| i + 1);
    let mut out = w.out;
    out.insert_str(at, &format!("<defs>{defs}</defs>"));
    out
}

fn find_id(doc: &Document, id: &str) -> Option<NodeId> {
    let root = doc.document_element()?;
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if doc.node(n).as_element().is_some_and(|e| e.attr("id") == Some(id)) {
            return Some(n);
        }
        let kids: Vec<NodeId> = doc.children(n).collect();
        stack.extend(kids.into_iter().rev());
    }
    None
}

struct Writer<'a> {
    doc: &'a Document,
    styles: &'a StyleMap,
    images: &'a mut dyn FnMut(&str) -> Option<String>,
    out: String,
    /// Ids defined in what was written.
    ids: HashSet<String>,
    /// Ids referred to (`#id`).
    refs: Vec<String>,
    /// Writing a referenced definition: it may sit in a `display: none`
    /// sprite sheet, so it is written even without a computed style.
    in_defs: bool,
    initial: ComputedStyle,
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn paint(p: &SvgPaint, s: &ComputedStyle) -> String {
    let color = |c: &chrominos_css::Color| {
        let c = match c {
            chrominos_css::Color::CurrentColor => s.color,
            chrominos_css::Color::Rgba(c) => *c,
        };
        format!("rgba({},{},{},{})", c.r, c.g, c.b, f32::from(c.a) / 255.0)
    };
    match p {
        SvgPaint::None => "none".to_owned(),
        SvgPaint::Color(c) => color(c),
        SvgPaint::Url(u, fallback) => format!("url({u}) {}", fallback.as_ref().map_or_else(|| "none".to_owned(), color)),
    }
}

impl Writer<'_> {
    /// Writes element `n` and its subtree; `viewport` replaces the root's
    /// `width`/`height`.
    fn element(&mut self, n: NodeId, viewport: Option<(f32, f32)>) {
        let Some(e) = self.doc.node(n).as_element() else { return };
        let s = match self.styles.computed(n) {
            Some(s) if s.display != chrominos_css::properties::Display::None || self.in_defs => s,
            None if self.in_defs => &self.initial,
            _ => return,
        };
        let s = &s.clone();
        let name = e.local_name.as_str();
        let _ = write!(self.out, "<{name}");
        if viewport.is_some() {
            self.out.push_str(" xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"");
        }
        let mut style = String::new();
        for a in &e.attributes {
            let an = a.name.as_str();
            if viewport.is_some() && matches!(an, "width" | "height" | "x" | "y") || an.starts_with("xmlns") {
                continue;
            }
            if an == "style" {
                style.push_str(&a.value);
                continue;
            }
            if an == "id" {
                self.ids.insert(a.value.clone());
            }
            if matches!(an, "href" | "xlink:href")
                && let Some(id) = a.value.trim().strip_prefix('#')
            {
                self.refs.push(id.to_owned());
            }
            self.collect_url_refs(&a.value);
            if name == "image"
                && matches!(an, "href" | "xlink:href")
                && !a.value.trim().starts_with('#')
                && !a.value.trim().get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:"))
                && let Some(data) = (self.images)(a.value.trim())
            {
                let _ = write!(self.out, " {an}=\"{}\"", escape(&data));
                continue;
            }
            let _ = write!(self.out, " {an}=\"{}\"", escape(&a.value));
        }
        if let Some((w, h)) = viewport {
            let _ = write!(self.out, " width=\"{w}\" height=\"{h}\"");
        }
        self.collect_url_refs(&style);
        // A definition `<use>` instantiates inherits from the `<use>` (SVG 2
        // §5.6.3): it keeps only its own attributes and style.
        let paints: &[(&str, &SvgPaint)] = if self.in_defs { &[] } else { &[("fill", &s.fill), ("stroke", &s.stroke)] };
        if !self.in_defs {
            // For `currentcolor` inside instantiated definitions.
            let c = s.color;
            let _ = write!(style, ";color:rgba({},{},{},{})", c.r, c.g, c.b, f32::from(c.a) / 255.0);
        }
        for &(prop, v) in paints {
            if let SvgPaint::Url(u, _) = v
                && let Some(id) = u.strip_prefix('#')
            {
                self.refs.push(id.to_owned());
            }
            let _ = write!(style, ";{prop}:{}", paint(v, s));
        }
        if !self.in_defs {
            let _ = write!(
                style,
                ";stroke-width:{}",
                match s.stroke_width {
                    chrominos_style::LengthPercentage::Percent(p) => format!("{p}%"),
                    l => format!("{}", l.resolve(0.0)),
                }
            );
        }
        // The cascade's `opacity` and `visibility` too (Google's Material
        // select hides one of its two arrow polygons with a class rule,
        // `opacity: 0`). The outer `<svg>`'s own are painted with its box.
        if !self.in_defs && viewport.is_none() {
            let shown = if s.visibility == chrominos_css::properties::Visibility::Visible { "visible" } else { "hidden" };
            let _ = write!(style, ";opacity:{};visibility:{shown}", s.opacity.clamp(0.0, 1.0));
        }
        let _ = write!(self.out, " style=\"{}\">", escape(style.trim_start_matches(';')));
        let kids: Vec<NodeId> = self.doc.children(n).collect();
        for c in kids {
            match &self.doc.node(c).data {
                NodeData::Text(t) => self.out.push_str(&escape(t)),
                NodeData::Element(_) => self.element(c, None),
                _ => {}
            }
        }
        let _ = write!(self.out, "</{name}>");
    }

    fn collect_url_refs(&mut self, v: &str) {
        let mut rest = v;
        while let Some(i) = rest.find("url(") {
            let tail = &rest[i + 4..];
            let end = tail.find(')').unwrap_or(tail.len());
            if let Some(id) = tail[..end].trim().trim_matches(['"', '\'']).strip_prefix('#') {
                self.refs.push(id.to_owned());
            }
            rest = &tail[end..];
        }
    }
}
