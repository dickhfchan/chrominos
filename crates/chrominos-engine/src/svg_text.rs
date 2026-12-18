//! SVG text and bounding boxes (SVG 2 §11, §4.6.4; SRS FR-LAYOUT-15,
//! FR-JS-34). `resvg` is built without text (it would bring its own font
//! matching and shaping): `<text>` is laid out here with the page's fonts,
//! drawn as glyph outlines by [`crate::svg`] and measured for `getBBox()`.
//!
//! Laid out: `x`, `y`, `dx`, `dy` (lists place characters one by one),
//! `text-anchor` and `dominant-baseline` (as attributes or in `style`),
//! `<tspan>` and `<a>`, collapsed white space. Not: `textPath`, `rotate`,
//! `textLength`, vertical and right-to-left text.

use chrominos_css::properties::Display;
use chrominos_dom::{Document, NodeData, NodeId};
use chrominos_layout::LayoutContext;
use chrominos_style::{ComputedStyle, StyleMap};
use chrominos_text::{Font, FontContext, OutlineBuilder, ShapedRun, WebFonts};
use std::fmt::Write as _;
use std::sync::Arc;

/// The fonts text is laid out with.
#[derive(Clone, Copy)]
pub(crate) struct Fonts<'a>(pub Option<&'a WebFonts>);

impl Fonts<'_> {
    fn font(&self, s: &ComputedStyle) -> Font {
        let images = chrominos_layout::ImageSizes::new();
        LayoutContext { fonts: FontContext::global(), web_fonts: self.0, viewport_width: 0.0, viewport_height: 0.0, images: &images, cache: None }
            .font_for(s)
    }
}

/// Characters shaped together, at their place in the text's user space.
pub(crate) struct Piece {
    /// The element the characters are in (`<text>`, `<tspan>`, `<a>`).
    pub node: NodeId,
    x: f32,
    /// The alphabetic baseline.
    y: f32,
    font: Font,
    spacing: f32,
    run: Arc<ShapedRun>,
}

impl Piece {
    fn width(&self) -> f32 {
        #[allow(clippy::cast_precision_loss)]
        let n = self.run.glyphs.len() as f32;
        self.run.width + self.spacing * n
    }

    /// The characters' cell: advance by ascent and descent, as Blink's
    /// text fragments are.
    fn cell(&self) -> [f32; 4] {
        let m = FontContext::global().metrics(self.font);
        [self.x, self.y - m.ascent, self.width(), m.ascent + m.descent]
    }

    /// The glyph outlines as SVG path data.
    pub(crate) fn path(&self) -> String {
        let fonts = FontContext::global();
        let mut out = PathData { d: String::new(), k: 1.0, x: 0.0, y: 0.0 };
        #[allow(clippy::cast_precision_loss)]
        for (i, g) in self.run.glyphs.iter().enumerate() {
            out.k = self.font.size / f32::from(fonts.units_per_em(g.face));
            out.x = self.x + g.x + self.spacing * i as f32;
            out.y = self.y - g.y_offset;
            // A page's SVG text is written out again at every rendering,
            // and a variable font's outline is costly to work out: the
            // path of a glyph at a place is kept.
            let key = format!("{:?} {} {} {} {}", g.face, g.glyph_id, self.font.size.to_bits(), out.x.to_bits(), out.y.to_bits());
            let kept = GLYPH_PATHS.with_borrow(|m| m.get(&key).cloned());
            if let Some(d) = kept {
                out.d.push_str(&d);
                continue;
            }
            let from = out.d.len();
            fonts.outline_glyph(g.face, g.glyph_id, self.font.size, &mut out);
            GLYPH_PATHS.with_borrow_mut(|m| {
                if m.len() >= 20_000 {
                    m.clear();
                }
                m.insert(key, out.d[from..].to_owned());
            });
        }
        out.d
    }
}

thread_local! {
    /// [`Piece::path`]'s glyph paths, by face, glyph, size and place.
    static GLYPH_PATHS: std::cell::RefCell<std::collections::HashMap<String, String>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Writes outlines (font units, y up) as path data in user space.
struct PathData {
    d: String,
    k: f32,
    x: f32,
    y: f32,
}

impl PathData {
    fn op(&mut self, op: char, points: &[(f32, f32)]) {
        self.d.push(op);
        for (x, y) in points {
            let _ = write!(self.d, "{:.3} {:.3} ", self.x + x * self.k, self.y - y * self.k);
        }
    }
}

impl OutlineBuilder for PathData {
    fn move_to(&mut self, x: f32, y: f32) {
        self.op('M', &[(x, y)]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.op('L', &[(x, y)]);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.op('Q', &[(x1, y1), (x, y)]);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.op('C', &[(x1, y1), (x2, y2), (x, y)]);
    }
    fn close(&mut self) {
        self.d.push('Z');
    }
}

/// A length in user units: `percent_of` for percentages, `em` for `em`s.
fn length(v: &str, percent_of: f32, em: f32) -> Option<f32> {
    let v = v.trim();
    let unit = v.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | '+' | '-'));
    // `1e3` is a number, `1em` is not.
    if let Ok(n) = v.parse::<f32>() {
        return Some(n);
    }
    let n: f32 = v[..v.len() - unit.len()].parse().ok()?;
    let k = match unit.to_ascii_lowercase().as_str() {
        "px" => 1.0,
        "%" => percent_of / 100.0,
        "em" => em,
        "ex" => em / 2.0,
        "rem" => 16.0,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        _ => return None,
    };
    Some(n * k)
}

fn lengths(v: Option<&str>, percent_of: f32, em: f32) -> Vec<f32> {
    v.unwrap_or("").split([' ', ',', '\n', '\t', '\r']).filter(|p| !p.is_empty()).map_while(|p| length(p, percent_of, em)).collect()
}

/// An inherited property the cascade does not know, from the nearest
/// element with it in `style` or as an attribute, up to the outer `<svg>`.
fn inherited(doc: &Document, from: NodeId, prop: &str) -> Option<String> {
    let mut at = Some(from);
    while let Some(n) = at {
        let e = doc.node(n).as_element()?;
        let styled = e.attr("style").and_then(|s| {
            s.split(';').rev().find_map(|d| d.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(prop)).map(|(_, v)| v.trim().to_owned()))
        });
        if let Some(v) = styled.or_else(|| e.attr(prop).map(|v| v.trim().to_owned()))
            && v != "inherit"
        {
            return Some(v);
        }
        at = doc.node(n).parent();
    }
    None
}

/// The size percentages in `n` refer to: its nearest `<svg>`'s `viewBox`,
/// else that element's own size (`outer` for the outer one).
fn viewport(doc: &Document, n: NodeId, outer: (f32, f32)) -> (f32, f32) {
    let mut at = Some(n);
    while let Some(p) = at {
        let Some(e) = doc.node(p).as_element() else { break };
        if e.local_name == "svg" {
            if let [_, _, w, h] = lengths(e.attr("viewBox"), 0.0, 0.0)[..] {
                return (w, h);
            }
            let parent = doc.node(p).parent().and_then(|q| doc.node(q).as_element());
            if parent.is_some_and(|q| q.local_name == "svg" || q.local_name == "g") {
                let size = |a| e.attr(a).and_then(|v| length(v, 0.0, 16.0));
                if let (Some(w), Some(h)) = (size("width"), size("height")) {
                    return (w, h);
                }
            } else {
                return outer;
            }
        }
        at = doc.node(p).parent();
    }
    outer
}

enum Item {
    Open(NodeId),
    Text(NodeId, String),
}

fn collect(doc: &Document, styles: &StyleMap, n: NodeId, space: &mut bool, out: &mut Vec<Item>) {
    out.push(Item::Open(n));
    let kids: Vec<NodeId> = doc.children(n).collect();
    for c in kids {
        match &doc.node(c).data {
            NodeData::Text(t) => {
                let mut s = String::new();
                for ch in t.chars() {
                    let blank = matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c');
                    if !(blank && *space) {
                        s.push(if blank { ' ' } else { ch });
                    }
                    *space = blank;
                }
                if !s.is_empty() {
                    out.push(Item::Text(n, s));
                }
            }
            NodeData::Element(e)
                if matches!(e.local_name.as_str(), "tspan" | "a")
                    && styles.computed(c).is_none_or(|s| s.display != Display::None) =>
            {
                collect(doc, styles, c, space, out);
            }
            _ => {}
        }
    }
}

/// Lays out the `<text>` element `text`.
pub(crate) fn lay_out(doc: &Document, styles: &StyleMap, text: NodeId, fonts: Fonts<'_>, outer: (f32, f32)) -> Vec<Piece> {
    let mut items = Vec::new();
    collect(doc, styles, text, &mut true, &mut items);
    // White space at the end goes.
    if let Some(Item::Text(_, s)) = items.iter_mut().rev().find(|i| matches!(i, Item::Text(..))) {
        s.truncate(s.trim_end_matches(' ').len());
    }
    let initial = ComputedStyle::initial();
    let (vw, vh) = viewport(doc, text, outer);
    let mut pieces: Vec<Piece> = Vec::new();
    let (mut x, mut y) = (0.0_f32, 0.0_f32);
    // Positions given and not used yet, next first: x, y, dx, dy.
    let mut next: [Vec<f32>; 4] = Default::default();
    let mut chunk = 0;
    let end_chunk = |pieces: &mut Vec<Piece>, chunk: usize| {
        let Some(first) = pieces.get(chunk) else { return };
        let start = first.x;
        let end = pieces.last().map_or(start, |p| p.x + p.width());
        let shift = match inherited(doc, first.node, "text-anchor").as_deref() {
            Some("middle") => (end - start) / 2.0,
            Some("end") => end - start,
            _ => return,
        };
        for p in &mut pieces[chunk..] {
            p.x -= shift;
        }
    };
    for item in items {
        match item {
            Item::Open(n) => {
                let Some(e) = doc.node(n).as_element() else { continue };
                let em = styles.computed(n).map_or(initial.font_size, |s| s.font_size);
                for (slot, (a, of)) in next.iter_mut().zip([("x", vw), ("y", vh), ("dx", vw), ("dy", vh)]) {
                    let mut v = lengths(e.attr(a), of, em);
                    if !v.is_empty() {
                        v.reverse();
                        *slot = v;
                    }
                }
            }
            Item::Text(n, s) => {
                let style = styles.computed(n).map_or(&initial, |s| &**s);
                let font = fonts.font(style);
                let m = FontContext::global().metrics(font);
                let raise = match inherited(doc, n, "dominant-baseline").as_deref() {
                    Some("middle") => m.x_height / 2.0,
                    Some("central") => (m.ascent - m.descent) / 2.0,
                    Some("hanging") => m.ascent * 0.8,
                    Some("text-before-edge" | "text-top") => m.ascent,
                    Some("text-after-edge" | "text-bottom" | "ideographic") => -m.descent,
                    _ => 0.0,
                };
                let mut rest = s.as_str();
                while !rest.is_empty() {
                    let [nx, ny, dx, dy] = &mut next;
                    let (px, py) = (nx.pop(), ny.pop());
                    if px.is_some() || py.is_some() {
                        end_chunk(&mut pieces, chunk);
                        chunk = pieces.len();
                    }
                    x = px.unwrap_or(x) + dx.pop().unwrap_or(0.0);
                    y = py.unwrap_or(y) + dy.pop().unwrap_or(0.0);
                    // One character while positions are left, else the rest.
                    let at = if next.iter().all(Vec::is_empty) { rest.len() } else { rest.chars().next().map_or(0, char::len_utf8) };
                    let (now, later) = rest.split_at(at);
                    rest = later;
                    let p = Piece { node: n, x, y: y + raise, font, spacing: style.letter_spacing, run: FontContext::global().shape(now, font) };
                    x += p.width();
                    pieces.push(p);
                }
            }
        }
    }
    end_chunk(&mut pieces, chunk);
    pieces
}

/// The bounding box of an SVG graphics element in its own user space
/// (`getBBox()`, SVG 2 §4.6.4): the geometry of what it shows, without
/// strokes, clips, masks or filters, whatever its paint. `outer` is the
/// outer `<svg>`'s size. `None` when it shows nothing.
pub(crate) fn bounding_box(doc: &Document, styles: &StyleMap, node: NodeId, web: Option<&WebFonts>, outer: (f32, f32)) -> Option<[f32; 4]> {
    let s = styles.computed(node)?;
    if s.display == Display::None {
        return None;
    }
    let mut g = Geometry { doc, styles, fonts: Fonts(web), outer, out: String::new() };
    let (w, h) = viewport(doc, node, outer);
    let (w, h) = (if w > 0.0 { w } else { 100.0 }, if h > 0.0 { h } else { 100.0 });
    let _ = write!(g.out, "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\"><g fill=\"#000\" stroke=\"#000\" stroke-width=\"1\">");
    g.element(node, true, 0);
    g.out.push_str("</g></svg>");
    chrominos_gfx::svg_bounds(&g.out)
}

/// Writes an element's geometry alone as SVG.
struct Geometry<'a> {
    doc: &'a Document,
    styles: &'a StyleMap,
    fonts: Fonts<'a>,
    outer: (f32, f32),
    out: String,
}

impl Geometry<'_> {
    fn attrs(&mut self, n: NodeId, names: &[&str]) {
        let Some(e) = self.doc.node(n).as_element() else { return };
        for a in names {
            if let Some(v) = e.attr(a) {
                let _ = write!(self.out, " {a}=\"{}\"", crate::svg::escape(v));
            }
        }
    }

    fn children(&mut self, n: NodeId, depth: u32) {
        let kids: Vec<NodeId> = self.doc.children(n).collect();
        for c in kids {
            self.element(c, false, depth);
        }
    }

    fn rect(&mut self, [x, y, w, h]: [f32; 4]) {
        let _ = write!(self.out, "<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\"/>");
    }

    fn element(&mut self, n: NodeId, root: bool, depth: u32) {
        let Some(e) = self.doc.node(n).as_element() else { return };
        if depth > 64 || self.styles.computed(n).is_some_and(|s| s.display == Display::None) {
            return;
        }
        let name = e.local_name.as_str();
        let em = self.styles.computed(n).map_or(16.0, |s| s.font_size);
        // The element's own transform is outside its user space.
        let open = |g: &mut Self| {
            let _ = write!(g.out, "<g font-size=\"{em}\"");
            if !root {
                g.attrs(n, &["transform"]);
            }
            g.out.push('>');
        };
        match name {
            "g" | "a" | "switch" => {
                open(self);
                self.children(n, depth + 1);
            }
            "svg" if root => {
                open(self);
                self.children(n, depth + 1);
            }
            "svg" => {
                open(self);
                self.out.push_str("<svg");
                self.attrs(n, &["x", "y", "width", "height", "viewBox", "preserveAspectRatio"]);
                self.out.push('>');
                self.children(n, depth + 1);
                self.out.push_str("</svg>");
            }
            "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
                open(self);
                let _ = write!(self.out, "<{name}");
                self.attrs(n, &["d", "x", "y", "width", "height", "rx", "ry", "cx", "cy", "r", "x1", "y1", "x2", "y2", "points"]);
                self.out.push_str("/>");
            }
            "image" | "foreignObject" => {
                open(self);
                self.out.push_str("<rect");
                self.attrs(n, &["x", "y", "width", "height"]);
                self.out.push_str("/>");
            }
            "text" => {
                open(self);
                for p in lay_out(self.doc, self.styles, n, self.fonts, self.outer) {
                    self.rect(p.cell());
                }
            }
            "tspan" => {
                open(self);
                let mut text = n;
                while let Some(p) = self.doc.node(text).parent() {
                    text = p;
                    if self.doc.node(p).as_element().is_some_and(|e| e.local_name == "text") {
                        break;
                    }
                }
                for p in lay_out(self.doc, self.styles, text, self.fonts, self.outer) {
                    let mut at = Some(p.node);
                    while at.is_some_and(|a| a != n && a != text) {
                        at = at.and_then(|a| self.doc.node(a).parent());
                    }
                    if at == Some(n) {
                        self.rect(p.cell());
                    }
                }
            }
            "use" => {
                let (vw, vh) = viewport(self.doc, n, self.outer);
                let at = |a: &str, of: f32| e.attr(a).and_then(|v| length(v, of, em)).unwrap_or(0.0);
                let (x, y) = (at("x", vw), at("y", vh));
                let target = e.attr("href").or_else(|| e.attr("xlink:href")).and_then(|h| h.trim().strip_prefix('#')).and_then(|id| crate::svg::find_id(self.doc, id));
                open(self);
                if let Some(t) = target {
                    let _ = write!(self.out, "<g transform=\"translate({x} {y})\">");
                    if let Some(te) = self.doc.node(t).as_element().filter(|te| matches!(te.local_name.as_str(), "symbol" | "svg")) {
                        self.out.push_str("<svg");
                        for a in ["width", "height"] {
                            let v = e.attr(a).or_else(|| te.attr(a)).unwrap_or("100%");
                            let _ = write!(self.out, " {a}=\"{}\"", crate::svg::escape(v));
                        }
                        self.attrs(t, &["viewBox", "preserveAspectRatio"]);
                        self.out.push('>');
                        // Each level of `<use>` counts: they may nest.
                        self.children(t, depth + 8);
                        self.out.push_str("</svg>");
                    } else {
                        self.element(t, false, depth + 8);
                    }
                    self.out.push_str("</g>");
                }
            }
            _ => return,
        }
        self.out.push_str("</g>");
    }
}
