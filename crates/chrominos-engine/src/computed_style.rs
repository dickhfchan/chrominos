//! `getComputedStyle()` (FR-JS-5, CSSOM §9): the resolved values of an
//! element's properties, serialised as Chrome serialises them. Most are the
//! computed value; for a rendered box, `width`, `height`, margins, padding,
//! the insets and `line-height` are the used values layout chose (CSSOM's
//! resolved-value special cases). Properties the style engine does not
//! compute are left out (the script layer then reads them as `""`).

use chrominos_css::properties::{BorderStyle, BoxSizing, Display, FontFamily, ListStyleType, TextAlign, WhiteSpace};
use chrominos_css::values::Rgba;
use chrominos_dom::{Document, NodeId};
use chrominos_layout::{BoxFragment, Rect};
use chrominos_style::{
    ComputedStyle, ContentAlignment, FlexWrap, ItemAlignment, LengthPercentage, LengthPercentageAuto, LineHeight, Position, StyleMap,
    TransformOp, VerticalAlign,
};

/// What resolving needs: the document, its styles and its layout.
pub(crate) struct Resolver<'a> {
    pub doc: &'a Document,
    pub styles: &'a StyleMap,
    pub root: Option<&'a BoxFragment>,
    /// Where the nodes' boxes are in `root`.
    pub index: &'a crate::FragmentIndex,
    pub viewport: (f32, f32),
}

/// A number as CSS serialises it: at most six significant digits, no
/// trailing zeros.
pub(crate) fn num(v: f32) -> String {
    if !v.is_finite() {
        return "0".to_owned();
    }
    if v == v.round() && v.abs() < 1e7 {
        return format!("{}", v.round() as i64);
    }
    let digits = 6 - (v.abs().log10().floor() as i32 + 1);
    let s = format!("{:.*}", digits.clamp(0, 6) as usize, v);
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s };
    if s == "-0" { "0".to_owned() } else { s }
}

fn px(v: f32) -> String {
    format!("{}px", num(v))
}

/// `rgb(r, g, b)`, or `rgba(r, g, b, a)` with the shortest alpha that
/// maps back to the same byte (Chrome's rule).
pub(crate) fn color(c: Rgba) -> String {
    if c.a == 255 {
        return format!("rgb({}, {}, {})", c.r, c.g, c.b);
    }
    let exact = f32::from(c.a) / 255.0;
    let alpha = [2usize, 3, 4]
        .iter()
        .map(|&d| format!("{exact:.d$}"))
        .find(|s| s.parse::<f32>().is_ok_and(|v| (v * 255.0).round() as u8 == c.a))
        .unwrap_or_else(|| format!("{exact:.6}"));
    let alpha = if alpha.contains('.') { alpha.trim_end_matches('0').trim_end_matches('.').to_owned() } else { alpha };
    format!("rgba({}, {}, {}, {alpha})", c.r, c.g, c.b)
}

/// A Rust variant name in CSS keyword form: `InlineBlock` → `inline-block`.
fn kebab(v: impl std::fmt::Debug) -> String {
    let name = format!("{v:?}");
    let mut out = String::with_capacity(name.len() + 4);
    for (i, ch) in name.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// `calc(P% + Xpx)`, as Chrome serialises a computed mix.
fn mix(px_part: f32, percent: f32) -> String {
    if px_part < 0.0 { format!("calc({}% - {})", num(percent), px(-px_part)) } else { format!("calc({}% + {})", num(percent), px(px_part)) }
}

fn lp(v: &LengthPercentage) -> String {
    match v {
        LengthPercentage::Px(v) => px(*v),
        LengthPercentage::Percent(p) => format!("{}%", num(*p)),
        LengthPercentage::Calc { px: x, percent } => mix(*x, *percent),
        LengthPercentage::Expr(_) => px(v.resolve(0.0)),
    }
}

fn lpa(v: &LengthPercentageAuto) -> String {
    match v {
        LengthPercentageAuto::Auto => "auto".to_owned(),
        LengthPercentageAuto::Px(v) => px(*v),
        LengthPercentageAuto::Percent(p) => format!("{}%", num(*p)),
        LengthPercentageAuto::Calc { px: x, percent } => mix(*x, *percent),
        LengthPercentageAuto::Expr(_) => px(v.resolve(0.0).unwrap_or(0.0)),
    }
}

fn family(f: &FontFamily) -> String {
    match f {
        FontFamily::Named(n) if n.contains(' ') || n.chars().next().is_some_and(|c| c.is_ascii_digit()) => format!("\"{n}\""),
        FontFamily::Named(n) => n.clone(),
        other => kebab(other),
    }
}

impl Resolver<'_> {
    fn fragment(&self, node: NodeId) -> Option<&BoxFragment> {
        self.root.and_then(|r| self.index.get(r, node))
    }

    /// `node`'s content, padding, border and margin boxes (DevTools' box
    /// model, ADR-0041), in document coordinates.
    pub(crate) fn boxes(&self, node: NodeId) -> Option<[Rect; 4]> {
        let f = self.fragment(node)?;
        let (b, s) = (f.border_box, &f.style);
        let cbw = self.containing_block(node).width;
        let w = s.border_width;
        let padding = Rect::new(b.x + w[3], b.y + w[0], (b.width - w[1] - w[3]).max(0.0), (b.height - w[0] - w[2]).max(0.0));
        let m = s.margin.map(|m| m.resolve(cbw).unwrap_or(0.0));
        let margin = Rect::new(b.x - m[3], b.y - m[0], b.width + m[1] + m[3], b.height + m[0] + m[2]);
        Some([self.content_box(f, node), padding, b, margin])
    }

    /// The content box of a fragment.
    fn content_box(&self, f: &BoxFragment, node: NodeId) -> Rect {
        let (b, s) = (f.border_box, &f.style);
        let cbw = self.containing_block(node).width;
        let p = s.padding.map(|p| p.resolve(cbw));
        let w = s.border_width;
        Rect::new(
            b.x + w[3] + p[3],
            b.y + w[0] + p[0],
            (b.width - w[1] - w[3] - p[1] - p[3]).max(0.0),
            (b.height - w[0] - w[2] - p[0] - p[2]).max(0.0),
        )
    }

    /// The containing block of `node`'s box (CSS 2 §10.1): the content box
    /// of the parent's box for boxes in flow, the padding box of the nearest
    /// positioned ancestor for absolute ones, the viewport for fixed ones
    /// and the root.
    fn containing_block(&self, node: NodeId) -> Rect {
        let icb = Rect::new(0.0, 0.0, self.viewport.0, self.viewport.1);
        let position = self.styles.computed(node).map_or(Position::Static, |s| s.position);
        if position == Position::Fixed {
            return icb;
        }
        let mut a = self.doc.node(node).parent();
        while let Some(p) = a {
            if self.doc.node(p).as_element().is_none() {
                return icb;
            }
            if let Some(f) = self.fragment(p) {
                if position != Position::Absolute {
                    return self.content_box(f, p);
                }
                if f.style.is_positioned() {
                    let (b, w) = (f.border_box, f.style.border_width);
                    return Rect::new(b.x + w[3], b.y + w[0], (b.width - w[1] - w[3]).max(0.0), (b.height - w[0] - w[2]).max(0.0));
                }
            }
            a = self.doc.node(p).parent();
        }
        icb
    }

    /// The resolved values of `node`'s properties, alphabetically.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn resolve(&self, node: NodeId) -> Option<Vec<(&'static str, String)>> {
        let s: &ComputedStyle = self.styles.computed(node)?;
        // A box of its own (not an inline box split over lines).
        let frag = self.fragment(node).filter(|f| {
            !matches!(f.style.display, Display::Inline)
                || self.doc.node(node).as_element().is_some_and(|e| {
                    matches!(e.local_name.as_str(), "img" | "input" | "iframe" | "canvas" | "video" | "select" | "textarea" | "button")
                })
        });
        let cb = self.containing_block(node);
        let mut out: Vec<(&'static str, String)> = Vec::with_capacity(96);
        let mut put = |k: &'static str, v: String| out.push((k, v));

        // Used box values.
        let pad = s.padding.map(|p| p.resolve(cb.width));
        let margin = |i: usize| -> String {
            match (&s.margin[i], frag) {
                (m, Some(_)) if !m.is_auto() => px(m.resolve(cb.width).unwrap_or(0.0)),
                (LengthPercentageAuto::Auto, Some(f)) if s.position != Position::Absolute && s.position != Position::Fixed => {
                    let b = f.border_box;
                    px(match i {
                        3 => b.x - cb.x,
                        1 => cb.right() - b.right(),
                        _ => 0.0,
                    })
                }
                (LengthPercentageAuto::Auto, Some(_)) => "0px".to_owned(),
                (m, _) => lpa(m),
            }
        };
        let margins = [margin(0), margin(1), margin(2), margin(3)];
        let (width, height) = match frag {
            Some(f) => {
                let b = f.border_box;
                let w = s.border_width;
                if s.box_sizing == BoxSizing::BorderBox {
                    (px(b.width), px(b.height))
                } else {
                    (px((b.width - w[1] - w[3] - pad[1] - pad[3]).max(0.0)), px((b.height - w[0] - w[2] - pad[0] - pad[2]).max(0.0)))
                }
            }
            None => (lpa(&s.width), lpa(&s.height)),
        };
        let inset = |i: usize| -> String {
            let horizontal = i == 1 || i == 3;
            let base = if horizontal { cb.width } else { cb.height };
            match (s.position, frag) {
                (Position::Static, _) | (_, None) => lpa(&s.inset[i]),
                (Position::Relative | Position::Sticky, Some(_)) => {
                    let opp = (i + 2) % 4;
                    match (s.inset[i].resolve(base), s.inset[opp].resolve(base)) {
                        (Some(v), _) => px(v),
                        (None, Some(o)) if s.position == Position::Relative => px(-o),
                        _ if s.position == Position::Sticky => "auto".to_owned(),
                        _ => "0px".to_owned(),
                    }
                }
                (_, Some(f)) => {
                    let b = f.border_box;
                    let m = |k: usize| s.margin[k].resolve(cb.width).unwrap_or(0.0);
                    px(match i {
                        0 => b.y - m(0) - cb.y,
                        1 => cb.right() - b.right() - m(1),
                        2 => cb.bottom() - b.bottom() - m(2),
                        _ => b.x - m(3) - cb.x,
                    })
                }
            }
        };

        let content = |a: ContentAlignment| match a {
            ContentAlignment::Normal => "normal".to_owned(),
            other => kebab(other),
        };
        let item = |a: ItemAlignment| kebab(a);
        put("align-content", content(s.align_content));
        put("align-items", item(s.align_items));
        put("align-self", item(s.align_self));
        put("background-color", color(s.background_color));
        let sides = ["top", "right", "bottom", "left"];
        let names_color = ["border-bottom-color", "border-left-color", "border-right-color", "border-top-color"];
        let idx = |name: &str| sides.iter().position(|&x| name.contains(x)).unwrap_or(0);
        for n in names_color {
            put(n, color(s.border_color[idx(n)]));
        }
        let style_kw = |b: BorderStyle| kebab(b);
        for n in ["border-bottom-style", "border-left-style", "border-right-style", "border-top-style"] {
            put(n, style_kw(s.border_style[idx(n)]));
        }
        for n in ["border-bottom-width", "border-left-width", "border-right-width", "border-top-width"] {
            put(n, px(s.border_width[idx(n)]));
        }
        put("border-collapse", kebab(s.border_collapse));
        put(
            "border-spacing",
            if s.border_spacing.0 == s.border_spacing.1 {
                px(s.border_spacing.0)
            } else {
                format!("{} {}", px(s.border_spacing.0), px(s.border_spacing.1))
            },
        );
        put("bottom", inset(2));
        put("box-sizing", kebab(s.box_sizing));
        put("overflow-anchor", if s.overflow_anchor_none { "none" } else { "auto" }.to_owned());
        put("object-fit", ["fill", "contain", "cover", "none", "scale-down"][usize::from(s.object_fit.min(4))].to_owned());
        put("clear", kebab(s.clear));
        put(
            "clip",
            match s.clip {
                None => "auto".to_owned(),
                Some(c) => format!("rect({})", c.iter().map(|v| v.map_or_else(|| "auto".to_owned(), px)).collect::<Vec<_>>().join(", ")),
            },
        );
        put("clip-path", clip_path(s));
        put("color", color(s.color));
        put(
            "display",
            match s.display {
                Display::WebkitBox => "-webkit-box".to_owned(),
                Display::WebkitInlineBox => "-webkit-inline-box".to_owned(),
                other => kebab(other),
            },
        );
        // The 2009 flexbox properties (Chrome's `-webkit-box-*`) and
        // `-webkit-line-clamp`.
        let l = s.legacy_box;
        put("-webkit-box-align", kebab(l.align));
        put("-webkit-box-direction", (if l.reverse { "reverse" } else { "normal" }).to_owned());
        put("-webkit-box-flex", num(l.flex));
        put("-webkit-box-ordinal-group", l.ordinal_group.to_string());
        put("-webkit-box-orient", (if l.vertical { "vertical" } else { "horizontal" }).to_owned());
        put("-webkit-box-pack", kebab(l.pack));
        put("-webkit-line-clamp", s.line_clamp.map_or_else(|| "none".to_owned(), |n| n.to_string()));
        put("flex-basis", lpa(&s.flex_basis));
        put("flex-direction", kebab(s.flex_direction));
        put("flex-grow", num(s.flex_grow));
        put("flex-shrink", num(s.flex_shrink));
        put(
            "flex-wrap",
            match s.flex_wrap {
                FlexWrap::NoWrap => "nowrap".to_owned(),
                other => kebab(other),
            },
        );
        put("float", kebab(s.float));
        put("font-family", s.font_family.iter().map(family).collect::<Vec<_>>().join(", "));
        put("font-size", px(s.font_size));
        put("font-style", kebab(s.font_style));
        put("font-weight", s.font_weight.to_string());
        put("height", height);
        put("justify-content", content(s.justify_content));
        put("left", inset(3));
        put(
            "line-height",
            match &s.line_height {
                LineHeight::Normal => "normal".to_owned(),
                LineHeight::Number(n) => px(n * s.font_size),
                LineHeight::Px(v) => px(*v),
            },
        );
        put(
            "list-style-type",
            match s.list_style_type {
                ListStyleType::None => "none".to_owned(),
                other => kebab(other),
            },
        );
        put("margin-bottom", margins[2].clone());
        put("margin-left", margins[3].clone());
        put("margin-right", margins[1].clone());
        put("margin-top", margins[0].clone());
        put(
            "max-height",
            match s.max_height {
                LengthPercentageAuto::Auto => "none".to_owned(),
                ref v => lpa(v),
            },
        );
        put(
            "max-width",
            match s.max_width {
                LengthPercentageAuto::Auto => "none".to_owned(),
                ref v => lpa(v),
            },
        );
        // `auto` resolves to 0 except on flex (and grid) items (CSS Sizing 3
        // §5.2, Blink's ComputedStyleUtils::MinWidthOrMinHeightAuto).
        let in_flex = self
            .doc
            .node(node)
            .parent()
            .and_then(|p| self.styles.computed(p))
            .is_some_and(|p| matches!(p.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid));
        let min = |v: &LengthPercentageAuto| if v.is_auto() && !in_flex { "0px".to_owned() } else { lpa(v) };
        put("min-height", min(&s.min_height));
        put("min-width", min(&s.min_width));
        put("opacity", num(s.opacity));
        let secs = |v: &[f32]| v.iter().map(|t| format!("{}s", num(*t))).collect::<Vec<_>>().join(", ");
        put("transition-delay", secs(&s.transition_delay));
        put("transition-duration", secs(&s.transition_duration));
        put("transition-property", s.transition_property.join(", "));
        put(
            "transition-timing-function",
            s.transition_timing_function.iter().map(|e| crate::transitions::easing_text(*e)).collect::<Vec<_>>().join(", "),
        );
        put("order", s.order.to_string());
        put("overflow-x", kebab(s.overflow_x));
        put("overflow-y", kebab(s.overflow_y));
        put("padding-bottom", if frag.is_some() { px(pad[2]) } else { lp(&s.padding[2]) });
        put("padding-left", if frag.is_some() { px(pad[3]) } else { lp(&s.padding[3]) });
        put("padding-right", if frag.is_some() { px(pad[1]) } else { lp(&s.padding[1]) });
        put("padding-top", if frag.is_some() { px(pad[0]) } else { lp(&s.padding[0]) });
        put("pointer-events", kebab(s.pointer_events));
        put("position", kebab(s.position));
        put("right", inset(1));
        put(
            "text-align",
            match s.text_align {
                TextAlign::Start => "start".to_owned(),
                TextAlign::WebkitLeft => "-webkit-left".to_owned(),
                TextAlign::WebkitRight => "-webkit-right".to_owned(),
                TextAlign::WebkitCenter => "-webkit-center".to_owned(),
                other => kebab(other),
            },
        );
        let d = s.text_decoration_line;
        let lines: Vec<&str> = [(d.underline, "underline"), (d.overline, "overline"), (d.line_through, "line-through")]
            .iter()
            .filter(|x| x.0)
            .map(|x| x.1)
            .collect();
        put("text-decoration-line", if lines.is_empty() { "none".to_owned() } else { lines.join(" ") });
        put("text-transform", kebab(s.text_transform));
        put("top", inset(0));
        put("transform", transform(s, frag));
        put(
            "vertical-align",
            match &s.vertical_align {
                VerticalAlign::Shift(l) => lp(l),
                other => kebab(other),
            },
        );
        put("visibility", kebab(s.visibility));
        put(
            "white-space",
            match s.white_space {
                WhiteSpace::Nowrap => "nowrap".to_owned(),
                other => kebab(other),
            },
        );
        put("width", width);
        put("z-index", s.z_index.map_or_else(|| "auto".to_owned(), |z| z.to_string()));
        // Shorthands scripts commonly read.
        let ov =
            if s.overflow_x == s.overflow_y { kebab(s.overflow_x) } else { format!("{} {}", kebab(s.overflow_x), kebab(s.overflow_y)) };
        out.push(("overflow", ov));
        out.push(("float", kebab(s.float)));
        out.sort_by_key(|(k, _)| *k);
        out.dedup_by_key(|(k, _)| *k);
        Some(out)
    }
}

/// `transform`: `none`, or the composed `matrix(a, b, c, d, e, f)` with
/// percentages of the border box.
/// `clip-path` as Chrome serialises its computed value: default radii and
/// centres left out, positions as offsets from the top left, `xywh()` and
/// `rect()` as `inset()`, path data absolute.
fn clip_path(s: &ComputedStyle) -> String {
    use chrominos_css::shapes::PathSegment as P;
    use chrominos_style::{BasicShape, ClipPath, ShapeRadius};
    let Some(c) = s.clip_path.as_deref() else { return "none".to_owned() };
    let (shape, reference) = match c {
        ClipPath::Url(u) => return format!("url(\"{u}\")"),
        ClipPath::Shape { shape, reference } => (shape, reference),
    };
    let radius = |r: &ShapeRadius| match r {
        ShapeRadius::ClosestSide => "closest-side".to_owned(),
        ShapeRadius::FarthestSide => "farthest-side".to_owned(),
        ShapeRadius::Length(l) => lp(l),
    };
    let at = |a: &Option<(LengthPercentage, LengthPercentage)>| a.as_ref().map(|(x, y)| format!("at {} {}", lp(x), lp(y)));
    let join = |parts: Vec<Option<String>>| parts.into_iter().flatten().collect::<Vec<_>>().join(" ");
    // One to four values, shortened as `margin` serialises.
    let sides = |v: [String; 4]| -> String {
        let n = if v[3] != v[1] {
            4
        } else if v[2] != v[0] {
            3
        } else if v[1] != v[0] {
            2
        } else {
            1
        };
        v[..n].join(" ")
    };
    let text = shape.as_ref().map(|shape| match shape {
        BasicShape::Circle { radius: r, at: a } => {
            let r = (*r != ShapeRadius::ClosestSide).then(|| radius(r));
            format!("circle({})", join(vec![r, at(a)]))
        }
        BasicShape::Ellipse { rx, ry, at: a } => {
            let r = (*rx != ShapeRadius::ClosestSide || *ry != ShapeRadius::ClosestSide).then(|| format!("{} {}", radius(rx), radius(ry)));
            format!("ellipse({})", join(vec![r, at(a)]))
        }
        BasicShape::Polygon { evenodd, points } => {
            let pts = points.iter().map(|(x, y)| format!("{} {}", lp(x), lp(y))).collect::<Vec<_>>().join(", ");
            format!("polygon({}{pts})", if *evenodd { "evenodd, " } else { "" })
        }
        BasicShape::Inset { sides: v, radii } => {
            let mut out = format!("inset({}", sides(v.map(|l| lp(&l))));
            let zero = |l: &LengthPercentage| l.resolve(100.0) == 0.0 && !matches!(l, LengthPercentage::Expr(_));
            if !radii.iter().all(|(h, v)| zero(h) && zero(v)) {
                let h = sides(radii.map(|(h, _)| lp(&h)));
                let v = sides(radii.map(|(_, v)| lp(&v)));
                out.push_str(" round ");
                out.push_str(&h);
                if v != h {
                    out.push_str(" / ");
                    out.push_str(&v);
                }
            }
            out.push(')');
            out
        }
        BasicShape::Path { evenodd, segments } => {
            let mut d = Vec::new();
            for seg in segments.iter() {
                let nums = |c: &str, v: &[f32]| std::iter::once(c.to_owned()).chain(v.iter().map(|&n| num(n))).collect::<Vec<_>>().join(" ");
                d.push(match *seg {
                    P::Move(x, y) => nums("M", &[x, y]),
                    P::Line(x, y) => nums("L", &[x, y]),
                    P::Horizontal(x) => nums("H", &[x]),
                    P::Vertical(y) => nums("V", &[y]),
                    P::Cubic(v) => nums("C", &v),
                    P::SmoothCubic(v) => nums("S", &v),
                    P::Quad(v) => nums("Q", &v),
                    P::SmoothQuad(x, y) => nums("T", &[x, y]),
                    P::Arc { rx, ry, angle, large, sweep, x, y } => {
                        nums("A", &[rx, ry, angle, f32::from(u8::from(large)), f32::from(u8::from(sweep)), x, y])
                    }
                    P::Close => "Z".to_owned(),
                });
            }
            format!("path({}\"{}\")", if *evenodd { "evenodd, " } else { "" }, d.join(" "))
        }
    });
    join(vec![text, reference.map(|r| r.name().to_owned())])
}

fn transform(s: &ComputedStyle, frag: Option<&BoxFragment>) -> String {
    if s.transform.is_empty() {
        return "none".to_owned();
    }
    let (w, h) = frag.map_or((0.0, 0.0), |f| (f.border_box.width, f.border_box.height));
    let mul = |a: [f32; 6], b: [f32; 6]| {
        [
            a[0] * b[0] + a[2] * b[1],
            a[1] * b[0] + a[3] * b[1],
            a[0] * b[2] + a[2] * b[3],
            a[1] * b[2] + a[3] * b[3],
            a[0] * b[4] + a[2] * b[5] + a[4],
            a[1] * b[4] + a[3] * b[5] + a[5],
        ]
    };
    let mut m = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    for op in s.transform.iter() {
        let t = match op {
            TransformOp::Matrix(x) => *x,
            TransformOp::Translate(x, y) => [1.0, 0.0, 0.0, 1.0, x.resolve(w), y.resolve(h)],
            TransformOp::Scale(x, y) => [*x, 0.0, 0.0, *y, 0.0, 0.0],
            TransformOp::Rotate(a) => [a.cos(), a.sin(), -a.sin(), a.cos(), 0.0, 0.0],
            TransformOp::Skew(x, y) => [1.0, y.tan(), x.tan(), 1.0, 0.0, 0.0],
        };
        m = mul(m, t);
    }
    format!("matrix({})", m.iter().map(|v| num(*v)).collect::<Vec<_>>().join(", "))
}
