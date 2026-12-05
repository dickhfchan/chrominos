//! The cascade ([CSS Cascade 4 §6]) and computed-value resolution.
//!
//! For each element, in tree order:
//! 1. **Collect** declarations from matching rules (UA sheet, author sheets,
//!    the `style` attribute).
//! 2. **Sort** by origin & importance, then specificity, then source order.
//! 3. **Pick winners** — the last declaration per longhand.
//! 4. **Compute** values in dependency order: font properties first (since
//!    `em` depends on font-size), then `color` (for `currentcolor`), then the
//!    rest.
//!
//! [CSS Cascade 4 §6]: https://www.w3.org/TR/css-cascade-4/#cascading

use crate::computed::{
    ComputedStyle, DEFAULT_FONT_SIZE, DEFAULT_MONOSPACE_FONT_SIZE, LengthPercentage, LengthPercentageAuto, LineHeight, TransformOp,
    VerticalAlign,
};
use crate::dom_adapter::DomElement;
use chrominos_css::properties::{Display, FontSize, FontWeight, LineHeight as SpecifiedLineHeight, Overflow, PropertyValue};
use chrominos_css::values::{self, Color, Length, Rgba};
use chrominos_css::{Declaration, DeclaredValue, MediaEnvironment, MediaQueryList, PropertyId, Specificity, Stylesheet};
use chrominos_dom::{Document, NodeId};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// Where a declaration came from; ordering is cascade precedence for
/// *normal* declarations (important ones reverse the origin order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    /// The browser's built-in stylesheet.
    UserAgent,
    /// Page stylesheets and `style` attributes.
    Author,
}

/// Computed styles for a document, indexed by [`NodeId`].
#[derive(Clone, Debug, Default)]
pub struct StyleMap {
    styles: Vec<Option<Arc<ComputedStyle>>>,
}

impl StyleMap {
    /// The computed style of an element, or `None` for non-elements and
    /// elements inside `display: none` subtrees.
    #[must_use]
    pub fn get(&self, node: NodeId) -> Option<&Arc<ComputedStyle>> {
        self.styles.get(node.index()).and_then(Option::as_ref)
    }
}

/// The user-agent stylesheet, parsed once.
pub fn user_agent_stylesheet() -> &'static Stylesheet {
    static UA: OnceLock<Stylesheet> = OnceLock::new();
    UA.get_or_init(|| Stylesheet::parse(include_str!("ua.css")))
}

/// Inputs to style resolution.
pub struct StyleContext<'a> {
    /// Author stylesheets in document order.
    pub author_sheets: &'a [Stylesheet],
    /// Viewport, for media queries and viewport units.
    pub viewport: MediaEnvironment,
}

/// A matched declaration with its sort key.
struct Matched<'a> {
    decl: &'a Declaration,
    origin: Origin,
    specificity: Specificity,
    order: usize,
}

impl Matched<'_> {
    /// Cascade sort key: (precedence band, specificity, order).
    fn key(&self) -> (u8, Specificity, usize) {
        let band = match (self.origin, self.decl.important) {
            (Origin::UserAgent, false) => 0,
            (Origin::Author, false) => 1,
            (Origin::Author, true) => 2,
            (Origin::UserAgent, true) => 3,
        };
        (band, self.specificity, self.order)
    }
}

/// Computes styles for every element in `doc`.
#[must_use]
pub fn compute_styles(doc: &Document, ctx: &StyleContext<'_>) -> StyleMap {
    let env = ctx.viewport;
    let media = |q: &MediaQueryList| q.matches(&env);
    // Flatten applicable rules once: (origin, rule).
    let mut rules = Vec::new();
    for r in user_agent_stylesheet().style_rules(&media) {
        rules.push((Origin::UserAgent, r));
    }
    for sheet in ctx.author_sheets {
        for r in sheet.style_rules(&media) {
            rules.push((Origin::Author, r));
        }
    }

    let mut map = StyleMap { styles: vec![None; doc.len()] };
    let Some(root) = doc.document_element() else { return map };
    let mut root_font_size = DEFAULT_FONT_SIZE;
    // Iterative DFS carrying the parent style.
    let mut stack: Vec<(NodeId, Option<Arc<ComputedStyle>>)> = vec![(root, None)];
    while let Some((node, parent_style)) = stack.pop() {
        let Some(el) = doc.node(node).as_element() else { continue };
        let dom_el = DomElement::new(doc, node);

        let mut matched: Vec<Matched<'_>> = Vec::new();
        let mut order = 0usize;
        for (origin, rule) in &rules {
            let best = rule
                .selectors
                .iter()
                .filter(|s| s.pseudo_element.is_none() && s.matches(dom_el))
                .map(chrominos_css::Selector::specificity)
                .max();
            if let Some(specificity) = best {
                for decl in &rule.declarations {
                    matched.push(Matched { decl, origin: *origin, specificity, order });
                    order += 1;
                }
            } else {
                order += rule.declarations.len();
            }
        }
        // Presentational hints (`<img width=…>`): author origin, below every
        // author rule (HTML §15.3.1, Blink's
        // `CollectStyleForPresentationAttribute`).
        let hints = presentational_hints(el);
        for decl in &hints {
            matched.push(Matched { decl, origin: Origin::Author, specificity: Specificity(0, 0, 0), order: 0 });
        }
        // The style attribute: author origin, beats any selector.
        let inline: Vec<Declaration> = el.attr("style").map(chrominos_css::parse_declaration_list).unwrap_or_default();
        for decl in &inline {
            matched.push(Matched { decl, origin: Origin::Author, specificity: Specificity(u32::MAX, 0, 0), order });
            order += 1;
        }
        matched.sort_by_key(Matched::key);

        let mut winners: HashMap<PropertyId, &DeclaredValue> = HashMap::new();
        for m in &matched {
            winners.insert(m.decl.property, &m.decl.value);
        }

        let is_root = parent_style.is_none();
        let parent = parent_style.as_deref();
        let mut style = compute(&winners, parent, root_font_size, &env);
        if is_root {
            root_font_size = style.font_size;
            // The root element is always blockified (CSS Display 3 §2.7).
            style.display = blockify(style.display);
        }
        if style.display == Display::None {
            continue; // No styles for the subtree: it generates no boxes.
        }
        let style = Arc::new(style);
        map.styles[node.index()] = Some(Arc::clone(&style));
        let children: Vec<NodeId> = doc.children(node).collect();
        for child in children.into_iter().rev() {
            stack.push((child, Some(Arc::clone(&style))));
        }
    }
    map
}

fn blockify(d: Display) -> Display {
    match d {
        Display::Inline | Display::InlineBlock | Display::Contents => Display::Block,
        Display::InlineFlex => Display::Flex,
        Display::InlineGrid => Display::Grid,
        Display::InlineTable => Display::Table,
        Display::TableRowGroup
        | Display::TableHeaderGroup
        | Display::TableFooterGroup
        | Display::TableRow
        | Display::TableCell
        | Display::TableColumnGroup
        | Display::TableColumn
        | Display::TableCaption => Display::Block,
        other => other,
    }
}

/// Resolution context for one element.
struct Ctx<'a> {
    parent: &'a ComputedStyle,
    root_font_size: f32,
    env: &'a MediaEnvironment,
}

impl Ctx<'_> {
    /// Resolves a length using `font_size` for `em` units.
    fn length(&self, l: Length, font_size: f32) -> f32 {
        match l {
            Length::Px(v) => v,
            Length::Em(v) => v * font_size,
            Length::Rem(v) => v * self.root_font_size,
            Length::Ex(v) | Length::Ch(v) => v * font_size * 0.5,
            Length::Vw(v) => v * self.env.width / 100.0,
            Length::Vh(v) => v * self.env.height / 100.0,
            Length::Vmin(v) => v * self.env.width.min(self.env.height) / 100.0,
            Length::Vmax(v) => v * self.env.width.max(self.env.height) / 100.0,
        }
    }

    fn lp(&self, v: values::LengthPercentage, font_size: f32) -> LengthPercentage {
        match v {
            values::LengthPercentage::Length(l) => LengthPercentage::Px(self.length(l, font_size)),
            values::LengthPercentage::Percent(p) => LengthPercentage::Percent(p),
        }
    }

    fn lpa(&self, v: values::LengthPercentageAuto, font_size: f32) -> LengthPercentageAuto {
        match v {
            values::LengthPercentageAuto::Auto => LengthPercentageAuto::Auto,
            values::LengthPercentageAuto::LengthPercentage(lp) => match self.lp(lp, font_size) {
                LengthPercentage::Px(px) => LengthPercentageAuto::Px(px),
                LengthPercentage::Percent(p) => LengthPercentageAuto::Percent(p),
            },
        }
    }
}

/// Order in which longhands are computed: dependencies first.
fn compute_order(id: PropertyId) -> u8 {
    match id {
        PropertyId::FontFamily => 0,
        PropertyId::FontSize => 1,
        PropertyId::FontWeight | PropertyId::FontStyle | PropertyId::LineHeight => 2,
        PropertyId::Color => 3,
        _ => 4,
    }
}

fn compute(
    winners: &HashMap<PropertyId, &DeclaredValue>,
    parent: Option<&ComputedStyle>,
    root_font_size: f32,
    env: &MediaEnvironment,
) -> ComputedStyle {
    let initial = ComputedStyle::initial();
    let parent_or_initial = parent.unwrap_or(&initial);
    let mut style = parent.map_or_else(ComputedStyle::initial, ComputedStyle::inherit);
    let ctx = Ctx { parent: parent_or_initial, root_font_size, env };

    let mut ordered: Vec<(PropertyId, &DeclaredValue)> = winners.iter().map(|(k, v)| (*k, *v)).collect();
    ordered.sort_by_key(|(id, _)| compute_order(*id));

    let mut font_size_set = false;
    let mut border_color_set = [false; 4];
    for (id, value) in ordered {
        if id == PropertyId::FontSize {
            font_size_set = true;
        }
        if let PropertyId::BorderColor(side) = id {
            border_color_set[side as usize] = true;
        }
        match value {
            DeclaredValue::Value(v) => apply(&mut style, id, v, &ctx),
            DeclaredValue::Inherit => copy_property(&mut style, id, parent_or_initial),
            DeclaredValue::Initial => copy_property(&mut style, id, &initial),
            DeclaredValue::Unset => {
                let from = if id.is_inherited() { parent_or_initial } else { &initial };
                copy_property(&mut style, id, from);
            }
        }
        if id == PropertyId::FontFamily && !font_size_set {
            // Family changed but size is inherited: re-derive keyword sizes so
            // `font-family: monospace` alone gives 13px (Chromium quirk).
            if let Some(k) = style.font_size_keyword {
                style.font_size = keyword_font_size(k, &style);
            }
        }
    }
    // Unset border colours default to currentcolor (initial value).
    for (i, set) in border_color_set.iter().enumerate() {
        if !set {
            style.border_color[i] = style.color;
        }
    }
    // Used border widths: 0 when not drawn; otherwise Blink snaps
    // thin borders to at least 1px and floors the rest to whole pixels.
    for i in 0..4 {
        let w = style.border_width[i];
        style.border_width[i] = if !style.border_style[i].is_visible() {
            0.0
        } else if w > 0.0 && w < 1.0 {
            1.0
        } else {
            w.floor()
        };
    }
    // CSS 2.1 §9.7: absolute positioning wins over float, and floated or
    // absolutely positioned boxes are blockified.
    if style.is_absolutely_positioned() {
        style.float = chrominos_css::properties::Float::None;
    }
    if style.is_out_of_flow() && style.display != Display::Contents {
        style.display = blockify(style.display);
    }
    // CSS Overflow 3 §3.1: if one axis is scrollable, `visible` on the other
    // computes to `auto` and `clip` to `hidden`.
    if style.overflow_x.is_scrollable() || style.overflow_y.is_scrollable() {
        let fix = |o: Overflow| match o {
            Overflow::Visible => Overflow::Auto,
            Overflow::Clip => Overflow::Hidden,
            other => other,
        };
        style.overflow_x = fix(style.overflow_x);
        style.overflow_y = fix(style.overflow_y);
    }
    // Flex items are blockified and do not float (CSS Flexbox §4).
    if parent.is_some_and(ComputedStyle::is_flex_container) && style.display != Display::Contents {
        style.float = chrominos_css::properties::Float::None;
        style.display = blockify(style.display);
    }
    // Text decorations propagate to descendants.
    if style.text_decoration_line.any() {
        let own = style.text_decoration_line;
        let inherited = style.applied_text_decorations;
        style.applied_text_decorations = chrominos_css::properties::TextDecorationLine {
            underline: own.underline || inherited.underline,
            overline: own.overline || inherited.overline,
            line_through: own.line_through || inherited.line_through,
        };
        style.text_decoration_color = style.color;
    }
    style
}

/// Declarations implied by presentational attributes.
fn presentational_hints(el: &chrominos_dom::ElementData) -> Vec<Declaration> {
    let mut css = String::new();
    if matches!(el.local_name.as_str(), "img" | "canvas" | "video" | "iframe" | "embed" | "object") {
        for prop in ["width", "height"] {
            if let Some(v) = el.attr(prop).and_then(parse_dimension_value) {
                css.push_str(&format!("{prop}:{v};"));
            }
        }
    }
    if css.is_empty() { Vec::new() } else { chrominos_css::parse_declaration_list(&css) }
}

/// HTML's "rules for parsing dimension values": leading digits (with an
/// optional fraction), then `%` for percentages; anything after is ignored.
/// Returns a CSS value (`"120px"`, `"50%"`).
fn parse_dimension_value(v: &str) -> Option<String> {
    let v = v.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let end = v.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(v.len());
    let n: f32 = v[..end].trim_end_matches('.').parse().ok()?;
    if v[end..].starts_with('%') { Some(format!("{n}%")) } else { Some(format!("{n}px")) }
}

/// Font size for absolute-size keyword `k` (0 = xx-small … 7 = xxx-large),
/// following Blink's `FontSizeFunctions`: medium is 16px, or 13px for the
/// generic monospace family.
fn keyword_font_size(k: u8, style: &ComputedStyle) -> f32 {
    const TABLE_16: [f32; 8] = [9.0, 10.0, 13.0, 16.0, 18.0, 24.0, 32.0, 48.0];
    const SCALE: [f32; 8] = [0.6, 0.75, 0.889, 1.0, 1.2, 1.5, 2.0, 3.0];
    let medium = if style.is_generic_monospace() { DEFAULT_MONOSPACE_FONT_SIZE } else { DEFAULT_FONT_SIZE };
    let k = usize::from(k.min(7));
    #[allow(clippy::float_cmp)]
    if medium == DEFAULT_FONT_SIZE { TABLE_16[k] } else { (medium * SCALE[k]).round().max(9.0) }
}

fn resolve_color(c: Color, current: Rgba) -> Rgba {
    match c {
        Color::CurrentColor => current,
        Color::Rgba(rgba) => rgba,
    }
}

fn bolder(w: u16) -> u16 {
    match w {
        0..350 => 400,
        350..550 => 700,
        _ => 900,
    }
}

fn lighter(w: u16) -> u16 {
    match w {
        0..100 => w,
        100..550 => 100,
        550..750 => 400,
        _ => 700,
    }
}

fn apply(style: &mut ComputedStyle, id: PropertyId, v: &PropertyValue, ctx: &Ctx<'_>) {
    use PropertyId as P;
    use PropertyValue as V;
    let fs = style.font_size;
    match (id, v) {
        (P::Display, V::Display(d)) => style.display = *d,
        (P::Color, V::Color(c)) => style.color = resolve_color(*c, ctx.parent.color),
        (P::BackgroundColor, V::Color(c)) => style.background_color = resolve_color(*c, style.color),
        (P::BorderColor(s), V::Color(c)) => style.border_color[s as usize] = resolve_color(*c, style.color),
        (P::Margin(s), V::LengthPercentageAuto(l)) => style.margin[s as usize] = ctx.lpa(*l, fs),
        (P::Padding(s), V::LengthPercentage(l)) => style.padding[s as usize] = ctx.lp(*l, fs),
        (P::BorderWidth(s), V::Length(l)) => style.border_width[s as usize] = ctx.length(*l, fs),
        (P::BorderStyle(s), V::BorderStyle(b)) => style.border_style[s as usize] = *b,
        (P::Width, V::LengthPercentageAuto(l)) => style.width = ctx.lpa(*l, fs),
        (P::Height, V::LengthPercentageAuto(l)) => style.height = ctx.lpa(*l, fs),
        (P::MinWidth, V::LengthPercentageAuto(l)) => style.min_width = ctx.lpa(*l, fs),
        (P::MinHeight, V::LengthPercentageAuto(l)) => style.min_height = ctx.lpa(*l, fs),
        (P::MaxWidth, V::LengthPercentageAuto(l)) => style.max_width = ctx.lpa(*l, fs),
        (P::MaxHeight, V::LengthPercentageAuto(l)) => style.max_height = ctx.lpa(*l, fs),
        (P::BoxSizing, V::BoxSizing(b)) => style.box_sizing = *b,
        (P::FontFamily, V::FontFamily(f)) => style.font_family = Arc::from(f.clone()),
        (P::FontSize, V::FontSize(size)) => {
            let parent_size = ctx.parent.font_size;
            let (px, keyword) = match size {
                FontSize::Keyword(k) => (keyword_font_size(*k, style), Some(*k)),
                FontSize::Smaller => (parent_size / 1.2, None),
                FontSize::Larger => (parent_size * 1.2, None),
                FontSize::Length(values::LengthPercentage::Percent(p)) => (parent_size * p / 100.0, None),
                FontSize::Length(values::LengthPercentage::Length(l)) => (ctx.length(*l, parent_size), None),
            };
            style.font_size = px;
            style.font_size_keyword = keyword;
        }
        (P::FontWeight, V::FontWeight(w)) => {
            style.font_weight = match w {
                FontWeight::Absolute(a) => *a,
                FontWeight::Bolder => bolder(ctx.parent.font_weight),
                FontWeight::Lighter => lighter(ctx.parent.font_weight),
            };
        }
        (P::FontStyle, V::FontStyle(s)) => style.font_style = *s,
        (P::LineHeight, V::LineHeight(lh)) => {
            style.line_height = match lh {
                SpecifiedLineHeight::Normal => LineHeight::Normal,
                SpecifiedLineHeight::Number(n) => LineHeight::Number(*n),
                SpecifiedLineHeight::Length(lp) => LineHeight::Px(ctx.lp(*lp, fs).resolve(fs)),
            };
        }
        (P::TextAlign, V::TextAlign(t)) => style.text_align = *t,
        (P::TextDecorationLine, V::TextDecorationLine(t)) => style.text_decoration_line = *t,
        (P::TextTransform, V::TextTransform(t)) => style.text_transform = *t,
        (P::WhiteSpace, V::WhiteSpace(w)) => style.white_space = *w,
        (P::ListStyleType, V::ListStyleType(l)) => style.list_style_type = *l,
        (P::Visibility, V::Visibility(vis)) => style.visibility = *vis,
        (P::Float, V::Float(f)) => style.float = *f,
        (P::Clear, V::Clear(c)) => style.clear = *c,
        (P::VerticalAlign, V::VerticalAlign(v)) => {
            use chrominos_css::properties::VerticalAlign as S;
            style.vertical_align = match *v {
                S::Baseline => VerticalAlign::Baseline,
                S::Sub => VerticalAlign::Sub,
                S::Super => VerticalAlign::Super,
                S::TextTop => VerticalAlign::TextTop,
                S::TextBottom => VerticalAlign::TextBottom,
                S::Middle => VerticalAlign::Middle,
                S::Top => VerticalAlign::Top,
                S::Bottom => VerticalAlign::Bottom,
                S::Shift(lp) => VerticalAlign::Shift(ctx.lp(lp, fs)),
            };
        }
        (P::Position, V::Position(pos)) => style.position = *pos,
        (P::Inset(s), V::LengthPercentageAuto(l)) => style.inset[s as usize] = ctx.lpa(*l, fs),
        (P::ZIndex, V::ZIndex(z)) => style.z_index = *z,
        (P::FlexDirection, V::FlexDirection(d)) => style.flex_direction = *d,
        (P::FlexWrap, V::FlexWrap(w)) => style.flex_wrap = *w,
        (P::FlexGrow, V::Number(n)) => style.flex_grow = *n,
        (P::FlexShrink, V::Number(n)) => style.flex_shrink = *n,
        (P::FlexBasis, V::LengthPercentageAuto(l)) => style.flex_basis = ctx.lpa(*l, fs),
        (P::Order, V::Integer(o)) => style.order = *o,
        (P::JustifyContent, V::ContentAlignment(a)) => style.justify_content = *a,
        (P::AlignContent, V::ContentAlignment(a)) => style.align_content = *a,
        (P::AlignItems, V::ItemAlignment(a)) => style.align_items = *a,
        (P::AlignSelf, V::ItemAlignment(a)) => style.align_self = *a,
        (P::RowGap, V::LengthPercentage(l)) => style.row_gap = ctx.lp(*l, fs),
        (P::ColumnGap, V::LengthPercentage(l)) => style.column_gap = ctx.lp(*l, fs),
        (P::OverflowX, V::Overflow(o)) => style.overflow_x = *o,
        (P::OverflowY, V::Overflow(o)) => style.overflow_y = *o,
        (P::Opacity, V::Number(n)) => style.opacity = *n,
        (P::Transform, V::Transform(list)) => {
            use chrominos_css::properties::TransformFunction as F;
            style.transform = list
                .iter()
                .map(|f| match *f {
                    F::Matrix(m) => TransformOp::Matrix(m),
                    F::Translate(x, y) => TransformOp::Translate(ctx.lp(x, fs), ctx.lp(y, fs)),
                    F::Scale(x, y) => TransformOp::Scale(x, y),
                    F::Rotate(a) => TransformOp::Rotate(a),
                    F::Skew(x, y) => TransformOp::Skew(x, y),
                })
                .collect();
        }
        (P::TransformOrigin, V::Pair(x, y)) => style.transform_origin = (ctx.lp(*x, fs), ctx.lp(*y, fs)),
        (P::BorderRadius(c), V::Pair(h, v)) => style.border_radius[usize::from(c)] = (ctx.lp(*h, fs), ctx.lp(*v, fs)),
        (id, v) => debug_assert!(false, "type mismatch: {id:?} = {v:?}"),
    }
}

/// Copies one longhand's computed value (for `inherit` / `initial` / `unset`).
fn copy_property(style: &mut ComputedStyle, id: PropertyId, from: &ComputedStyle) {
    use PropertyId as P;
    match id {
        P::Display => style.display = from.display,
        P::Color => style.color = from.color,
        P::BackgroundColor => style.background_color = from.background_color,
        P::Margin(s) => style.margin[s as usize] = from.margin[s as usize],
        P::Padding(s) => style.padding[s as usize] = from.padding[s as usize],
        P::BorderWidth(s) => style.border_width[s as usize] = from.border_width[s as usize],
        P::BorderStyle(s) => style.border_style[s as usize] = from.border_style[s as usize],
        P::BorderColor(s) => style.border_color[s as usize] = from.border_color[s as usize],
        P::Width => style.width = from.width,
        P::Height => style.height = from.height,
        P::MinWidth => style.min_width = from.min_width,
        P::MinHeight => style.min_height = from.min_height,
        P::MaxWidth => style.max_width = from.max_width,
        P::MaxHeight => style.max_height = from.max_height,
        P::BoxSizing => style.box_sizing = from.box_sizing,
        P::FontFamily => style.font_family = Arc::clone(&from.font_family),
        P::FontSize => {
            style.font_size = from.font_size;
            style.font_size_keyword = from.font_size_keyword;
        }
        P::FontWeight => style.font_weight = from.font_weight,
        P::FontStyle => style.font_style = from.font_style,
        P::LineHeight => style.line_height = from.line_height,
        P::TextAlign => style.text_align = from.text_align,
        P::TextDecorationLine => style.text_decoration_line = from.text_decoration_line,
        P::TextTransform => style.text_transform = from.text_transform,
        P::WhiteSpace => style.white_space = from.white_space,
        P::ListStyleType => style.list_style_type = from.list_style_type,
        P::Visibility => style.visibility = from.visibility,
        P::Float => style.float = from.float,
        P::Clear => style.clear = from.clear,
        P::VerticalAlign => style.vertical_align = from.vertical_align,
        P::Position => style.position = from.position,
        P::Inset(s) => style.inset[s as usize] = from.inset[s as usize],
        P::ZIndex => style.z_index = from.z_index,
        P::FlexDirection => style.flex_direction = from.flex_direction,
        P::FlexWrap => style.flex_wrap = from.flex_wrap,
        P::FlexGrow => style.flex_grow = from.flex_grow,
        P::FlexShrink => style.flex_shrink = from.flex_shrink,
        P::FlexBasis => style.flex_basis = from.flex_basis,
        P::Order => style.order = from.order,
        P::JustifyContent => style.justify_content = from.justify_content,
        P::AlignContent => style.align_content = from.align_content,
        P::AlignItems => style.align_items = from.align_items,
        P::AlignSelf => style.align_self = from.align_self,
        P::RowGap => style.row_gap = from.row_gap,
        P::ColumnGap => style.column_gap = from.column_gap,
        P::OverflowX => style.overflow_x = from.overflow_x,
        P::OverflowY => style.overflow_y = from.overflow_y,
        P::Opacity => style.opacity = from.opacity,
        P::Transform => style.transform = Arc::clone(&from.transform),
        P::TransformOrigin => style.transform_origin = from.transform_origin,
        P::BorderRadius(c) => style.border_radius[usize::from(c)] = from.border_radius[usize::from(c)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrominos_css::properties::{FontFamily, TextAlign};

    fn styles(html: &str, css: &str) -> (Document, StyleMap) {
        let doc = chrominos_html_for_tests::parse(html);
        let sheets = [Stylesheet::parse(css)];
        let ctx = StyleContext { author_sheets: &sheets, viewport: MediaEnvironment { width: 800.0, height: 600.0 } };
        let map = compute_styles(&doc, &ctx);
        (doc, map)
    }

    fn by_id<'a>(doc: &Document, map: &'a StyleMap, id: &str) -> &'a ComputedStyle {
        let n = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().and_then(|e| e.id()) == Some(id)).unwrap();
        map.get(n).unwrap()
    }

    /// Minimal stand-in for the HTML parser so this crate's tests don't
    /// depend on `chrominos-html` (which sits in a parallel layer).
    mod chrominos_html_for_tests {
        use chrominos_dom::{Attribute, Document};

        /// Parses a tiny subset: `<tag attr="v">…</tag>` nesting, no text.
        pub fn parse(src: &str) -> Document {
            let mut doc = Document::new();
            let mut stack = vec![doc.root()];
            let mut rest = src;
            while let Some(lt) = rest.find('<') {
                rest = &rest[lt + 1..];
                let gt = rest.find('>').unwrap();
                let tag = &rest[..gt];
                rest = &rest[gt + 1..];
                if let Some(_end) = tag.strip_prefix('/') {
                    stack.pop();
                    continue;
                }
                let mut parts = tag.splitn(2, ' ');
                let name = parts.next().unwrap();
                let mut attrs = Vec::new();
                if let Some(a) = parts.next() {
                    for kv in a.split("\" ") {
                        let (k, v) = kv.split_once('=').unwrap();
                        attrs.push(Attribute::new(k.trim(), v.trim_matches('"')));
                    }
                }
                let el = doc.create_element(name, attrs);
                doc.append_child(*stack.last().unwrap(), el);
                stack.push(el);
            }
            doc
        }
    }

    #[test]
    fn ua_defaults() {
        let (doc, map) = styles("<html><body id=\"b\"><h1 id=\"h\"></h1><p id=\"p\"></p></body></html>", "");
        let body = by_id(&doc, &map, "b");
        assert_eq!(body.display, Display::Block);
        assert_eq!(body.margin[0], LengthPercentageAuto::Px(8.0));
        let h1 = by_id(&doc, &map, "h");
        assert_eq!(h1.font_size, 32.0);
        assert_eq!(h1.font_weight, 700);
        assert!(matches!(h1.margin[0], LengthPercentageAuto::Px(v) if (v - 21.44).abs() < 0.01));
        let p = by_id(&doc, &map, "p");
        assert_eq!(p.margin[2], LengthPercentageAuto::Px(16.0));
    }

    #[test]
    fn specificity_order_and_important() {
        let (doc, map) = styles(
            "<html><body><div id=\"d\" class=\"c\"></div></body></html>",
            "#d { color: red } .c { color: blue } div { color: green !important }",
        );
        assert_eq!(by_id(&doc, &map, "d").color, Rgba::rgb(0, 128, 0));
    }

    #[test]
    fn inline_style_wins_and_inherits() {
        let (doc, map) = styles(
            "<html><body id=\"b\" style=\"color: red; text-align: center\"><div id=\"d\"></div></body></html>",
            "#b { color: blue }",
        );
        let d = by_id(&doc, &map, "d");
        assert_eq!(d.color, Rgba::rgb(255, 0, 0));
        assert_eq!(d.text_align, TextAlign::Center);
    }

    #[test]
    fn em_units_and_currentcolor() {
        let (doc, map) = styles(
            "<html><body><div id=\"d\"></div></body></html>",
            "div { font-size: 20px; padding: 1em; color: lime; border: 2.5px solid }",
        );
        let d = by_id(&doc, &map, "d");
        assert_eq!(d.padding[0], LengthPercentage::Px(20.0));
        assert_eq!(d.border_color[3], Rgba::rgb(0, 255, 0));
        assert_eq!(d.border_width[1], 2.0, "border widths floor to whole px");
    }

    #[test]
    fn flex_items_are_blockified_and_do_not_float() {
        let (doc, map) = styles(
            r#"<html><body><div id="f"><span id="s"></span><span id="fl"></span></div></body></html>"#,
            "#f{display:inline-flex;flex-flow:column wrap} #fl{float:left;display:inline-block} #s{flex:2}",
        );
        assert_eq!(by_id(&doc, &map, "f").display, Display::InlineFlex);
        assert_eq!(by_id(&doc, &map, "f").flex_direction, chrominos_css::properties::FlexDirection::Column);
        assert_eq!(by_id(&doc, &map, "s").display, Display::Block);
        assert_eq!(by_id(&doc, &map, "s").flex_grow, 2.0);
        assert_eq!(by_id(&doc, &map, "fl").display, Display::Block);
        assert!(!by_id(&doc, &map, "fl").is_floating());
    }

    #[test]
    fn image_dimension_attributes_are_hints() {
        assert_eq!(parse_dimension_value("120"), Some("120px".into()));
        assert_eq!(parse_dimension_value(" 50%"), Some("50%".into()));
        assert_eq!(parse_dimension_value("80px"), Some("80px".into()));
        assert_eq!(parse_dimension_value("abc"), None);
        let (doc, map) = styles(
            r#"<html><body><img id="a" width="120" height="40"></img><img id="b" width="120"></img></body></html>"#,
            "#b{width:10px}",
        );
        assert_eq!(by_id(&doc, &map, "a").width, LengthPercentageAuto::Px(120.0));
        assert_eq!(by_id(&doc, &map, "a").height, LengthPercentageAuto::Px(40.0));
        assert_eq!(by_id(&doc, &map, "b").width, LengthPercentageAuto::Px(10.0), "author CSS beats the hint");
    }

    #[test]
    fn floats_and_absolute_positioning_blockify() {
        let (doc, map) = styles(
            r#"<html><body><span id="f"></span><span id="a"></span></body></html>"#,
            "#f{float:left} #a{position:absolute; float:right; top:10%; z-index:2}",
        );
        let f = by_id(&doc, &map, "f");
        assert_eq!(f.display, Display::Block);
        assert!(f.is_floating());
        let a = by_id(&doc, &map, "a");
        assert_eq!(a.display, Display::Block);
        assert!(!a.is_floating(), "absolute positioning forces float: none");
        assert_eq!(a.inset[0], LengthPercentageAuto::Percent(10.0));
        assert_eq!(a.z_index, Some(2));
    }

    #[test]
    fn monospace_quirk() {
        let (doc, map) =
            styles("<html><body><pre id=\"p\"></pre><div id=\"d\" style=\"font-family: monospace, serif\"></div></body></html>", "");
        assert_eq!(by_id(&doc, &map, "p").font_size, 13.0);
        assert_eq!(&*by_id(&doc, &map, "p").font_family, &[FontFamily::Monospace]);
        assert_eq!(by_id(&doc, &map, "d").font_size, 16.0);
    }

    #[test]
    fn display_none_subtree_has_no_styles() {
        let (doc, map) = styles("<html><body><div id=\"d\" style=\"display:none\"><p id=\"p\"></p></div></body></html>", "");
        let p = doc.descendants(doc.root()).find(|&n| doc.node(n).as_element().is_some_and(|e| e.local_name == "p")).unwrap();
        assert!(map.get(p).is_none());
    }

    #[test]
    fn border_style_none_zeroes_width() {
        let (doc, map) = styles("<html><body><div id=\"d\"></div></body></html>", "div { border-width: 5px }");
        assert_eq!(by_id(&doc, &map, "d").border_width, [0.0; 4]);
    }

    #[test]
    fn inherit_keyword_and_decorations() {
        let (doc, map) = styles(
            "<html><body><div id=\"a\" style=\"text-decoration: underline; color: red\"><span id=\"s\" style=\"color: blue; margin-left: inherit\"></span></div></body></html>",
            "",
        );
        let s = by_id(&doc, &map, "s");
        assert!(s.applied_text_decorations.underline);
        assert_eq!(s.text_decoration_color, Rgba::rgb(255, 0, 0));
        assert_eq!(s.color, Rgba::rgb(0, 0, 255));
    }
}
