//! Supported CSS properties: identifiers, typed specified values, and the
//! declaration parser (including shorthand expansion).
//!
//! Parsing happens once, when the stylesheet is parsed — the cascade then
//! works on strongly typed [`Declaration`]s and never re-reads tokens. Adding a
//! property means: a [`PropertyId`] variant, a value type if needed, a branch
//! in [`parse_declaration`], and handling in `chrominos-style`'s `apply`.

use crate::tokenizer::Token;
use crate::values::{
    Color, Length, LengthPercentage, LengthPercentageAuto, Parser, parse_color, parse_length, parse_length_percentage,
    parse_length_percentage_auto,
};

/// A box side, in CSS shorthand order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    /// Top
    Top = 0,
    /// Right
    Right = 1,
    /// Bottom
    Bottom = 2,
    /// Left
    Left = 3,
}

impl Side {
    /// All sides in `top right bottom left` order.
    pub const ALL: [Side; 4] = [Side::Top, Side::Right, Side::Bottom, Side::Left];
}

/// An intrinsic sizing keyword of `width`, `height` and their `min-` and
/// `max-` limits (CSS Sizing 3 §3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SizeKeyword {
    /// The narrowest the content can be without overflowing.
    MinContent,
    /// The content's width without wrapping.
    MaxContent,
    /// Shrink-to-fit: `max-content`, but no wider than the space there
    /// is and no narrower than `min-content`.
    FitContent,
    /// `stretch` (`-webkit-fill-available`; CSS Sizing 4 §6.1): the
    /// containing block's size less the box's margins, border and
    /// padding; in the block axis only when that size is definite.
    Stretch,
}

/// A longhand property.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum PropertyId {
    Display,
    Color,
    BackgroundColor,
    /// `background-image` (CSS Backgrounds 3 §3.3).
    BackgroundImage,
    /// `background-clip` (§3.7).
    BackgroundClip,
    /// `background-origin` (§3.10).
    BackgroundOrigin,
    /// `background-size` (§3.9).
    BackgroundSize,
    /// `background-position` (§3.6).
    BackgroundPosition,
    /// `background-repeat` (§3.4).
    BackgroundRepeat,
    /// `mask-image` (CSS Masking 1 §7.1).
    MaskImage,
    /// `mask-size` (§7.6).
    MaskSize,
    /// `mask-position` (§7.5).
    MaskPosition,
    /// `mask-repeat` (§7.4).
    MaskRepeat,
    Margin(Side),
    Padding(Side),
    BorderWidth(Side),
    BorderStyle(Side),
    BorderColor(Side),
    Width,
    Height,
    MinWidth,
    MinHeight,
    MaxWidth,
    MaxHeight,
    BoxSizing,
    /// `overflow-anchor` (CSS Scroll Anchoring 1 §3).
    OverflowAnchor,
    /// `object-fit` (CSS Images 3 §5.5).
    ObjectFit,
    ObjectPosition,
    /// `box-shadow` (CSS Backgrounds 3 §6.1).
    BoxShadow,
    FontFamily,
    FontSize,
    FontWeight,
    FontStyle,
    LineHeight,
    TextAlign,
    TextDecorationLine,
    TextTransform,
    /// `content` (CSS Generated Content 3 §1; on `::before`/`::after`).
    Content,
    WhiteSpace,
    /// `overflow-wrap` (and its legacy alias `word-wrap`).
    OverflowWrap,
    ListStyleType,
    Visibility,
    /// `pointer-events` (CSS UI 4 §6.2; SVG values behave as `auto`).
    PointerEvents,
    /// `transition-property` (CSS Transitions 1 §2.1).
    TransitionProperty,
    /// `transition-duration` (§2.2).
    TransitionDuration,
    /// `transition-delay` (§2.4).
    TransitionDelay,
    /// `transition-timing-function` (§2.3).
    TransitionTimingFunction,
    /// `animation-name` (CSS Animations 1 §3.1).
    AnimationName,
    /// `animation-duration` (§3.2).
    AnimationDuration,
    /// `animation-timing-function` (§3.3).
    AnimationTimingFunction,
    /// `animation-iteration-count` (§3.4).
    AnimationIterationCount,
    /// `animation-direction` (§3.5).
    AnimationDirection,
    /// `animation-play-state` (§3.6).
    AnimationPlayState,
    /// `animation-delay` (§3.7).
    AnimationDelay,
    /// `animation-fill-mode` (§3.8).
    AnimationFillMode,
    Float,
    Clear,
    VerticalAlign,
    Position,
    /// `top` / `right` / `bottom` / `left`.
    Inset(Side),
    ZIndex,
    FlexDirection,
    FlexWrap,
    FlexGrow,
    FlexShrink,
    FlexBasis,
    Order,
    JustifyContent,
    AlignContent,
    AlignItems,
    AlignSelf,
    RowGap,
    ColumnGap,
    /// `border-spacing`, horizontal component.
    BorderSpacingX,
    /// `border-spacing`, vertical component.
    BorderSpacingY,
    BorderCollapse,
    OverflowX,
    OverflowY,
    Opacity,
    /// `grid-template-columns` (CSS Grid 1 §7.2).
    GridTemplateColumns,
    /// `grid-template-rows`.
    GridTemplateRows,
    /// `grid-template-areas` (§7.3).
    GridTemplateAreas,
    /// `grid-auto-columns` (§7.6).
    GridAutoColumns,
    /// `grid-auto-rows`.
    GridAutoRows,
    /// `grid-auto-flow` (§7.7).
    GridAutoFlow,
    /// `grid-row-start` (§8.3).
    GridRowStart,
    /// `grid-row-end`.
    GridRowEnd,
    /// `grid-column-start`.
    GridColumnStart,
    /// `grid-column-end`.
    GridColumnEnd,
    /// `justify-items` (CSS Box Alignment 3 §6.1).
    JustifyItems,
    /// `justify-self`.
    JustifySelf,
    /// `fill` (SVG 2 §13.2).
    Fill,
    /// `stroke`.
    Stroke,
    /// `stroke-width`.
    StrokeWidth,
    /// `container-type` (CSS Conditional 5 §6.1).
    ContainerType,
    /// `container-name`.
    ContainerName,
    /// `clip` (CSS 2 §11.1.2, deprecated but used to hide content
    /// visually: `rect(1px, 1px, 1px, 1px)`).
    Clip,
    /// `clip-path` (CSS Masking 1 §5.1): `inset()` only.
    ClipPath,
    /// `caption-side` (CSS 2 §17.4.1).
    CaptionSide,
    /// `aspect-ratio` (CSS Sizing 4 §5.1).
    AspectRatio,
    /// `column-width` (CSS Multi-column 1 §3.1).
    ColumnWidth,
    /// `column-count` (CSS Multi-column 1 §3.2).
    ColumnCount,
    /// `column-rule` (§4.5), kept as one property: width, style, colour.
    ColumnRule,
    /// `column-fill` (§7.1).
    ColumnFill,
    /// `break-inside` (CSS Fragmentation 3 §3.2), and its older names.
    BreakInside,
    /// `column-rule-width`, `-style`, `-color` (CSS Multi-column 1 §4).
    ColumnRuleWidth,
    ColumnRuleStyle,
    ColumnRuleColor,
    /// `orphans` and `widows` (CSS Fragmentation 3 §4.3).
    Orphans,
    Widows,
    /// `column-span` (CSS Multi-column 1 §6.1): whether it is `all`.
    ColumnSpan,
    /// `break-before` (CSS Fragmentation 3 §3.1) and its older names:
    /// whether it forces a column break.
    BreakBefore,
    /// `break-after`, likewise.
    BreakAfter,
    /// `word-spacing` (CSS Text 3 §8.1).
    WordSpacing,
    /// `-webkit-line-clamp` (CSS Overflow 4 §5.2, the legacy form):
    /// `none` or a positive integer.
    WebkitLineClamp,
    /// `-webkit-box-orient`: `horizontal` or `vertical` (`inline-axis` and
    /// `block-axis` are their aliases).
    WebkitBoxOrient,
    /// `-webkit-box-direction`: `normal` or `reverse`.
    WebkitBoxDirection,
    /// `-webkit-box-pack`: `start`, `end`, `center` or `justify`.
    WebkitBoxPack,
    /// `-webkit-box-align`: `stretch`, `start`, `end`, `center` or
    /// `baseline`.
    WebkitBoxAlign,
    /// `-webkit-box-flex`: a non-negative number.
    WebkitBoxFlex,
    /// `-webkit-box-ordinal-group`: a positive integer.
    WebkitBoxOrdinalGroup,
    /// `letter-spacing` (CSS Text 3 §8.2).
    LetterSpacing,
    /// `content-visibility` (CSS Containment 2 §4): only whether it is
    /// `hidden`.
    ContentVisibility,
    /// `font-variant-caps` (CSS Fonts 4 §6.7), also set by `font-variant`:
    /// only whether it asks for small capitals.
    FontVariantCaps,
    /// `counter-reset` (CSS Lists 3 §4.1).
    CounterReset,
    /// `counter-increment` (CSS Lists 3 §4.2).
    CounterIncrement,
    /// `counter-set` (CSS Lists 3 §4.3).
    CounterSet,
    Transform,
    TransformOrigin,
    Appearance,
    /// `resize`: only whether it is `none` matters (the grip is painted).
    Resize,
    /// `border-*-radius`, corners in the order top-left, top-right,
    /// bottom-right, bottom-left (0–3).
    BorderRadius(u8),
    /// A custom property `--name`, by interned id (see
    /// [`custom_property_id`](crate::custom::custom_property_id)).
    Custom(u32),
}

impl PropertyId {
    /// Whether the property is inherited by default.
    #[must_use]
    pub fn is_inherited(self) -> bool {
        matches!(
            self,
            PropertyId::Color
                | PropertyId::FontFamily
                | PropertyId::FontSize
                | PropertyId::FontWeight
                | PropertyId::FontStyle
                | PropertyId::LineHeight
                | PropertyId::TextAlign
                | PropertyId::TextTransform
                | PropertyId::FontVariantCaps
                | PropertyId::WordSpacing
                | PropertyId::Orphans
                | PropertyId::Widows
                | PropertyId::LetterSpacing
                | PropertyId::WhiteSpace
                | PropertyId::OverflowWrap
                | PropertyId::ListStyleType
                | PropertyId::Visibility
                | PropertyId::PointerEvents
                | PropertyId::BorderSpacingX
                | PropertyId::BorderSpacingY
                | PropertyId::BorderCollapse
                | PropertyId::CaptionSide
                | PropertyId::Fill
                | PropertyId::Stroke
                | PropertyId::StrokeWidth
                | PropertyId::Custom(_)
        )
    }
}

/// An SVG `<paint>` (SVG 2 §13.2): `fill` and `stroke`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SvgPaint {
    /// `none`.
    None,
    /// A colour (`currentcolor` resolves against the element's `color`).
    Color(Color),
    /// `url(#id)`: a gradient or pattern, with the fallback colour.
    Url(String, Option<Color>),
}

/// `content`.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Content {
    /// `normal` (the initial value: `none` on `::before`/`::after`).
    #[default]
    Normal,
    /// `none`: no box.
    None,
    /// Generated content, in order.
    Items(Vec<ContentItem>),
}

/// One component of a `content` list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContentItem {
    /// A string.
    String(String),
    /// `attr(name)`: the element's attribute value (or empty).
    Attr(String),
    /// `open-quote`.
    OpenQuote,
    /// `close-quote`.
    CloseQuote,
    /// `no-open-quote`.
    NoOpenQuote,
    /// `no-close-quote`.
    NoCloseQuote,
    /// `counter(name, style)` or, with a separator, `counters(name,
    /// separator, style)` (CSS Lists 3 §4.6); `style` is a counter style
    /// name, `decimal` by default.
    Counter {
        /// The counter's name.
        name: String,
        /// `counters()`: what joins the values of the nested counters.
        separator: Option<String>,
        /// The counter style's name, lower-case.
        style: String,
    },
    /// An image (`url()`, gradients): not rendered yet.
    Image,
}

/// `display`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum Display {
    None,
    Block,
    Inline,
    InlineBlock,
    ListItem,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    FlowRoot,
    Table,
    InlineTable,
    TableRowGroup,
    TableHeaderGroup,
    TableFooterGroup,
    TableRow,
    TableCell,
    TableColumnGroup,
    TableColumn,
    TableCaption,
    Contents,
    /// `-webkit-box` (the 2009 flexbox draft, which Chrome lays out with
    /// its flexbox code from the `-webkit-box-*` properties).
    WebkitBox,
    /// `-webkit-inline-box`.
    WebkitInlineBox,
}

/// `border-*-style`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum BorderStyle {
    None,
    Hidden,
    Solid,
    Dashed,
    Dotted,
    Double,
    Groove,
    Ridge,
    Inset,
    Outset,
}

impl BorderStyle {
    /// Whether the border is drawn (and therefore has a non-zero used width).
    #[must_use]
    pub fn is_visible(self) -> bool {
        !matches!(self, BorderStyle::None | BorderStyle::Hidden)
    }
}

/// One entry of `font-family`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum FontFamily {
    Named(String),
    Serif,
    SansSerif,
    Monospace,
    Cursive,
    Fantasy,
    SystemUi,
}

/// `font-size` specified value.
#[derive(Clone, Debug, PartialEq)]
pub enum FontSize {
    /// `<length-percentage>`; `em`/`%` are relative to the parent font size.
    Length(LengthPercentage),
    /// Absolute keyword: index into `xx-small … xxx-large` (0..=7).
    Keyword(u8),
    /// `smaller`
    Smaller,
    /// `larger`
    Larger,
}

/// `font-weight` specified value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontWeight {
    /// 1–1000 (`normal` = 400, `bold` = 700).
    Absolute(u16),
    /// `bolder`
    Bolder,
    /// `lighter`
    Lighter,
}

/// `font-style`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum FontStyle {
    Normal,
    Italic,
    Oblique,
}

/// `line-height` specified value.
#[derive(Clone, Debug, PartialEq)]
pub enum LineHeight {
    /// `normal`: derived from font metrics.
    Normal,
    /// Unitless multiplier (inherited as the number).
    Number(f32),
    /// A length or percentage (inherited as the computed length).
    Length(LengthPercentage),
}

/// `text-align`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum TextAlign {
    Start,
    End,
    Left,
    Right,
    Center,
    Justify,
    /// `-webkit-left`, `-webkit-right`, `-webkit-center` (Chrome and
    /// Safari; `<center>` and `align` use them): align lines as `left`,
    /// `right` and `center` do, and block-level children as well.
    WebkitLeft,
    WebkitRight,
    WebkitCenter,
}

/// `text-decoration-line` as a set of flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[allow(missing_docs)]
pub struct TextDecorationLine {
    pub underline: bool,
    pub overline: bool,
    pub line_through: bool,
}

impl TextDecorationLine {
    /// No decoration.
    pub const NONE: Self = Self { underline: false, overline: false, line_through: false };

    /// Whether any line is set.
    #[must_use]
    pub fn any(self) -> bool {
        self.underline || self.overline || self.line_through
    }
}

/// `text-transform`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum TextTransform {
    None,
    Uppercase,
    Lowercase,
    Capitalize,
}

/// `white-space`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum WhiteSpace {
    Normal,
    Pre,
    Nowrap,
    PreWrap,
    PreLine,
    BreakSpaces,
}

impl WhiteSpace {
    /// Whether runs of spaces/tabs are preserved.
    #[must_use]
    pub fn preserves_spaces(self) -> bool {
        matches!(self, WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces)
    }
    /// Whether newlines are preserved as forced breaks.
    #[must_use]
    pub fn preserves_newlines(self) -> bool {
        !matches!(self, WhiteSpace::Normal | WhiteSpace::Nowrap)
    }
    /// Whether lines may wrap at soft-wrap opportunities.
    #[must_use]
    pub fn wraps(self) -> bool {
        !matches!(self, WhiteSpace::Pre | WhiteSpace::Nowrap)
    }
}

/// `overflow-wrap` (CSS Text 3 §5.5): whether an unbreakable word may be
/// broken at an arbitrary point when it would overflow its line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OverflowWrap {
    /// Words break only at soft wrap opportunities.
    #[default]
    Normal,
    /// Overflowing words break anywhere; min-content sizes are unaffected.
    BreakWord,
    /// As `BreakWord`, and the breaks count towards min-content sizes.
    Anywhere,
}

/// `list-style-type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum ListStyleType {
    None,
    Disc,
    Circle,
    Square,
    Decimal,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
}

/// `border-collapse` (CSS 2 §17.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[allow(missing_docs)]
pub enum BorderCollapse {
    #[default]
    Separate,
    Collapse,
}

/// `visibility`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum Visibility {
    Visible,
    Hidden,
    Collapse,
}

/// `pointer-events`: whether an element can be the target of a pointer
/// event. SVG's values (`visiblePainted`, `fill`, …) act as `auto` on HTML.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum PointerEvents {
    Auto,
    None,
}

/// `box-sizing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum BoxSizing {
    ContentBox,
    BorderBox,
}

/// `float`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum Float {
    None,
    Left,
    Right,
}

/// `vertical-align` (CSS 2 §10.8.1).
#[derive(Clone, Debug, PartialEq)]
pub enum VerticalAlign {
    /// Baseline to the parent's baseline.
    Baseline,
    /// Lowered to the parent's subscript position.
    Sub,
    /// Raised to the parent's superscript position.
    Super,
    /// Top aligned with the parent's content-area top.
    TextTop,
    /// Bottom aligned with the parent's content-area bottom.
    TextBottom,
    /// Midpoint at the parent's baseline + half its x-height.
    Middle,
    /// Top aligned with the line box top.
    Top,
    /// Bottom aligned with the line box bottom.
    Bottom,
    /// Raised by a length, or a percentage of the box's `line-height`.
    Shift(LengthPercentage),
}

/// `overflow-x` / `overflow-y` (CSS Overflow 3 §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum Overflow {
    Visible,
    Hidden,
    Clip,
    Scroll,
    Auto,
}

impl Overflow {
    /// Whether content is clipped to the padding box on this axis.
    #[must_use]
    pub fn clips(self) -> bool {
        self != Self::Visible
    }

    /// Whether the box is a scroll container on this axis (`clip` is not).
    #[must_use]
    pub fn is_scrollable(self) -> bool {
        matches!(self, Self::Hidden | Self::Scroll | Self::Auto)
    }
}

/// `appearance` (CSS UI 4 §7.2): whether a form control keeps its native
/// look. Every keyword but `none` behaves like `auto` for the control it
/// is used on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum Appearance {
    Auto,
    None,
}

/// `container-type` (CSS Conditional 5 §6.1): which of its content-box
/// dimensions a query container offers to `@container` queries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ContainerType {
    /// Not a size query container.
    #[default]
    Normal,
    /// Its width (inline size) can be queried.
    InlineSize,
    /// Its width and height can be queried.
    Size,
}

/// `justify-items`/`justify-self`: the item alignments plus `left`,
/// `right` and `legacy` (as `normal`).
fn justify_alignment(p: &mut Parser<'_>) -> Option<ItemAlignment> {
    if let Some(a) = p.try_parse(|p| {
        let mut kw = p.ident()?;
        if kw == "legacy" {
            p.try_parse(|p| p.ident().filter(|k| matches!(k.as_str(), "left" | "right" | "center")));
            return Some(ItemAlignment::Normal);
        }
        if kw == "safe" || kw == "unsafe" {
            kw = p.ident()?;
        }
        match kw.as_str() {
            "left" => Some(ItemAlignment::FlexStart),
            "right" => Some(ItemAlignment::FlexEnd),
            _ => None,
        }
    }) {
        return Some(a);
    }
    item_alignment(p)
}

/// Up to `max` `<grid-line>`s separated by `/`.
fn grid_lines(p: &mut Parser<'_>, max: usize) -> Option<Vec<crate::grid::GridLine>> {
    let mut v = vec![crate::grid::parse_grid_line(p)?];
    while v.len() < max && matches!(p.peek(), Some(Token::Delim('/'))) {
        p.next();
        v.push(crate::grid::parse_grid_line(p)?);
    }
    Some(v)
}

/// The omitted value of a grid placement shorthand: the given line if it
/// is a lone name, else `auto` (§8.4).
fn ident_or_auto(l: &crate::grid::GridLine) -> crate::grid::GridLine {
    match l {
        crate::grid::GridLine::Ident(_) => l.clone(),
        _ => crate::grid::GridLine::Auto,
    }
}

fn slash(p: &mut Parser<'_>) -> bool {
    p.try_parse(|p| matches!(p.next()?, Token::Delim('/')).then_some(())).is_some()
}

/// `grid-template` (CSS Grid 1 §7.4): `none`, `<rows> / <columns>`, or
/// rows of area strings with optional sizes and line names, then
/// `/ <columns>`.
fn grid_template(p: &mut Parser<'_>) -> Parsed {
    use crate::grid::{TrackList, TrackSize, parse_track_list};
    use PropertyId as P;
    use PropertyValue as V;
    let out = |rows, cols, areas| {
        Some(vec![
            (P::GridTemplateRows, V::TrackList(rows)),
            (P::GridTemplateColumns, V::TrackList(cols)),
            (P::GridTemplateAreas, V::GridAreas(areas)),
        ])
    };
    if p.keyword("none") {
        return out(TrackList::default(), TrackList::default(), None);
    }
    if let Some(r) = p.try_parse(|p| {
        let rows = parse_track_list(p)?;
        if !slash(p) {
            return None;
        }
        let cols = parse_track_list(p)?;
        Some((rows, cols))
    }) {
        return out(r.0, r.1, None);
    }
    // The areas form.
    let mut strings = Vec::new();
    let mut rows = TrackList { tracks: Vec::new(), line_names: vec![Vec::new()], auto_repeat: None };
    loop {
        let names = p.try_parse(|p| {
            if !matches!(p.peek()?, Token::LeftBracket) {
                return None;
            }
            let mut v = Vec::new();
            p.next();
            loop {
                match p.next()? {
                    Token::RightBracket => return Some(v),
                    Token::Ident(n) => v.push(n.clone()),
                    _ => return None,
                }
            }
        });
        if let Some(n) = names {
            rows.line_names.last_mut()?.extend(n);
            continue;
        }
        let Some(Token::String(s)) = p.peek() else { break };
        strings.push(s.clone());
        p.next();
        let size = p.try_parse(|p| crate::grid::parse_track_sizes(p).filter(|v| v.len() == 1)).and_then(|mut v| v.pop());
        rows.tracks.push(size.unwrap_or_else(TrackSize::auto));
        rows.line_names.push(Vec::new());
    }
    if strings.is_empty() {
        return None;
    }
    let areas = crate::grid::parse_areas(&strings)?;
    let cols = if slash(p) { parse_track_list(p).filter(|c| c.auto_repeat.is_none())? } else { TrackList::default() };
    out(rows, cols, Some(areas))
}

/// `grid` (CSS Grid 1 §7.8): a `grid-template`, or the auto-flow forms;
/// it resets the implicit grid properties.
fn grid_shorthand(p: &mut Parser<'_>) -> Parsed {
    use crate::grid::{AutoFlow, TrackList, TrackSize, parse_track_list, parse_track_sizes};
    use PropertyId as P;
    use PropertyValue as V;
    let auto_flow = |p: &mut Parser<'_>, column: bool| -> Option<AutoFlow> {
        let (mut seen, mut dense) = (false, false);
        while let Some(k) = p.try_parse(|p| p.ident().filter(|k| k == "auto-flow" || k == "dense")) {
            if k == "dense" { dense = true } else { seen = true }
        }
        seen.then_some(AutoFlow { column, dense })
    };
    let all = |rows: TrackList<LengthPercentage>, cols, areas, auto_rows, auto_cols, flow| {
        Some(vec![
            (P::GridTemplateRows, V::TrackList(rows)),
            (P::GridTemplateColumns, V::TrackList(cols)),
            (P::GridTemplateAreas, V::GridAreas(areas)),
            (P::GridAutoRows, V::TrackSizes(auto_rows)),
            (P::GridAutoColumns, V::TrackSizes(auto_cols)),
            (P::GridAutoFlow, V::AutoFlow(flow)),
        ])
    };
    // `auto-flow [dense] [<auto-rows>] / <columns>`.
    if let Some((flow, auto_rows, cols)) = p.try_parse(|p| {
        let flow = auto_flow(p, false)?;
        let auto_rows = p.try_parse(parse_track_sizes).unwrap_or_else(|| vec![TrackSize::auto()]);
        if !slash(p) {
            return None;
        }
        Some((flow, auto_rows, parse_track_list(p)?))
    }) {
        return all(TrackList::default(), cols, None, auto_rows, vec![TrackSize::auto()], flow);
    }
    // `<rows> / auto-flow [dense] [<auto-columns>]`.
    if let Some((rows, flow, auto_cols)) = p.try_parse(|p| {
        let rows = parse_track_list(p)?;
        if !slash(p) {
            return None;
        }
        let flow = auto_flow(p, true)?;
        let auto_cols = p.try_parse(parse_track_sizes).unwrap_or_else(|| vec![TrackSize::auto()]);
        Some((rows, flow, auto_cols))
    }) {
        return all(rows, TrackList::default(), None, vec![TrackSize::auto()], auto_cols, flow);
    }
    let mut t = grid_template(p)?;
    t.extend([
        (P::GridAutoRows, V::TrackSizes(vec![TrackSize::auto()])),
        (P::GridAutoColumns, V::TrackSizes(vec![TrackSize::auto()])),
        (P::GridAutoFlow, V::AutoFlow(AutoFlow::default())),
    ]);
    Some(t)
}

fn container_type(kw: &str) -> Option<ContainerType> {
    Some(match kw.to_ascii_lowercase().as_str() {
        "normal" => ContainerType::Normal,
        "inline-size" => ContainerType::InlineSize,
        "size" => ContainerType::Size,
        _ => return None,
    })
}

/// `none` or one or more container names (CSS-wide and reserved words are
/// not names).
fn container_names(p: &mut Parser<'_>) -> Option<Vec<String>> {
    let mut names = Vec::new();
    loop {
        p.skip_ws();
        let Some(Token::Ident(id)) = p.peek() else { break };
        let id = id.clone();
        if names.is_empty() && id.eq_ignore_ascii_case("none") {
            p.next();
            return Some(names);
        }
        if matches!(id.to_ascii_lowercase().as_str(), "and" | "or" | "not" | "default" | "initial" | "inherit" | "unset") {
            return None;
        }
        p.next();
        names.push(id);
    }
    (!names.is_empty()).then_some(names)
}

fn overflow_keyword(kw: &str) -> Option<Overflow> {
    Some(match kw {
        "visible" => Overflow::Visible,
        "hidden" => Overflow::Hidden,
        "clip" => Overflow::Clip,
        "scroll" => Overflow::Scroll,
        // `overlay` is Chrome's legacy alias of `auto`.
        "auto" | "overlay" => Overflow::Auto,
        _ => return None,
    })
}

/// `flex-direction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum FlexDirection {
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

impl FlexDirection {
    /// Whether the main axis is horizontal.
    #[must_use]
    pub fn is_row(self) -> bool {
        matches!(self, Self::Row | Self::RowReverse)
    }

    /// Whether items are placed from the main-end edge.
    #[must_use]
    pub fn is_reverse(self) -> bool {
        matches!(self, Self::RowReverse | Self::ColumnReverse)
    }
}

/// `flex-wrap`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum FlexWrap {
    NoWrap,
    Wrap,
    WrapReverse,
}

/// `justify-content` / `align-content` (CSS Box Alignment 3, the values
/// meaningful for flex layout; `start`/`left` map to `FlexStart` etc.).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum ContentAlignment {
    /// `normal`: `flex-start` for `justify-content`, `stretch` for
    /// `align-content`.
    Normal,
    FlexStart,
    FlexEnd,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
    Stretch,
}

/// `align-items` / `align-self`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum ItemAlignment {
    /// `align-self: auto`: use the container's `align-items`.
    Auto,
    /// `normal`: behaves as `stretch` for flex items.
    Normal,
    Stretch,
    FlexStart,
    FlexEnd,
    Center,
    Baseline,
}

/// `clear`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum Clear {
    None,
    Left,
    Right,
    Both,
}

/// `position`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

impl Position {
    /// Whether the box is taken out of flow (`absolute` / `fixed`).
    #[must_use]
    pub fn is_absolutely_positioned(self) -> bool {
        matches!(self, Position::Absolute | Position::Fixed)
    }
}

/// An `<easing-function>` (CSS Easing 1 §2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Easing {
    /// `linear` (and `linear()` with stops, which is not followed).
    Linear,
    /// `cubic-bezier(x1, y1, x2, y2)`; the keywords are curves too.
    CubicBezier([f32; 4]),
    /// `steps(n, <position>)`: `true` when the jump is at the start.
    Steps(u32, bool),
}

impl Easing {
    /// `ease`, the initial value.
    pub const EASE: Self = Self::CubicBezier([0.25, 0.1, 0.25, 1.0]);
}

/// One shadow of `box-shadow` as specified (CSS Backgrounds 3 §6.1).
#[derive(Clone, Debug, PartialEq)]
pub struct Shadow {
    /// The horizontal and vertical offsets.
    pub x: Length,
    #[allow(missing_docs)]
    pub y: Length,
    /// The blur radius (not negative).
    pub blur: Length,
    /// The spread distance.
    pub spread: Length,
    /// The colour (`currentcolor` when left out).
    pub color: Color,
    /// Whether it is an inner shadow.
    pub inset: bool,
}

/// A typed specified value. Which variant is valid depends on the
/// [`PropertyId`] it is paired with.
#[derive(Clone, Debug, PartialEq)]
#[allow(missing_docs)]
pub enum PropertyValue {
    Display(Display),
    Color(Color),
    /// margins, width, height, min-*/max-* (`Auto` = `none` for max-*).
    LengthPercentageAuto(LengthPercentageAuto),
    /// padding
    LengthPercentage(LengthPercentage),
    /// border widths
    Length(Length),
    BorderStyle(BorderStyle),
    FontFamily(Vec<FontFamily>),
    FontSize(FontSize),
    FontWeight(FontWeight),
    FontStyle(FontStyle),
    LineHeight(LineHeight),
    TextAlign(TextAlign),
    TextDecorationLine(TextDecorationLine),
    TextTransform(TextTransform),
    Content(Content),
    WhiteSpace(WhiteSpace),
    OverflowWrap(OverflowWrap),
    ListStyleType(ListStyleType),
    Visibility(Visibility),
    BorderCollapse(BorderCollapse),
    PointerEvents(PointerEvents),
    /// `background-image` layers.
    BackgroundImages(Vec<crate::background::BgImage>),
    /// `background-clip` / `background-origin` per layer.
    BackgroundBoxes(Vec<crate::background::BgBox>),
    /// `background-size` / `mask-size` per layer.
    BackgroundSizes(Vec<crate::background::BgSize>),
    /// `background-position` / `mask-position` per layer.
    BackgroundPositions(Vec<crate::background::BgPosition>),
    /// `background-repeat` / `mask-repeat` per layer.
    BackgroundRepeats(Vec<crate::background::BgRepeat>),
    BoxSizing(BoxSizing),
    /// `overflow-anchor`: whether it is `none`.
    OverflowAnchor(bool),
    /// `object-fit`: 0 `fill`, 1 `contain`, 2 `cover`, 3 `none`,
    /// 4 `scale-down`.
    ObjectFit(u8),
    /// `object-position`: one `<position>`.
    ObjectPosition(crate::background::BgPosition),
    /// `box-shadow`: the shadows, the first on top; empty for `none`.
    BoxShadow(Vec<Shadow>),
    Float(Float),
    Clear(Clear),
    /// `vertical-align`.
    VerticalAlign(VerticalAlign),
    Position(Position),
    /// `z-index`: `None` = `auto`.
    ZIndex(Option<i32>),
    /// `transition-property`: lower-cased property names, `all` or `none`.
    Names(Vec<String>),
    /// `transition-duration` / `transition-delay`, in seconds.
    Times(Vec<f32>),
    /// `transition-timing-function`.
    Easings(Vec<Easing>),
    /// `clip`: `None` for `auto`, else `rect()`'s top, right, bottom and
    /// left (`None` = `auto`).
    ClipRect(Option<[Option<Length>; 4]>),
    /// `clip-path`: `None` for `none`, else `inset()`'s top, right, bottom
    /// and left.
    ClipInset(Option<[LengthPercentage; 4]>),
    /// `caption-side`: whether the caption is below the table (`bottom`).
    CaptionBottom(bool),
    /// `aspect-ratio`: whether `auto` is given (a replaced element's own
    /// ratio wins), and the ratio (width / height), if any and not
    /// degenerate.
    AspectRatio(bool, Option<f32>),
    /// `column-width`: a length, or `auto`.
    ColumnWidth(Option<Length>),
    /// `column-count`: a number, or `auto`.
    ColumnCount(Option<u32>),
    /// `column-rule`.
    ColumnRule(Length, BorderStyle, Color),
    /// A flag. `column-fill`: whether columns are balanced (not `auto`);
    /// `break-inside`: whether a break is avoided; `font-variant-caps`:
    /// whether it is small capitals.
    ColumnFill(bool),
    /// `column-gap: normal` / `row-gap: normal`: 1em between columns of a
    /// multi-column container, nothing elsewhere.
    GapNormal,
    /// `counter-reset`, `counter-increment`, `counter-set`: counter names
    /// with their values (`none` is the empty list).
    Counters(Vec<(String, i32)>),
    /// `width: min-content | max-content | fit-content` (CSS Sizing 3 §3).
    SizeKeyword(SizeKeyword),
    ContainerType(ContainerType),
    SvgPaint(SvgPaint),
    TrackList(crate::grid::TrackList<LengthPercentage>),
    TrackSizes(Vec<crate::grid::TrackSize<LengthPercentage>>),
    /// `grid-template-areas`: `None` for `none`.
    GridAreas(Option<crate::grid::GridAreas>),
    AutoFlow(crate::grid::AutoFlow),
    GridLine(crate::grid::GridLine),
    /// `container-name`: empty for `none`.
    ContainerName(Vec<String>),
    /// `flex-direction`.
    FlexDirection(FlexDirection),
    /// `flex-wrap`.
    FlexWrap(FlexWrap),
    /// `justify-content`, `align-content`.
    ContentAlignment(ContentAlignment),
    /// `align-items`, `align-self`.
    ItemAlignment(ItemAlignment),
    /// A `<number>` (`flex-grow`, `flex-shrink`).
    Number(f32),
    /// A list of `<number>`s (`animation-iteration-count`; `infinite` is
    /// `f32::INFINITY`).
    Numbers(Vec<f32>),
    /// An `<integer>` (`order`).
    Integer(i32),
    /// `overflow-x`, `overflow-y`.
    Overflow(Overflow),
    /// `transform` (empty = `none`).
    Transform(Vec<TransformFunction>),
    /// `appearance`.
    Appearance(Appearance),
    /// `resize`: whether the box is resizable (anything but `none`).
    Resize(bool),
    /// A pair of `<length-percentage>`s: `transform-origin` (x y) or a
    /// corner radius (horizontal vertical).
    Pair(LengthPercentage, LengthPercentage),
}

/// One transform function (CSS Transforms 1 §12, Transforms 2 §12).
/// Angles are radians.
#[derive(Clone, Debug, PartialEq)]
pub enum TransformFunction {
    /// `matrix(a, b, c, d, e, f)`.
    Matrix([f32; 6]),
    /// `translate()`, `translateX()`, `translateY()`.
    Translate(LengthPercentage, LengthPercentage),
    /// `scale()`, `scaleX()`, `scaleY()`.
    Scale(f32, f32),
    /// `rotate()` / `rotateZ()`, clockwise.
    Rotate(f32),
    /// `skew()`, `skewX()`, `skewY()`.
    Skew(f32, f32),
    /// `translate3d()`, `translateZ()`: x, y and a z that is a length.
    Translate3d(LengthPercentage, LengthPercentage, LengthPercentage),
    /// `scale3d()`, `scaleZ()`.
    Scale3d(f32, f32, f32),
    /// `rotate3d(x, y, z, a)`, `rotateX()`, `rotateY()`: about the axis
    /// (x, y, z).
    Rotate3d(f32, f32, f32, f32),
    /// `perspective(<length> | none)`: `None` for `none`.
    Perspective(Option<LengthPercentage>),
    /// `matrix3d()`: the 16 values in their written (column) order.
    Matrix3d([f32; 16]),
}

/// A value or one of the CSS-wide keywords.
#[derive(Clone, Debug, PartialEq)]
pub enum DeclaredValue {
    /// A typed value.
    Value(PropertyValue),
    /// `inherit`
    Inherit,
    /// `initial`
    Initial,
    /// `unset` (also used for `revert` until cascade layers exist).
    Unset,
    /// A custom property's value, as tokens (CSS Variables 1 §2).
    Custom(crate::custom::CustomValue),
    /// A value containing `var()`, kept unparsed until computed-value time
    /// (CSS Variables 1 §3). `property` is the declared name, possibly a
    /// shorthand; each of its longhands carries the same tokens.
    Unparsed {
        /// The property as declared (lower-cased).
        property: std::sync::Arc<str>,
        /// The value's tokens.
        tokens: crate::custom::CustomValue,
    },
}

/// One longhand declaration, after shorthand expansion.
#[derive(Clone, Debug, PartialEq)]
pub struct Declaration {
    /// Which longhand.
    pub property: PropertyId,
    /// Its value.
    pub value: DeclaredValue,
    /// `!important`.
    pub important: bool,
}

/// Parses `name: value` into zero or more longhand declarations.
///
/// Returns an empty `Vec` for unknown properties or invalid values — per CSS
/// error handling the declaration is then ignored.
#[must_use]
pub fn parse_declaration(name: &str, value: &[Token], important: bool) -> Vec<Declaration> {
    let decl = |property, value| Declaration { property, value, important };
    // Custom properties: names are case-sensitive, values are kept as
    // tokens (CSS Variables 1 §2).
    if name.starts_with("--") && name.len() > 2 {
        let property = PropertyId::Custom(crate::custom::custom_property_id(name));
        let wide = match value {
            [Token::Ident(kw)] => match kw.to_ascii_lowercase().as_str() {
                "inherit" | "unset" | "revert" | "revert-layer" => Some(DeclaredValue::Inherit),
                "initial" => Some(DeclaredValue::Initial),
                _ => None,
            },
            _ => None,
        };
        return vec![decl(property, wide.unwrap_or_else(|| DeclaredValue::Custom(std::sync::Arc::from(value))))];
    }
    let name = physical_name(&name.to_ascii_lowercase());
    let substituted;
    let value = if crate::custom::contains_env(value) {
        match crate::custom::substitute_env(value) {
            Some(v) => {
                substituted = v;
                substituted.as_slice()
            }
            None => return Vec::new(),
        }
    } else {
        value
    };
    if crate::custom::contains_var(value) {
        let property: std::sync::Arc<str> = std::sync::Arc::from(name.as_str());
        let tokens: crate::custom::CustomValue = std::sync::Arc::from(value);
        return longhands_of(&name)
            .into_iter()
            .map(|id| {
                decl(id, DeclaredValue::Unparsed { property: std::sync::Arc::clone(&property), tokens: std::sync::Arc::clone(&tokens) })
            })
            .collect();
    }

    // CSS-wide keywords apply to every longhand of a shorthand.
    let mut p = Parser::new(value);
    let wide = p.try_parse(|p| {
        let kw = p.ident()?;
        if !p.is_exhausted() {
            return None;
        }
        match kw.as_str() {
            "inherit" => Some(DeclaredValue::Inherit),
            "initial" => Some(DeclaredValue::Initial),
            "unset" | "revert" | "revert-layer" => Some(DeclaredValue::Unset),
            _ => None,
        }
    });
    if let Some(wide) = wide {
        return longhands_of(&name).into_iter().map(|id| decl(id, wide.clone())).collect();
    }

    let parsed: Option<Vec<(PropertyId, PropertyValue)>> = parse_value(&name, &mut p).filter(|_| p.is_exhausted());
    parsed.unwrap_or_default().into_iter().map(|(id, v)| decl(id, DeclaredValue::Value(v))).collect()
}

/// Logical properties (CSS Logical Properties 1) under the default
/// writing mode, horizontal-tb and ltr: inline start/end are left/right,
/// block start/end are top/bottom, inline/block size are width/height.
/// Two-sided shorthands (`padding-inline`) are handled by
/// [`logical_pair`]. Right-to-left and vertical writing are not supported.
fn physical_name(name: &str) -> String {
    match name {
        "inline-size" => return "width".into(),
        "block-size" => return "height".into(),
        "min-inline-size" => return "min-width".into(),
        "max-inline-size" => return "max-width".into(),
        "min-block-size" => return "min-height".into(),
        "max-block-size" => return "max-height".into(),
        // CSS Backgrounds 4 §5.1 logical corners: block side, then inline.
        "border-start-start-radius" => return "border-top-left-radius".into(),
        "border-start-end-radius" => return "border-top-right-radius".into(),
        "border-end-start-radius" => return "border-bottom-left-radius".into(),
        "border-end-end-radius" => return "border-bottom-right-radius".into(),
        _ => {}
    }
    for (logical, physical) in [("inline-start", "left"), ("inline-end", "right"), ("block-start", "top"), ("block-end", "bottom")] {
        // inset-inline-start → left; margin-inline-start → margin-left;
        // border-inline-start-width → border-left-width.
        if let Some(rest) = name.strip_prefix("inset-")
            && rest == logical
        {
            return physical.into();
        }
        for prefix in ["margin-", "padding-", "border-"] {
            if let Some(rest) = name.strip_prefix(prefix)
                && let Some(tail) = rest.strip_prefix(logical)
                && (tail.is_empty() || matches!(tail, "-width" | "-style" | "-color"))
            {
                return format!("{prefix}{physical}{tail}");
            }
        }
    }
    name.to_owned()
}

/// A two-sided logical shorthand (`margin-inline: a b?`): the physical
/// name of the longhands and the two sides it sets.
fn logical_pair(name: &str) -> Option<(&'static str, [Side; 2])> {
    const INLINE: [Side; 2] = [Side::Left, Side::Right];
    const BLOCK: [Side; 2] = [Side::Top, Side::Bottom];
    Some(match name {
        "margin-inline" => ("margin", INLINE),
        "margin-block" => ("margin", BLOCK),
        "padding-inline" => ("padding", INLINE),
        "padding-block" => ("padding", BLOCK),
        "inset-inline" => ("inset", INLINE),
        "inset-block" => ("inset", BLOCK),
        "border-inline-width" => ("border-width", INLINE),
        "border-block-width" => ("border-width", BLOCK),
        "border-inline-style" => ("border-style", INLINE),
        "border-block-style" => ("border-style", BLOCK),
        "border-inline-color" => ("border-color", INLINE),
        "border-block-color" => ("border-color", BLOCK),
        "border-inline" => ("border", INLINE),
        "border-block" => ("border", BLOCK),
        _ => return None,
    })
}

/// The longhands a (possibly shorthand) property name expands to.
fn longhands_of(name: &str) -> Vec<PropertyId> {
    let sides = |f: fn(Side) -> PropertyId| Side::ALL.iter().map(|&s| f(s)).collect::<Vec<_>>();
    if let Some((base, pair)) = logical_pair(name) {
        // The physical four-sided shorthand's longhands, on the two sides.
        return longhands_of(base).into_iter().filter(|id| pair.iter().any(|&s| side_matches(id, s))).collect();
    }
    match name {
        "margin" => sides(PropertyId::Margin),
        "padding" => sides(PropertyId::Padding),
        "border-width" => sides(PropertyId::BorderWidth),
        "border-style" => sides(PropertyId::BorderStyle),
        "border-color" => sides(PropertyId::BorderColor),
        "border" => {
            let mut v = sides(PropertyId::BorderWidth);
            v.extend(sides(PropertyId::BorderStyle));
            v.extend(sides(PropertyId::BorderColor));
            v
        }
        "font" => vec![PropertyId::FontStyle, PropertyId::FontWeight, PropertyId::FontSize, PropertyId::LineHeight, PropertyId::FontFamily],
        "background" => vec![
            PropertyId::BackgroundColor,
            PropertyId::BackgroundImage,
            PropertyId::BackgroundClip,
            PropertyId::BackgroundOrigin,
            PropertyId::BackgroundSize,
            PropertyId::BackgroundPosition,
            PropertyId::BackgroundRepeat,
        ],
        "mask" | "-webkit-mask" => vec![PropertyId::MaskImage, PropertyId::MaskSize, PropertyId::MaskPosition, PropertyId::MaskRepeat],
        "list-style" => vec![PropertyId::ListStyleType],
        "text-decoration" => vec![PropertyId::TextDecorationLine],
        "inset" => sides(PropertyId::Inset),
        "flex" => vec![PropertyId::FlexGrow, PropertyId::FlexShrink, PropertyId::FlexBasis],
        "flex-flow" => vec![PropertyId::FlexDirection, PropertyId::FlexWrap],
        "gap" | "grid-gap" => vec![PropertyId::RowGap, PropertyId::ColumnGap],
        "columns" | "-webkit-columns" => vec![PropertyId::ColumnWidth, PropertyId::ColumnCount],
        "border-spacing" => vec![PropertyId::BorderSpacingX, PropertyId::BorderSpacingY],
        "overflow" => vec![PropertyId::OverflowX, PropertyId::OverflowY],
        "transition" | "-webkit-transition" => vec![
            PropertyId::TransitionProperty,
            PropertyId::TransitionDuration,
            PropertyId::TransitionDelay,
            PropertyId::TransitionTimingFunction,
        ],
        "animation" | "-webkit-animation" => ANIMATION_LONGHANDS.to_vec(),
        "container" => vec![PropertyId::ContainerName, PropertyId::ContainerType],
        "grid-row" => vec![PropertyId::GridRowStart, PropertyId::GridRowEnd],
        "grid-column" => vec![PropertyId::GridColumnStart, PropertyId::GridColumnEnd],
        "grid-area" => vec![PropertyId::GridRowStart, PropertyId::GridColumnStart, PropertyId::GridRowEnd, PropertyId::GridColumnEnd],
        "grid-template" => vec![PropertyId::GridTemplateRows, PropertyId::GridTemplateColumns, PropertyId::GridTemplateAreas],
        "grid" => vec![
            PropertyId::GridTemplateRows,
            PropertyId::GridTemplateColumns,
            PropertyId::GridTemplateAreas,
            PropertyId::GridAutoRows,
            PropertyId::GridAutoColumns,
            PropertyId::GridAutoFlow,
        ],
        "place-items" => vec![PropertyId::AlignItems, PropertyId::JustifyItems],
        "place-self" => vec![PropertyId::AlignSelf, PropertyId::JustifySelf],
        "place-content" => vec![PropertyId::AlignContent, PropertyId::JustifyContent],
        "border-radius" | "-webkit-border-radius" => (0..4).map(PropertyId::BorderRadius).collect(),
        other => {
            if let Some(side) = side_of_border_shorthand(other) {
                return vec![PropertyId::BorderWidth(side), PropertyId::BorderStyle(side), PropertyId::BorderColor(side)];
            }
            longhand_id(other).into_iter().collect()
        }
    }
}

fn side_from(name: &str) -> Option<Side> {
    Some(match name {
        "top" => Side::Top,
        "right" => Side::Right,
        "bottom" => Side::Bottom,
        "left" => Side::Left,
        _ => return None,
    })
}

fn side_of_border_shorthand(name: &str) -> Option<Side> {
    side_from(name.strip_prefix("border-")?)
}

fn longhand_id(name: &str) -> Option<PropertyId> {
    use PropertyId as P;
    if let Some(rest) = name.strip_prefix("margin-") {
        return side_from(rest).map(P::Margin);
    }
    if let Some(rest) = name.strip_prefix("padding-") {
        return side_from(rest).map(P::Padding);
    }
    // `border-<side>-<part>`; other `border-*` names (`border-collapse`,
    // `border-spacing`) are looked up below.
    if let Some(rest) = name.strip_prefix("border-")
        && let Some((side, what)) = rest.split_once('-')
        && let Some(side) = side_from(side)
        && matches!(what, "width" | "style" | "color")
    {
        return Some(match what {
            "width" => P::BorderWidth(side),
            "style" => P::BorderStyle(side),
            _ => P::BorderColor(side),
        });
    }
    Some(match name {
        "display" => P::Display,
        "color" => P::Color,
        "background-color" => P::BackgroundColor,
        "background-image" => P::BackgroundImage,
        "background-clip" | "-webkit-background-clip" => P::BackgroundClip,
        "background-origin" => P::BackgroundOrigin,
        "background-size" | "-webkit-background-size" => P::BackgroundSize,
        "background-position" => P::BackgroundPosition,
        "background-repeat" => P::BackgroundRepeat,
        "mask-image" | "-webkit-mask-image" => P::MaskImage,
        "mask-size" | "-webkit-mask-size" => P::MaskSize,
        "mask-position" | "-webkit-mask-position" => P::MaskPosition,
        "mask-repeat" | "-webkit-mask-repeat" => P::MaskRepeat,
        "width" => P::Width,
        "height" => P::Height,
        "min-width" => P::MinWidth,
        "min-height" => P::MinHeight,
        "max-width" => P::MaxWidth,
        "max-height" => P::MaxHeight,
        "box-sizing" => P::BoxSizing,
        "overflow-anchor" => P::OverflowAnchor,
        "object-fit" => P::ObjectFit,
        "object-position" => P::ObjectPosition,
        "box-shadow" | "-webkit-box-shadow" => P::BoxShadow,
        "font-family" => P::FontFamily,
        "font-size" => P::FontSize,
        "font-weight" => P::FontWeight,
        "font-style" => P::FontStyle,
        "line-height" => P::LineHeight,
        "text-align" => P::TextAlign,
        "text-decoration-line" => P::TextDecorationLine,
        "text-transform" => P::TextTransform,
        "font-variant" | "font-variant-caps" => P::FontVariantCaps,
        "content-visibility" => P::ContentVisibility,
        "column-rule-width" | "-webkit-column-rule-width" => P::ColumnRuleWidth,
        "column-rule-style" | "-webkit-column-rule-style" => P::ColumnRuleStyle,
        "column-rule-color" | "-webkit-column-rule-color" => P::ColumnRuleColor,
        "orphans" => P::Orphans,
        "widows" => P::Widows,
        "column-span" | "-webkit-column-span" => P::ColumnSpan,
        "break-before" | "-webkit-column-break-before" => P::BreakBefore,
        "break-after" | "-webkit-column-break-after" => P::BreakAfter,
        "word-spacing" => P::WordSpacing,
        "-webkit-line-clamp" => P::WebkitLineClamp,
        "-webkit-box-orient" => P::WebkitBoxOrient,
        "-webkit-box-direction" => P::WebkitBoxDirection,
        "-webkit-box-pack" => P::WebkitBoxPack,
        "-webkit-box-align" => P::WebkitBoxAlign,
        "-webkit-box-flex" => P::WebkitBoxFlex,
        "-webkit-box-ordinal-group" => P::WebkitBoxOrdinalGroup,
        "letter-spacing" => P::LetterSpacing,
        "content" => P::Content,
        "white-space" => P::WhiteSpace,
        "overflow-wrap" | "word-wrap" => P::OverflowWrap,
        "list-style-type" => P::ListStyleType,
        "visibility" => P::Visibility,
        "pointer-events" => P::PointerEvents,
        "float" => P::Float,
        "clear" => P::Clear,
        "vertical-align" => P::VerticalAlign,
        "position" => P::Position,
        "top" => P::Inset(Side::Top),
        "right" => P::Inset(Side::Right),
        "bottom" => P::Inset(Side::Bottom),
        "left" => P::Inset(Side::Left),
        "z-index" => P::ZIndex,
        "flex-direction" => P::FlexDirection,
        "flex-wrap" => P::FlexWrap,
        "flex-grow" => P::FlexGrow,
        "flex-shrink" => P::FlexShrink,
        "flex-basis" => P::FlexBasis,
        "order" => P::Order,
        "justify-content" => P::JustifyContent,
        "align-content" => P::AlignContent,
        "align-items" => P::AlignItems,
        "align-self" => P::AlignSelf,
        "row-gap" | "grid-row-gap" => P::RowGap,
        "column-gap" | "grid-column-gap" => P::ColumnGap,
        "border-collapse" => P::BorderCollapse,
        "overflow-x" => P::OverflowX,
        "overflow-y" => P::OverflowY,
        "opacity" => P::Opacity,
        "transition-property" | "-webkit-transition-property" => P::TransitionProperty,
        "transition-duration" | "-webkit-transition-duration" => P::TransitionDuration,
        "transition-delay" | "-webkit-transition-delay" => P::TransitionDelay,
        "transition-timing-function" | "-webkit-transition-timing-function" => P::TransitionTimingFunction,
        "animation-name" | "-webkit-animation-name" => P::AnimationName,
        "animation-duration" | "-webkit-animation-duration" => P::AnimationDuration,
        "animation-timing-function" | "-webkit-animation-timing-function" => P::AnimationTimingFunction,
        "animation-iteration-count" | "-webkit-animation-iteration-count" => P::AnimationIterationCount,
        "animation-direction" | "-webkit-animation-direction" => P::AnimationDirection,
        "animation-play-state" | "-webkit-animation-play-state" => P::AnimationPlayState,
        "animation-delay" | "-webkit-animation-delay" => P::AnimationDelay,
        "animation-fill-mode" | "-webkit-animation-fill-mode" => P::AnimationFillMode,
        "clip" => P::Clip,
        "clip-path" | "-webkit-clip-path" => P::ClipPath,
        "caption-side" => P::CaptionSide,
        "aspect-ratio" => P::AspectRatio,
        "column-width" | "-webkit-column-width" => P::ColumnWidth,
        "column-count" | "-webkit-column-count" => P::ColumnCount,
        "column-rule" | "-webkit-column-rule" => P::ColumnRule,
        "column-fill" => P::ColumnFill,
        "break-inside" | "page-break-inside" | "-webkit-column-break-inside" => P::BreakInside,
        "counter-reset" => P::CounterReset,
        "counter-increment" => P::CounterIncrement,
        "counter-set" => P::CounterSet,
        "grid-template-columns" => P::GridTemplateColumns,
        "grid-template-rows" => P::GridTemplateRows,
        "grid-template-areas" => P::GridTemplateAreas,
        "grid-auto-columns" => P::GridAutoColumns,
        "grid-auto-rows" => P::GridAutoRows,
        "grid-auto-flow" => P::GridAutoFlow,
        "grid-row-start" => P::GridRowStart,
        "grid-row-end" => P::GridRowEnd,
        "grid-column-start" => P::GridColumnStart,
        "grid-column-end" => P::GridColumnEnd,
        "justify-items" => P::JustifyItems,
        "justify-self" => P::JustifySelf,
        "fill" => P::Fill,
        "stroke" => P::Stroke,
        "stroke-width" => P::StrokeWidth,
        "container-type" => P::ContainerType,
        "container-name" => P::ContainerName,
        "transform" | "-webkit-transform" => P::Transform,
        "transform-origin" | "-webkit-transform-origin" => P::TransformOrigin,
        "appearance" | "-webkit-appearance" | "-moz-appearance" => P::Appearance,
        "resize" => P::Resize,
        "border-top-left-radius" => P::BorderRadius(0),
        "border-top-right-radius" => P::BorderRadius(1),
        "border-bottom-right-radius" => P::BorderRadius(2),
        "border-bottom-left-radius" => P::BorderRadius(3),
        _ => return None,
    })
}

type Parsed = Option<Vec<(PropertyId, PropertyValue)>>;

fn parse_value(name: &str, p: &mut Parser<'_>) -> Parsed {
    use PropertyId as P;
    use PropertyValue as V;
    if let Some((base, pair)) = logical_pair(name) {
        return logical_two_sides(base, pair, p);
    }
    match name {
        "margin" => four_sides(p, P::Margin, |p| parse_length_percentage_auto(p).map(V::LengthPercentageAuto)),
        "padding" => four_sides(p, P::Padding, |p| non_negative_lp(p).map(V::LengthPercentage)),
        "border-width" => four_sides(p, P::BorderWidth, |p| border_width(p).map(V::Length)),
        "border-style" => four_sides(p, P::BorderStyle, |p| border_style(p).map(V::BorderStyle)),
        "border-color" => four_sides(p, P::BorderColor, |p| parse_color(p).map(V::Color)),
        "border" => {
            let mut out = Vec::new();
            for side in Side::ALL {
                out.extend(border_side(&mut p.clone(), side)?);
            }
            // Consume input once more on the real parser for exhaustion check.
            border_side(p, Side::Top)?;
            Some(out)
        }
        "background" => background(p),
        "mask" | "-webkit-mask" => mask_shorthand(p),
        "inset" => four_sides(p, P::Inset, |p| parse_length_percentage_auto(p).map(V::LengthPercentageAuto)),
        "columns" | "-webkit-columns" => {
            // `columns: <column-width> || <column-count>` (Multi-column 1 §3.3).
            let (mut width, mut count, mut n) = (None, None, 0);
            while !p.is_exhausted() && n < 2 {
                n += 1;
                if p.keyword("auto") {
                    continue;
                }
                if let Some(c) = p.try_parse(column_count) {
                    count = Some(c);
                } else {
                    width = Some(parse_length(p)?);
                }
            }
            (n > 0).then(|| vec![(P::ColumnWidth, V::ColumnWidth(width)), (P::ColumnCount, V::ColumnCount(count))])
        }
        "font" => font_shorthand(p),
        "flex" => flex_shorthand(p),
        "border-radius" | "-webkit-border-radius" => border_radius_shorthand(p),
        "overflow" => {
            // `overflow: <x> <y>?` (CSS Overflow 3 §3.1).
            let x = overflow_keyword(&p.ident()?)?;
            let y = if p.is_exhausted() { x } else { overflow_keyword(&p.ident()?)? };
            Some(vec![(P::OverflowX, V::Overflow(x)), (P::OverflowY, V::Overflow(y))])
        }
        "flex-flow" => {
            let (mut dir, mut wrap) = (None, None);
            while !p.is_exhausted() {
                let kw = p.ident()?;
                if dir.is_none()
                    && let Some(d) = flex_direction(&kw)
                {
                    dir = Some(d);
                } else if wrap.is_none()
                    && let Some(w) = flex_wrap(&kw)
                {
                    wrap = Some(w);
                } else {
                    return None;
                }
            }
            (dir.is_some() || wrap.is_some()).then(|| {
                vec![
                    (P::FlexDirection, V::FlexDirection(dir.unwrap_or(FlexDirection::Row))),
                    (P::FlexWrap, V::FlexWrap(wrap.unwrap_or(FlexWrap::NoWrap))),
                ]
            })
        }
        // `border-spacing: <h> <v>?` (lengths only, no percentages).
        "border-spacing" => {
            let len = |p: &mut Parser<'_>| match non_negative_lp(p)? {
                l @ LengthPercentage::Length(_) => Some(PropertyValue::LengthPercentage(l)),
                _ => None,
            };
            let h = len(p)?;
            let v = if p.is_exhausted() { h.clone() } else { len(p)? };
            Some(vec![(P::BorderSpacingX, h), (P::BorderSpacingY, v)])
        }
        "grid-row" | "grid-column" => {
            let lines = grid_lines(p, 2)?;
            let start = lines[0].clone();
            let end = lines.get(1).cloned().unwrap_or_else(|| ident_or_auto(&start));
            let (s, e) = if name == "grid-row" { (P::GridRowStart, P::GridRowEnd) } else { (P::GridColumnStart, P::GridColumnEnd) };
            Some(vec![(s, V::GridLine(start)), (e, V::GridLine(end))])
        }
        "grid-area" => {
            let l = grid_lines(p, 4)?;
            let row_start = l[0].clone();
            let col_start = l.get(1).cloned().unwrap_or_else(|| ident_or_auto(&row_start));
            let row_end = l.get(2).cloned().unwrap_or_else(|| ident_or_auto(&row_start));
            let col_end = l.get(3).cloned().unwrap_or_else(|| ident_or_auto(&col_start));
            Some(vec![
                (P::GridRowStart, V::GridLine(row_start)),
                (P::GridColumnStart, V::GridLine(col_start)),
                (P::GridRowEnd, V::GridLine(row_end)),
                (P::GridColumnEnd, V::GridLine(col_end)),
            ])
        }
        "grid-template" => grid_template(p),
        "grid" => grid_shorthand(p),
        "place-items" | "place-self" => {
            let align = item_alignment(p)?;
            let justify = if p.is_exhausted() { align } else { justify_alignment(p)? };
            if name == "place-items" {
                if align == ItemAlignment::Auto || justify == ItemAlignment::Auto {
                    return None;
                }
                Some(vec![(P::AlignItems, V::ItemAlignment(align)), (P::JustifyItems, V::ItemAlignment(justify))])
            } else {
                Some(vec![(P::AlignSelf, V::ItemAlignment(align)), (P::JustifySelf, V::ItemAlignment(justify))])
            }
        }
        "place-content" => {
            let align = content_alignment(p)?;
            let justify = if p.is_exhausted() { align } else { content_alignment(p)? };
            Some(vec![(P::AlignContent, V::ContentAlignment(align)), (P::JustifyContent, V::ContentAlignment(justify))])
        }
        // `container: <name> [ / <type> ]` (CSS Conditional 5 §6.3).
        "container" => {
            let names = container_names(p)?;
            p.skip_ws();
            let ty = if matches!(p.peek(), Some(Token::Delim('/'))) {
                p.next();
                p.skip_ws();
                container_type(&p.ident()?)?
            } else {
                ContainerType::Normal
            };
            Some(vec![(P::ContainerName, V::ContainerName(names)), (P::ContainerType, V::ContainerType(ty))])
        }
        "gap" | "grid-gap" => {
            let row = gap_value(p)?;
            let col = if p.is_exhausted() { row.clone() } else { gap_value(p)? };
            Some(vec![(P::RowGap, row), (P::ColumnGap, col)])
        }
        "list-style" => {
            // Only the type component is supported; position/image are skipped.
            let mut ty = ListStyleType::Disc;
            let mut any = false;
            while !p.is_exhausted() {
                if let Some(t) = p.try_parse(list_style_type) {
                    ty = t;
                } else {
                    p.ident()?; // `inside`, `outside`, … accepted and ignored
                }
                any = true;
            }
            any.then(|| vec![(P::ListStyleType, V::ListStyleType(ty))])
        }
        "text-decoration" => {
            // `text-decoration: underline red solid` — colour/style ignored.
            let mut line = TextDecorationLine::NONE;
            let mut any = false;
            while !p.is_exhausted() {
                if let Some(l) = p.try_parse(text_decoration_line) {
                    line = l;
                } else if parse_color(p).is_none() {
                    p.ident()?;
                }
                any = true;
            }
            any.then(|| vec![(P::TextDecorationLine, V::TextDecorationLine(line))])
        }
        "transition" | "-webkit-transition" => transition_shorthand(p),
        "animation" | "-webkit-animation" => animation_shorthand(p),
        other => {
            if let Some(side) = side_of_border_shorthand(other) {
                return border_side(p, side);
            }
            let id = longhand_id(other)?;
            parse_longhand(id, p).map(|v| vec![(id, v)])
        }
    }
}

/// A `<time>`, in seconds.
fn time(p: &mut Parser<'_>) -> Option<f32> {
    p.try_parse(|p| match p.next()? {
        Token::Dimension { value, unit } if unit == "s" => Some(*value),
        Token::Dimension { value, unit } if unit == "ms" => Some(*value / 1000.0),
        _ => None,
    })
}

/// One or more comma-separated items.
fn comma_list<T>(p: &mut Parser<'_>, mut item: impl FnMut(&mut Parser<'_>) -> Option<T>) -> Option<Vec<T>> {
    let mut out = vec![item(p)?];
    while matches!(p.peek(), Some(Token::Comma)) {
        p.next();
        out.push(item(p)?);
    }
    Some(out)
}

/// An `<easing-function>` (CSS Easing 1 §2).
fn easing(p: &mut Parser<'_>) -> Option<Easing> {
    fn numbers(args: &[Token]) -> Option<Vec<f32>> {
        let mut p = Parser::new(args);
        comma_list(&mut p, |p| match p.next()? {
            Token::Number { value, .. } => Some(*value),
            _ => None,
        })
        .filter(|_| p.is_exhausted())
    }
    p.try_parse(|p| match p.next()? {
        Token::Ident(s) => Some(match s.to_ascii_lowercase().as_str() {
            "linear" => Easing::Linear,
            "ease" => Easing::EASE,
            "ease-in" => Easing::CubicBezier([0.42, 0.0, 1.0, 1.0]),
            "ease-out" => Easing::CubicBezier([0.0, 0.0, 0.58, 1.0]),
            "ease-in-out" => Easing::CubicBezier([0.42, 0.0, 0.58, 1.0]),
            "step-start" => Easing::Steps(1, true),
            "step-end" => Easing::Steps(1, false),
            _ => return None,
        }),
        Token::Function(f) => {
            let args = p.function_args();
            match f.to_ascii_lowercase().as_str() {
                "cubic-bezier" => {
                    let n = numbers(args)?;
                    let [x1, y1, x2, y2] = n.as_slice() else { return None };
                    ((0.0..=1.0).contains(x1) && (0.0..=1.0).contains(x2)).then_some(Easing::CubicBezier([*x1, *y1, *x2, *y2]))
                }
                "steps" => {
                    let mut a = Parser::new(args);
                    let n = match a.next()? {
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        Token::Number { value, is_integer: true } if *value >= 1.0 => *value as u32,
                        _ => return None,
                    };
                    let start = if a.is_exhausted() {
                        false
                    } else {
                        if !matches!(a.next()?, Token::Comma) {
                            return None;
                        }
                        match a.ident()?.as_str() {
                            "start" | "jump-start" => true,
                            "end" | "jump-end" | "jump-none" | "jump-both" => false,
                            _ => return None,
                        }
                    };
                    a.is_exhausted().then_some(Easing::Steps(n, start))
                }
                "linear" => Some(Easing::Linear),
                _ => None,
            }
        }
        _ => None,
    })
}

/// The longhands of `animation`, in the order its parser returns them.
const ANIMATION_LONGHANDS: [PropertyId; 8] = [
    PropertyId::AnimationName,
    PropertyId::AnimationDuration,
    PropertyId::AnimationTimingFunction,
    PropertyId::AnimationIterationCount,
    PropertyId::AnimationDirection,
    PropertyId::AnimationPlayState,
    PropertyId::AnimationDelay,
    PropertyId::AnimationFillMode,
];

/// An `<keyframes-name>` or `none`, as written (names are case-sensitive).
fn animation_name(p: &mut Parser<'_>) -> Option<String> {
    p.try_parse(|p| match p.next()? {
        Token::Ident(s) if s.eq_ignore_ascii_case("none") => Some("none".to_owned()),
        Token::Ident(s) if !["initial", "inherit", "unset", "default"].contains(&s.to_ascii_lowercase().as_str()) => Some(s.clone()),
        Token::String(s) => Some(s.clone()),
        _ => None,
    })
}

/// `infinite` or a non-negative `<number>`.
fn iteration_count(p: &mut Parser<'_>) -> Option<f32> {
    if p.keyword("infinite") {
        return Some(f32::INFINITY);
    }
    p.try_parse(|p| match p.next()? {
        Token::Number { value, .. } if *value >= 0.0 => Some(*value),
        _ => None,
    })
}

/// One of `words`.
fn keyword_of(p: &mut Parser<'_>, words: &[&str]) -> Option<String> {
    p.try_parse(|p| p.ident().filter(|w| words.contains(&w.as_str())))
}

/// `animation: <single-animation>#` (CSS Animations 1 §3.9): in each, up
/// to two times (duration, then delay), an easing function, an iteration
/// count, a direction, a fill mode, a play state and a name, in any order.
/// A keyword is the other longhands' first, so a name is what is left.
fn animation_shorthand(p: &mut Parser<'_>) -> Parsed {
    let mut lists: [Vec<PropertyValue>; 8] = Default::default();
    loop {
        let (mut times, mut eased, mut count, mut direction, mut fill, mut play, mut name) =
            (Vec::new(), None, None, None, None, None, None);
        let mut any = false;
        while !p.is_exhausted() && !matches!(p.peek(), Some(Token::Comma)) {
            if times.len() < 2
                && let Some(t) = time(p)
            {
                times.push(t);
            } else if eased.is_none()
                && let Some(e) = easing(p)
            {
                eased = Some(e);
            } else if count.is_none()
                && let Some(c) = iteration_count(p)
            {
                count = Some(c);
            } else if direction.is_none()
                && let Some(d) = keyword_of(p, &["normal", "reverse", "alternate", "alternate-reverse"])
            {
                direction = Some(d);
            } else if fill.is_none()
                && let Some(f) = keyword_of(p, &["none", "forwards", "backwards", "both"])
            {
                fill = Some(f);
            } else if play.is_none()
                && let Some(s) = keyword_of(p, &["running", "paused"])
            {
                play = Some(s);
            } else if name.is_none()
                && let Some(n) = animation_name(p)
            {
                name = Some(n);
            } else {
                return None;
            }
            any = true;
        }
        if !any || times.first().is_some_and(|d| *d < 0.0) {
            return None;
        }
        lists[0].push(PropertyValue::Names(vec![name.unwrap_or_else(|| "none".to_owned())]));
        lists[1].push(PropertyValue::Times(vec![times.first().copied().unwrap_or(0.0)]));
        lists[2].push(PropertyValue::Easings(vec![eased.unwrap_or(Easing::EASE)]));
        lists[3].push(PropertyValue::Numbers(vec![count.unwrap_or(1.0)]));
        lists[4].push(PropertyValue::Names(vec![direction.unwrap_or_else(|| "normal".to_owned())]));
        lists[5].push(PropertyValue::Names(vec![play.unwrap_or_else(|| "running".to_owned())]));
        lists[6].push(PropertyValue::Times(vec![times.get(1).copied().unwrap_or(0.0)]));
        lists[7].push(PropertyValue::Names(vec![fill.unwrap_or_else(|| "none".to_owned())]));
        if p.next().is_none() {
            break;
        }
    }
    // Each longhand's list: the layers' values in order.
    let joined = |items: Vec<PropertyValue>| -> PropertyValue {
        match items.first() {
            Some(PropertyValue::Names(_)) => {
                PropertyValue::Names(items.into_iter().flat_map(|v| if let PropertyValue::Names(n) = v { n } else { Vec::new() }).collect())
            }
            Some(PropertyValue::Times(_)) => {
                PropertyValue::Times(items.into_iter().flat_map(|v| if let PropertyValue::Times(n) = v { n } else { Vec::new() }).collect())
            }
            Some(PropertyValue::Easings(_)) => PropertyValue::Easings(
                items.into_iter().flat_map(|v| if let PropertyValue::Easings(n) = v { n } else { Vec::new() }).collect(),
            ),
            _ => PropertyValue::Numbers(
                items.into_iter().flat_map(|v| if let PropertyValue::Numbers(n) = v { n } else { Vec::new() }).collect(),
            ),
        }
    };
    Some(ANIMATION_LONGHANDS.iter().copied().zip(lists.into_iter().map(joined)).collect())
}

/// `transition: <single-transition>#` (CSS Transitions 1 §2.5): in each,
/// a property name (or `none`), up to two times (the first is the
/// duration, the second the delay), an easing function and a
/// `transition-behavior`, in any order.
fn transition_shorthand(p: &mut Parser<'_>) -> Parsed {
    let (mut names, mut durations, mut delays, mut easings) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    loop {
        let (mut name, mut times, mut eased, mut behavior, mut any) = (None, Vec::new(), None, false, false);
        while !p.is_exhausted() && !matches!(p.peek(), Some(Token::Comma)) {
            if times.len() < 2
                && let Some(t) = time(p)
            {
                times.push(t);
            } else if eased.is_none()
                && let Some(e) = easing(p)
            {
                eased = Some(e);
            } else if !behavior && (p.keyword("normal") || p.keyword("allow-discrete")) {
                behavior = true;
            } else if name.is_none() {
                name = Some(p.ident()?);
            } else {
                return None;
            }
            any = true;
        }
        if !any || times.first().is_some_and(|d| *d < 0.0) {
            return None;
        }
        names.push(name.unwrap_or_else(|| "all".to_owned()));
        durations.push(times.first().copied().unwrap_or(0.0));
        delays.push(times.get(1).copied().unwrap_or(0.0));
        easings.push(eased.unwrap_or(Easing::EASE));
        if p.next().is_none() {
            break;
        }
    }
    // `none` is only valid as the whole list.
    if names.len() > 1 && names.iter().any(|n| n == "none") {
        return None;
    }
    Some(vec![
        (PropertyId::TransitionProperty, PropertyValue::Names(names)),
        (PropertyId::TransitionDuration, PropertyValue::Times(durations)),
        (PropertyId::TransitionDelay, PropertyValue::Times(delays)),
        (PropertyId::TransitionTimingFunction, PropertyValue::Easings(easings)),
    ])
}

/// Parses the value of a single longhand.
fn parse_longhand(id: PropertyId, p: &mut Parser<'_>) -> Option<PropertyValue> {
    use PropertyId as P;
    use PropertyValue as V;
    Some(match id {
        P::Custom(_) => return None, // handled by `parse_declaration`
        P::Display => V::Display(display(p)?),
        P::Color => V::Color(parse_color(p)?),
        P::BackgroundColor | P::BorderColor(_) => V::Color(parse_color(p)?),
        P::Margin(_) | P::Inset(_) => V::LengthPercentageAuto(parse_length_percentage_auto(p)?),
        P::Float => V::Float(match p.ident()?.as_str() {
            "none" => Float::None,
            "left" | "inline-start" => Float::Left,
            "right" | "inline-end" => Float::Right,
            _ => return None,
        }),
        P::VerticalAlign => V::VerticalAlign(if let Some(lp) = p.try_parse(crate::values::parse_length_percentage) {
            VerticalAlign::Shift(lp)
        } else {
            match p.ident()?.as_str() {
                "baseline" => VerticalAlign::Baseline,
                "sub" => VerticalAlign::Sub,
                "super" => VerticalAlign::Super,
                "text-top" => VerticalAlign::TextTop,
                "text-bottom" => VerticalAlign::TextBottom,
                "middle" => VerticalAlign::Middle,
                "top" => VerticalAlign::Top,
                "bottom" => VerticalAlign::Bottom,
                _ => return None,
            }
        }),
        P::Clear => V::Clear(match p.ident()?.as_str() {
            "none" => Clear::None,
            "left" | "inline-start" => Clear::Left,
            "right" | "inline-end" => Clear::Right,
            "both" => Clear::Both,
            _ => return None,
        }),
        P::Position => V::Position(match p.ident()?.as_str() {
            "static" => Position::Static,
            "relative" => Position::Relative,
            "absolute" => Position::Absolute,
            "fixed" => Position::Fixed,
            "sticky" | "-webkit-sticky" => Position::Sticky,
            _ => return None,
        }),
        P::OverflowX | P::OverflowY => V::Overflow(overflow_keyword(&p.ident()?)?),
        P::Transform => V::Transform(if p.keyword("none") { Vec::new() } else { transform_list(p)? }),
        P::TransformOrigin => transform_origin(p)?,
        P::Appearance => V::Appearance(if p.ident()? == "none" { Appearance::None } else { Appearance::Auto }),
        P::Resize => match p.ident()?.as_str() {
            "none" => V::Resize(false),
            "both" | "horizontal" | "vertical" | "block" | "inline" | "auto" => V::Resize(true),
            _ => return None,
        },
        P::BorderRadius(_) => {
            let h = non_negative_lp(p)?;
            let v = p.try_parse(non_negative_lp).unwrap_or_else(|| h.clone());
            V::Pair(h, v)
        }
        P::TransitionProperty => V::Names(comma_list(p, |p| p.ident())?),
        P::TransitionDuration => V::Times(comma_list(p, |p| time(p).filter(|t| *t >= 0.0))?),
        P::TransitionDelay => V::Times(comma_list(p, time)?),
        P::TransitionTimingFunction => V::Easings(comma_list(p, easing)?),
        P::AnimationName => V::Names(comma_list(p, animation_name)?),
        P::AnimationDuration => V::Times(comma_list(p, |p| time(p).filter(|t| *t >= 0.0))?),
        P::AnimationDelay => V::Times(comma_list(p, time)?),
        P::AnimationTimingFunction => V::Easings(comma_list(p, easing)?),
        P::AnimationIterationCount => V::Numbers(comma_list(p, iteration_count)?),
        P::AnimationDirection => V::Names(comma_list(p, |p| keyword_of(p, &["normal", "reverse", "alternate", "alternate-reverse"]))?),
        P::AnimationFillMode => V::Names(comma_list(p, |p| keyword_of(p, &["none", "forwards", "backwards", "both"]))?),
        P::AnimationPlayState => V::Names(comma_list(p, |p| keyword_of(p, &["running", "paused"]))?),
        // `<number> | <percentage>`, clamped to [0, 1] at computed-value time.
        P::Opacity => V::Number(match p.next()? {
            Token::Number { value, .. } => value.clamp(0.0, 1.0),
            Token::Percentage(v) => (v / 100.0).clamp(0.0, 1.0),
            _ => return None,
        }),
        P::FlexDirection => V::FlexDirection(flex_direction(&p.ident()?)?),
        P::FlexWrap => V::FlexWrap(flex_wrap(&p.ident()?)?),
        P::FlexGrow | P::FlexShrink => V::Number(non_negative_number(p)?),
        P::FlexBasis => {
            if p.keyword("content") {
                V::LengthPercentageAuto(LengthPercentageAuto::Auto)
            } else {
                let v = parse_length_percentage_auto(p)?;
                if let LengthPercentageAuto::LengthPercentage(lp) = &v
                    && lp_is_negative(lp)
                {
                    return None;
                }
                V::LengthPercentageAuto(v)
            }
        }
        P::Order => match p.next()? {
            #[allow(clippy::cast_possible_truncation)]
            Token::Number { value, is_integer: true } => V::Integer(*value as i32),
            _ => return None,
        },
        P::JustifyContent | P::AlignContent => V::ContentAlignment(content_alignment(p)?),
        P::AlignItems | P::AlignSelf => {
            let a = item_alignment(p)?;
            if a == ItemAlignment::Auto && id == P::AlignItems {
                return None;
            }
            V::ItemAlignment(a)
        }
        P::RowGap | P::ColumnGap => gap_value(p)?,
        P::BorderSpacingX | P::BorderSpacingY => match non_negative_lp(p)? {
            l @ LengthPercentage::Length(_) => V::LengthPercentage(l),
            _ => return None,
        },
        P::BorderCollapse => V::BorderCollapse(match p.ident()?.as_str() {
            "separate" => BorderCollapse::Separate,
            "collapse" => BorderCollapse::Collapse,
            _ => return None,
        }),
        P::GridTemplateColumns | P::GridTemplateRows => V::TrackList(crate::grid::parse_track_list(p)?),
        P::GridAutoColumns | P::GridAutoRows => V::TrackSizes(crate::grid::parse_track_sizes(p)?),
        P::GridTemplateAreas => {
            if p.keyword("none") {
                V::GridAreas(None)
            } else {
                let mut rows = Vec::new();
                while let Some(Token::String(s)) = p.peek() {
                    rows.push(s.clone());
                    p.next();
                }
                V::GridAreas(Some(crate::grid::parse_areas(&rows)?))
            }
        }
        P::GridAutoFlow => V::AutoFlow(crate::grid::parse_auto_flow(p)?),
        P::GridRowStart | P::GridRowEnd | P::GridColumnStart | P::GridColumnEnd => V::GridLine(crate::grid::parse_grid_line(p)?),
        P::JustifyItems | P::JustifySelf => {
            let a = justify_alignment(p)?;
            if a == ItemAlignment::Auto && id == P::JustifyItems {
                return None;
            }
            V::ItemAlignment(a)
        }
        P::Fill | P::Stroke => V::SvgPaint(if p.keyword("none") {
            SvgPaint::None
        } else if matches!(p.peek(), Some(Token::Function(f)) if f.eq_ignore_ascii_case("url")) {
            p.next();
            // `url("#id")` or unquoted `url(#id)` (a hash token).
            let url = match Parser::new(p.function_args()).next()? {
                Token::String(s) => s.clone(),
                Token::Hash { value, .. } => format!("#{value}"),
                _ => return None,
            };
            SvgPaint::Url(url, if p.keyword("none") { None } else { p.try_parse(parse_color) })
        } else {
            SvgPaint::Color(parse_color(p)?)
        }),
        P::StrokeWidth => V::LengthPercentage(non_negative_lp(p).or_else(|| {
            // A bare number is user units (px).
            p.try_parse(|p| match p.next()? {
                Token::Number { value, .. } if *value >= 0.0 => Some(LengthPercentage::Length(Length::Px(*value))),
                _ => None,
            })
        })?),
        P::ContainerType => V::ContainerType(container_type(&p.ident()?)?),
        P::ContainerName => V::ContainerName(container_names(p)?),
        P::ColumnWidth => V::ColumnWidth(if p.keyword("auto") { None } else { Some(parse_length(p)?) }),
        P::ColumnCount => V::ColumnCount(if p.keyword("auto") { None } else { Some(column_count(p)?) }),
        P::ColumnRule => {
            let (mut width, mut style, mut color) = (None, None, None);
            while !p.is_exhausted() {
                if width.is_none()
                    && let Some(w) = p.try_parse(border_width)
                {
                    width = Some(w);
                } else if style.is_none()
                    && let Some(s) = p.try_parse(border_style)
                {
                    style = Some(s);
                } else if color.is_none()
                    && let Some(c) = parse_color(p)
                {
                    color = Some(c);
                } else {
                    return None;
                }
            }
            V::ColumnRule(width.unwrap_or(Length::Px(3.0)), style.unwrap_or(BorderStyle::None), color.unwrap_or(Color::CurrentColor))
        }
        P::ColumnRuleWidth => V::Length(border_width(p)?),
        P::ColumnRuleStyle => V::BorderStyle(border_style(p)?),
        P::ColumnRuleColor => V::Color(parse_color(p)?),
        P::Orphans | P::Widows => match p.next()? {
            #[allow(clippy::cast_possible_truncation)]
            Token::Number { value, is_integer: true } if *value >= 1.0 => V::Integer(*value as i32),
            _ => return None,
        },
        P::ColumnSpan => V::ColumnFill(match p.ident()?.as_str() {
            "all" => true,
            "none" => false,
            _ => return None,
        }),
        // As a flag: whether a column break is forced.
        P::BreakBefore | P::BreakAfter => V::ColumnFill(match p.ident()?.as_str() {
            "column" | "always" => true,
            "auto" | "avoid" | "avoid-page" | "avoid-column" | "avoid-region" | "page" | "left" | "right" | "recto" | "verso" | "all"
            | "region" => false,
            _ => return None,
        }),
        // `none` or an integer of at least 1 (Chrome rejects 0, negative
        // and fractional values).
        P::WebkitLineClamp => {
            if p.keyword("none") {
                V::ColumnCount(None)
            } else {
                match p.next()? {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    Token::Number { value, is_integer: true } if *value >= 1.0 => V::ColumnCount(Some(value.min(1e9) as u32)),
                    _ => return None,
                }
            }
        }
        // Kept as their canonical keyword.
        P::WebkitBoxOrient => V::Names(vec![
            match keyword_of(p, &["horizontal", "vertical", "inline-axis", "block-axis"])?.as_str() {
                "horizontal" | "inline-axis" => "horizontal",
                _ => "vertical",
            }
            .to_owned(),
        ]),
        P::WebkitBoxDirection => V::Names(vec![keyword_of(p, &["normal", "reverse"])?]),
        P::WebkitBoxPack => V::Names(vec![keyword_of(p, &["start", "end", "center", "justify"])?]),
        P::WebkitBoxAlign => V::Names(vec![keyword_of(p, &["stretch", "start", "end", "center", "baseline"])?]),
        P::WebkitBoxFlex => V::Number(non_negative_number(p)?),
        P::WebkitBoxOrdinalGroup => match p.next()? {
            #[allow(clippy::cast_possible_truncation)]
            Token::Number { value, is_integer: true } if *value >= 1.0 => V::Integer(value.min(1e9) as i32),
            _ => return None,
        },
        // `normal` is zero.
        P::WordSpacing | P::LetterSpacing => {
            if p.keyword("normal") {
                V::LengthPercentage(LengthPercentage::Length(Length::ZERO))
            } else {
                match parse_length_percentage(p)? {
                    l @ LengthPercentage::Length(_) => V::LengthPercentage(l),
                    _ => return None,
                }
            }
        }
        // As a flag: whether the contents are skipped.
        P::ContentVisibility => V::ColumnFill(match p.ident()?.as_str() {
            "hidden" => true,
            "visible" | "auto" => false,
            _ => return None,
        }),
        // As a flag: small capitals or not. The other values of
        // `font-variant` are accepted and change nothing.
        P::FontVariantCaps => {
            let mut small = false;
            while !p.is_exhausted() {
                small |= matches!(p.ident()?.as_str(), "small-caps" | "all-small-caps");
            }
            V::ColumnFill(small)
        }
        // As a flag: whether a break inside is avoided.
        P::BreakInside => V::ColumnFill(match p.ident()?.as_str() {
            "auto" => false,
            "avoid" | "avoid-page" | "avoid-column" | "avoid-region" => true,
            _ => return None,
        }),
        P::ColumnFill => V::ColumnFill(match p.ident()?.as_str() {
            "auto" => false,
            "balance" | "balance-all" => true,
            _ => return None,
        }),
        P::CounterReset | P::CounterIncrement | P::CounterSet => {
            if p.keyword("none") {
                return Some(V::Counters(Vec::new()));
            }
            // What a name alone stands for: reset and set to 0, increment by 1.
            let default = i32::from(id == P::CounterIncrement);
            let mut list = Vec::new();
            while let Some(name) = p.ident() {
                if matches!(name.to_ascii_lowercase().as_str(), "none" | "initial" | "inherit" | "unset") {
                    return None;
                }
                let value = p.try_parse(|p| match p.next()? {
                    #[allow(clippy::cast_possible_truncation)]
                    Token::Number { value, is_integer: true } => Some(*value as i32),
                    _ => None,
                });
                list.push((name, value.unwrap_or(default)));
            }
            if list.is_empty() {
                return None;
            }
            V::Counters(list)
        }
        P::AspectRatio => {
            let mut auto = p.keyword("auto");
            let ratio = p.try_parse(|p| {
                let w = crate::values::parse_number(p).filter(|v| *v >= 0.0)?;
                let h = if p.try_parse(|p| matches!(p.next()?, Token::Delim('/')).then_some(())).is_some() {
                    crate::values::parse_number(p).filter(|v| *v >= 0.0)?
                } else {
                    1.0
                };
                Some((w, h))
            });
            if !auto {
                auto = p.keyword("auto");
            }
            match ratio {
                // A degenerate ratio behaves as `auto` (§5.1).
                Some((w, h)) => V::AspectRatio(auto, (w > 0.0 && h > 0.0 && (w / h).is_finite()).then(|| w / h)),
                None if auto => V::AspectRatio(true, None),
                None => return None,
            }
        }
        P::CaptionSide => V::CaptionBottom(match p.ident()?.as_str() {
            "top" | "block-start" => false,
            "bottom" | "block-end" => true,
            _ => return None,
        }),
        P::ClipPath => {
            if p.keyword("none") {
                V::ClipInset(None)
            } else {
                // `inset(<length-percentage>{1,4} [round …]?)`; the other
                // shapes are not supported (the declaration is dropped).
                let Token::Function(name) = p.next()? else { return None };
                if !name.eq_ignore_ascii_case("inset") {
                    return None;
                }
                let mut args = crate::values::Parser::new(p.function_args());
                let mut given = Vec::new();
                loop {
                    args.skip_ws();
                    if args.is_exhausted() || args.keyword("round") || given.len() == 4 {
                        break;
                    }
                    given.push(crate::values::parse_length_percentage(&mut args)?);
                }
                let side = |i: usize| -> Option<LengthPercentage> {
                    // As margins: top, right (= top), bottom (= top), left (= right).
                    given.get(i).or_else(|| given.get(if i == 3 { 1 } else { 0 })).or_else(|| given.first()).cloned()
                };
                V::ClipInset(Some([side(0)?, side(1)?, side(2)?, side(3)?]))
            }
        }
        P::Clip => {
            if p.keyword("auto") {
                V::ClipRect(None)
            } else {
                let Token::Function(name) = p.next()? else { return None };
                if !name.eq_ignore_ascii_case("rect") {
                    return None;
                }
                // `rect(t, r, b, l)`, or space-separated (CSS 2 allows both).
                let mut args = crate::values::Parser::new(p.function_args());
                let mut sides: [Option<Length>; 4] = [None, None, None, None];
                for (i, side) in sides.iter_mut().enumerate() {
                    if i > 0 {
                        args.skip_ws();
                        if matches!(args.peek(), Some(Token::Comma)) {
                            args.next();
                        }
                    }
                    args.skip_ws();
                    *side = if args.keyword("auto") { None } else { Some(crate::values::parse_length(&mut args)?) };
                }
                if !args.is_exhausted() {
                    return None;
                }
                V::ClipRect(Some(sides))
            }
        }
        P::ZIndex => {
            if p.keyword("auto") {
                V::ZIndex(None)
            } else {
                match p.next()? {
                    Token::Number { value, is_integer: true } =>
                    {
                        #[allow(clippy::cast_possible_truncation)]
                        V::ZIndex(Some(*value as i32))
                    }
                    _ => return None,
                }
            }
        }
        P::Width | P::Height | P::MinWidth | P::MinHeight => {
            if let Some(k) = size_keyword(p) {
                return Some(V::SizeKeyword(k));
            }
            let v = parse_length_percentage_auto(p)?;
            if let LengthPercentageAuto::LengthPercentage(lp) = &v
                && lp_is_negative(lp)
            {
                return None;
            }
            V::LengthPercentageAuto(v)
        }
        P::MaxWidth | P::MaxHeight => {
            if let Some(k) = size_keyword(p) {
                V::SizeKeyword(k)
            } else if p.keyword("none") {
                V::LengthPercentageAuto(LengthPercentageAuto::Auto)
            } else {
                V::LengthPercentageAuto(LengthPercentageAuto::LengthPercentage(non_negative_lp(p)?))
            }
        }
        P::Padding(_) => V::LengthPercentage(non_negative_lp(p)?),
        P::BorderWidth(_) => V::Length(border_width(p)?),
        P::BorderStyle(_) => V::BorderStyle(border_style(p)?),
        P::BoxShadow => V::BoxShadow(if p.keyword("none") { Vec::new() } else { comma_list(p, shadow)? }),
        P::ObjectPosition => V::ObjectPosition(crate::background::object_position(p)?),
        P::ObjectFit => V::ObjectFit(match p.ident()?.as_str() {
            "fill" => 0,
            "contain" => 1,
            "cover" => 2,
            "none" => 3,
            "scale-down" => 4,
            _ => return None,
        }),
        P::OverflowAnchor => V::OverflowAnchor(match p.ident()?.as_str() {
            "auto" => false,
            "none" => true,
            _ => return None,
        }),
        P::BoxSizing => V::BoxSizing(match p.ident()?.as_str() {
            "content-box" => BoxSizing::ContentBox,
            "border-box" => BoxSizing::BorderBox,
            _ => return None,
        }),
        P::FontFamily => V::FontFamily(font_family_list(p)?),
        P::FontSize => V::FontSize(font_size(p)?),
        P::FontWeight => V::FontWeight(font_weight(p)?),
        P::FontStyle => V::FontStyle(font_style(p)?),
        P::LineHeight => V::LineHeight(line_height(p)?),
        P::TextAlign => V::TextAlign(match p.ident()?.as_str() {
            "start" => TextAlign::Start,
            "end" => TextAlign::End,
            "left" => TextAlign::Left,
            "right" => TextAlign::Right,
            "center" => TextAlign::Center,
            "-webkit-left" => TextAlign::WebkitLeft,
            "-webkit-right" => TextAlign::WebkitRight,
            "-webkit-center" => TextAlign::WebkitCenter,
            "justify" => TextAlign::Justify,
            _ => return None,
        }),
        P::TextDecorationLine => V::TextDecorationLine(text_decoration_line(p)?),
        P::Content => V::Content(content(p)?),
        P::TextTransform => V::TextTransform(match p.ident()?.as_str() {
            "none" => TextTransform::None,
            "uppercase" => TextTransform::Uppercase,
            "lowercase" => TextTransform::Lowercase,
            "capitalize" => TextTransform::Capitalize,
            _ => return None,
        }),
        P::WhiteSpace => V::WhiteSpace(match p.ident()?.as_str() {
            "normal" => WhiteSpace::Normal,
            "pre" => WhiteSpace::Pre,
            "nowrap" => WhiteSpace::Nowrap,
            "pre-wrap" => WhiteSpace::PreWrap,
            "pre-line" => WhiteSpace::PreLine,
            "break-spaces" => WhiteSpace::BreakSpaces,
            _ => return None,
        }),
        P::OverflowWrap => V::OverflowWrap(match p.ident()?.as_str() {
            "normal" => OverflowWrap::Normal,
            "break-word" => OverflowWrap::BreakWord,
            "anywhere" => OverflowWrap::Anywhere,
            _ => return None,
        }),
        P::ListStyleType => V::ListStyleType(list_style_type(p)?),
        P::Visibility => V::Visibility(match p.ident()?.as_str() {
            "visible" => Visibility::Visible,
            "hidden" => Visibility::Hidden,
            "collapse" => Visibility::Collapse,
            _ => return None,
        }),
        P::BackgroundImage | P::MaskImage => V::BackgroundImages(crate::background::images(p)?),
        P::BackgroundSize | P::MaskSize => V::BackgroundSizes(crate::background::sizes(p)?),
        P::BackgroundPosition | P::MaskPosition => V::BackgroundPositions(crate::background::positions(p)?),
        P::BackgroundRepeat | P::MaskRepeat => V::BackgroundRepeats(crate::background::repeats(p)?),
        P::BackgroundClip => V::BackgroundBoxes(crate::background::clip_boxes(p)?),
        P::BackgroundOrigin => V::BackgroundBoxes(crate::background::boxes(p)?),
        P::PointerEvents => V::PointerEvents(match p.ident()?.as_str() {
            "none" => PointerEvents::None,
            "auto" | "visiblepainted" | "visiblefill" | "visiblestroke" | "visible" | "painted" | "fill" | "stroke" | "all"
            | "bounding-box" => PointerEvents::Auto,
            _ => return None,
        }),
    })
}

fn lp_is_negative(lp: &LengthPercentage) -> bool {
    match lp {
        LengthPercentage::Length(l) => l.is_negative(),
        LengthPercentage::Percent(v) => *v < 0.0,
        LengthPercentage::Calc(_) => false,
    }
}

fn non_negative_lp(p: &mut Parser<'_>) -> Option<LengthPercentage> {
    p.try_parse(|p| parse_length_percentage(p).filter(|lp| !lp_is_negative(lp)))
}

fn flex_direction(kw: &str) -> Option<FlexDirection> {
    Some(match kw {
        "row" => FlexDirection::Row,
        "row-reverse" => FlexDirection::RowReverse,
        "column" => FlexDirection::Column,
        "column-reverse" => FlexDirection::ColumnReverse,
        _ => return None,
    })
}

fn flex_wrap(kw: &str) -> Option<FlexWrap> {
    Some(match kw {
        "nowrap" => FlexWrap::NoWrap,
        "wrap" => FlexWrap::Wrap,
        "wrap-reverse" => FlexWrap::WrapReverse,
        _ => return None,
    })
}

fn non_negative_number(p: &mut Parser<'_>) -> Option<f32> {
    p.try_parse(|p| match p.next()? {
        Token::Number { value, .. } if *value >= 0.0 => Some(*value),
        _ => None,
    })
}

/// `normal | <content-distribution> | [<overflow-position>]? <content-position>`.
fn content_alignment(p: &mut Parser<'_>) -> Option<ContentAlignment> {
    let mut kw = p.ident()?;
    if kw == "safe" || kw == "unsafe" {
        kw = p.ident()?;
    }
    Some(match kw.as_str() {
        "normal" => ContentAlignment::Normal,
        "flex-start" | "start" | "left" | "self-start" => ContentAlignment::FlexStart,
        "flex-end" | "end" | "right" | "self-end" => ContentAlignment::FlexEnd,
        "center" => ContentAlignment::Center,
        "space-between" => ContentAlignment::SpaceBetween,
        "space-around" => ContentAlignment::SpaceAround,
        "space-evenly" => ContentAlignment::SpaceEvenly,
        "stretch" => ContentAlignment::Stretch,
        _ => return None,
    })
}

fn item_alignment(p: &mut Parser<'_>) -> Option<ItemAlignment> {
    let mut kw = p.ident()?;
    if kw == "safe" || kw == "unsafe" || kw == "first" {
        kw = p.ident()?;
    }
    Some(match kw.as_str() {
        "auto" => ItemAlignment::Auto,
        "normal" => ItemAlignment::Normal,
        "stretch" => ItemAlignment::Stretch,
        "flex-start" | "start" | "self-start" => ItemAlignment::FlexStart,
        "flex-end" | "end" | "self-end" => ItemAlignment::FlexEnd,
        "center" => ItemAlignment::Center,
        "baseline" => ItemAlignment::Baseline,
        _ => return None,
    })
}

/// `normal | <length-percentage [0,∞]>` (`normal` = 0 in flex layout).
/// A whole `column-count`.
fn column_count(p: &mut Parser<'_>) -> Option<u32> {
    match p.next()? {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Token::Number { value, is_integer: true } if *value >= 1.0 => Some(*value as u32),
        _ => None,
    }
}

fn gap_value(p: &mut Parser<'_>) -> Option<PropertyValue> {
    if p.keyword("normal") {
        return Some(PropertyValue::GapNormal);
    }
    non_negative_lp(p).map(PropertyValue::LengthPercentage)
}

/// `<angle>` in radians (a unitless 0 is accepted, as browsers do).
pub(crate) fn angle(p: &mut Parser<'_>) -> Option<f32> {
    p.try_parse(|p| match p.next()? {
        Token::Dimension { value, unit } => Some(match unit.as_str() {
            "deg" => value.to_radians(),
            "rad" => *value,
            "grad" => value * std::f32::consts::PI / 200.0,
            "turn" => value * std::f32::consts::TAU,
            _ => return None,
        }),
        Token::Number { value, .. } if *value == 0.0 => Some(0.0),
        _ => None,
    })
}

fn number(p: &mut Parser<'_>) -> Option<f32> {
    p.try_parse(|p| match p.next()? {
        Token::Number { value, .. } => Some(*value),
        Token::Percentage(v) => Some(v / 100.0),
        _ => None,
    })
}

/// `min-content`, `max-content` or `fit-content` (also `-webkit-`), when
/// that is the next token.
fn size_keyword(p: &mut Parser<'_>) -> Option<SizeKeyword> {
    p.try_parse(|p| match p.ident()?.as_str() {
        "min-content" | "-webkit-min-content" => Some(SizeKeyword::MinContent),
        "max-content" | "-webkit-max-content" => Some(SizeKeyword::MaxContent),
        "fit-content" | "-webkit-fit-content" => Some(SizeKeyword::FitContent),
        "stretch" | "-webkit-fill-available" => Some(SizeKeyword::Stretch),
        _ => None,
    })
}

/// Comma-separated arguments of a function, each parsed by `item`.
fn comma_args<T>(args: &[Token], mut item: impl FnMut(&mut Parser<'_>) -> Option<T>) -> Option<Vec<T>> {
    let mut p = Parser::new(args);
    let mut out = vec![item(&mut p)?];
    while !p.is_exhausted() {
        match p.next()? {
            Token::Comma => out.push(item(&mut p)?),
            _ => return None,
        }
    }
    Some(out)
}

/// `<transform-list>` (CSS Transforms 1 §12, Transforms 2 §12): each
/// function with exactly the arguments it takes, so a list with one bad
/// function is invalid as a whole.
fn transform_list(p: &mut Parser<'_>) -> Option<Vec<TransformFunction>> {
    use TransformFunction as F;
    let zero = LengthPercentage::Length(Length::Px(0.0));
    let length = |p: &mut Parser<'_>| crate::values::parse_length(p).map(LengthPercentage::Length);
    let plain = |p: &mut Parser<'_>| {
        p.try_parse(|p| match p.next()? {
            Token::Number { value, .. } => Some(*value),
            _ => None,
        })
    };
    let mut out = Vec::new();
    while !p.is_exhausted() {
        let Token::Function(name) = p.next()? else { return None };
        let args = p.function_args();
        let f = match name.to_ascii_lowercase().as_str() {
            "matrix" => F::Matrix(comma_args(args, plain)?.try_into().ok()?),
            "matrix3d" => F::Matrix3d(comma_args(args, plain)?.try_into().ok()?),
            "translate" => match comma_args(args, parse_length_percentage)?.as_slice() {
                [x] => F::Translate(x.clone(), zero.clone()),
                [x, y] => F::Translate(x.clone(), y.clone()),
                _ => return None,
            },
            "translate3d" => {
                let mut q = Parser::new(args);
                let x = parse_length_percentage(&mut q)?;
                let _ = q.next().filter(|t| **t == Token::Comma)?;
                let y = parse_length_percentage(&mut q)?;
                let _ = q.next().filter(|t| **t == Token::Comma)?;
                let z = length(&mut q)?;
                if !q.is_exhausted() {
                    return None;
                }
                F::Translate3d(x, y, z)
            }
            "translatex" => F::Translate(one(args, parse_length_percentage)?, zero.clone()),
            "translatey" => F::Translate(zero.clone(), one(args, parse_length_percentage)?),
            "translatez" => F::Translate3d(zero.clone(), zero.clone(), one(args, length)?),
            "scale" => match comma_args(args, number)?.as_slice() {
                [x] => F::Scale(*x, *x),
                [x, y] => F::Scale(*x, *y),
                _ => return None,
            },
            "scale3d" => match comma_args(args, number)?.as_slice() {
                [x, y, z] => F::Scale3d(*x, *y, *z),
                _ => return None,
            },
            "scalex" => F::Scale(one(args, number)?, 1.0),
            "scaley" => F::Scale(1.0, one(args, number)?),
            "scalez" => F::Scale3d(1.0, 1.0, one(args, number)?),
            "rotate" | "rotatez" => F::Rotate(one(args, angle)?),
            "rotatex" => F::Rotate3d(1.0, 0.0, 0.0, one(args, angle)?),
            "rotatey" => F::Rotate3d(0.0, 1.0, 0.0, one(args, angle)?),
            "rotate3d" => {
                let mut q = Parser::new(args);
                let mut v = [0.0; 3];
                for c in &mut v {
                    *c = plain(&mut q)?;
                    let _ = q.next().filter(|t| **t == Token::Comma)?;
                }
                let a = angle(&mut q)?;
                if !q.is_exhausted() {
                    return None;
                }
                F::Rotate3d(v[0], v[1], v[2], a)
            }
            "perspective" => {
                let mut q = Parser::new(args);
                if q.keyword("none") && q.is_exhausted() {
                    F::Perspective(None)
                } else {
                    let d = one(args, length)?;
                    if matches!(d, LengthPercentage::Length(Length::Px(v)) if v < 0.0) {
                        return None;
                    }
                    F::Perspective(Some(d))
                }
            }
            "skew" => match comma_args(args, angle)?.as_slice() {
                [x] => F::Skew(*x, 0.0),
                [x, y] => F::Skew(*x, *y),
                _ => return None,
            },
            "skewx" => F::Skew(one(args, angle)?, 0.0),
            "skewy" => F::Skew(0.0, one(args, angle)?),
            _ => return None,
        };
        out.push(f);
    }
    (!out.is_empty()).then_some(out)
}

/// The one argument of a function, parsed by `item`.
fn one<T>(args: &[Token], item: impl FnMut(&mut Parser<'_>) -> Option<T>) -> Option<T> {
    let mut v = comma_args(args, item)?;
    (v.len() == 1).then(|| v.remove(0))
}

/// `transform-origin: <x> <y>?` with keywords (the z component is ignored).
fn transform_origin(p: &mut Parser<'_>) -> Option<PropertyValue> {
    let pct = LengthPercentage::Percent;
    let mut x = None;
    let mut y = None;
    for _ in 0..3 {
        if p.is_exhausted() {
            break;
        }
        if let Some(kw) = p.ident() {
            match kw.as_str() {
                "left" => x = Some(pct(0.0)),
                "right" => x = Some(pct(100.0)),
                "top" => y = Some(pct(0.0)),
                "bottom" => y = Some(pct(100.0)),
                "center" => {
                    if x.is_none() {
                        x = Some(pct(50.0));
                    } else {
                        y = Some(pct(50.0));
                    }
                }
                _ => return None,
            }
        } else {
            let v = parse_length_percentage(p)?;
            if x.is_none() {
                x = Some(v);
            } else if y.is_none() {
                y = Some(v);
            } // else: the z length, ignored
        }
    }
    Some(PropertyValue::Pair(x.unwrap_or(pct(50.0)), y.unwrap_or(pct(50.0))))
}

/// `border-radius: <lp>{1,4} [ / <lp>{1,4} ]?`.
fn border_radius_shorthand(p: &mut Parser<'_>) -> Parsed {
    let expand = |v: &[LengthPercentage]| -> Option<[LengthPercentage; 4]> {
        let idx: [usize; 4] = match v.len() {
            1 => [0, 0, 0, 0],
            2 => [0, 1, 0, 1],
            3 => [0, 1, 2, 1],
            4 => [0, 1, 2, 3],
            _ => return None,
        };
        Some(idx.map(|i| v[i].clone()))
    };
    let mut h = Vec::new();
    while h.len() < 4
        && let Some(v) = p.try_parse(non_negative_lp)
    {
        h.push(v);
    }
    let h = expand(&h)?;
    let v = if p.try_parse(|p| matches!(p.next()?, Token::Delim('/')).then_some(())).is_some() {
        let mut v = Vec::new();
        while v.len() < 4
            && let Some(x) = p.try_parse(non_negative_lp)
        {
            v.push(x);
        }
        expand(&v)?
    } else {
        h.clone()
    };
    Some((0..4u8).map(|i| (PropertyId::BorderRadius(i), PropertyValue::Pair(h[i as usize].clone(), v[i as usize].clone()))).collect())
}

/// `flex: none | [<grow> <shrink>?] || <basis>` (CSS Flexbox §7.2).
fn flex_shorthand(p: &mut Parser<'_>) -> Parsed {
    use PropertyId as P;
    use PropertyValue as V;
    let lpa = |v: LengthPercentageAuto| V::LengthPercentageAuto(v);
    let triple = |g: f32, s: f32, b: LengthPercentageAuto| {
        Some(vec![(P::FlexGrow, V::Number(g)), (P::FlexShrink, V::Number(s)), (P::FlexBasis, lpa(b))])
    };
    if p.keyword("none") {
        return triple(0.0, 0.0, LengthPercentageAuto::Auto);
    }
    let (mut grow, mut shrink, mut basis) = (None, None, None);
    while !p.is_exhausted() {
        if grow.is_none()
            && let Some(g) = non_negative_number(p)
        {
            grow = Some(g);
            shrink = p.try_parse(non_negative_number);
        } else if basis.is_none() {
            basis = Some(if p.keyword("content") { LengthPercentageAuto::Auto } else { parse_length_percentage_auto(p)? });
        } else {
            return None;
        }
    }
    if grow.is_none() && basis.is_none() {
        return None;
    }
    // Omitted basis with a number is 0% (§7.2); `flex: auto` = 1 1 auto.
    let basis = basis.unwrap_or(LengthPercentageAuto::LengthPercentage(LengthPercentage::Percent(0.0)));
    triple(grow.unwrap_or(1.0), shrink.unwrap_or(1.0), basis)
}

/// Expands the 1–4 value `top right bottom left` pattern.
/// `margin-inline: <start> <end>?` and the like: one value for both
/// sides or one per side, with the value grammar of the physical
/// property `base`.
fn logical_two_sides(base: &str, pair: [Side; 2], p: &mut Parser<'_>) -> Parsed {
    use PropertyId as P;
    use PropertyValue as V;
    if base == "border" {
        // `border-inline: <width> || <style> || <color>`, the same on both sides.
        let mut v = border_side(&mut p.clone(), pair[0])?;
        v.extend(border_side(p, pair[1])?);
        return Some(v);
    }
    type Item = fn(&mut Parser<'_>) -> Option<PropertyValue>;
    let (id, item): (fn(Side) -> PropertyId, Item) = match base {
        "margin" => (P::Margin, |p| parse_length_percentage_auto(p).map(V::LengthPercentageAuto)),
        "inset" => (P::Inset, |p| parse_length_percentage_auto(p).map(V::LengthPercentageAuto)),
        "padding" => (P::Padding, |p| non_negative_lp(p).map(V::LengthPercentage)),
        "border-width" => (P::BorderWidth, |p| border_width(p).map(V::Length)),
        "border-style" => (P::BorderStyle, |p| border_style(p).map(V::BorderStyle)),
        "border-color" => (P::BorderColor, |p| parse_color(p).map(V::Color)),
        _ => return None,
    };
    let a = p.try_parse(item)?;
    let b = if p.is_exhausted() { a.clone() } else { p.try_parse(item)? };
    Some(vec![(id(pair[0]), a), (id(pair[1]), b)])
}

fn side_matches(id: &PropertyId, side: Side) -> bool {
    matches!(id, PropertyId::Margin(s) | PropertyId::Padding(s) | PropertyId::Inset(s) | PropertyId::BorderWidth(s) | PropertyId::BorderStyle(s) | PropertyId::BorderColor(s) if *s == side)
}

fn four_sides(p: &mut Parser<'_>, id: fn(Side) -> PropertyId, mut item: impl FnMut(&mut Parser<'_>) -> Option<PropertyValue>) -> Parsed {
    let mut vals = Vec::new();
    while vals.len() < 4 && !p.is_exhausted() {
        vals.push(p.try_parse(&mut item)?);
    }
    let [t, r, b, l] = match vals.len() {
        1 => [0, 0, 0, 0],
        2 => [0, 1, 0, 1],
        3 => [0, 1, 2, 1],
        4 => [0, 1, 2, 3],
        _ => return None,
    };
    Some(
        [(Side::Top, t), (Side::Right, r), (Side::Bottom, b), (Side::Left, l)].into_iter().map(|(s, i)| (id(s), vals[i].clone())).collect(),
    )
}

/// `border-top: <width> || <style> || <color>`; omitted parts reset to initial.
fn border_side(p: &mut Parser<'_>, side: Side) -> Parsed {
    let (mut width, mut style, mut color) = (None, None, None);
    while !p.is_exhausted() {
        if width.is_none()
            && let Some(w) = p.try_parse(border_width)
        {
            width = Some(w);
        } else if style.is_none()
            && let Some(s) = p.try_parse(border_style)
        {
            style = Some(s);
        } else if color.is_none()
            && let Some(c) = parse_color(p)
        {
            color = Some(c);
        } else {
            return None;
        }
    }
    if width.is_none() && style.is_none() && color.is_none() {
        return None;
    }
    Some(vec![
        (PropertyId::BorderWidth(side), PropertyValue::Length(width.unwrap_or(Length::Px(3.0)))),
        (PropertyId::BorderStyle(side), PropertyValue::BorderStyle(style.unwrap_or(BorderStyle::None))),
        (PropertyId::BorderColor(side), PropertyValue::Color(color.unwrap_or(Color::CurrentColor))),
    ])
}

/// `background`: colour and, per layer, image, boxes, position, size and
/// repeat (`background-attachment` is accepted and ignored).
fn background(p: &mut Parser<'_>) -> Parsed {
    use crate::background::BgBox;
    let (layers, color) = crate::background::shorthand(p)?;
    Some(vec![
        (PropertyId::BackgroundColor, PropertyValue::Color(color.unwrap_or(Color::Rgba(crate::values::Rgba::TRANSPARENT)))),
        (PropertyId::BackgroundImage, PropertyValue::BackgroundImages(layers.iter().map(|l| l.image.clone()).collect())),
        (PropertyId::BackgroundClip, PropertyValue::BackgroundBoxes(layers.iter().map(|l| l.clip).collect::<Vec<BgBox>>())),
        (PropertyId::BackgroundOrigin, PropertyValue::BackgroundBoxes(layers.iter().map(|l| l.origin).collect())),
        (PropertyId::BackgroundSize, PropertyValue::BackgroundSizes(layers.iter().map(|l| l.size.clone()).collect())),
        (PropertyId::BackgroundPosition, PropertyValue::BackgroundPositions(layers.iter().map(|l| l.position.clone()).collect())),
        (PropertyId::BackgroundRepeat, PropertyValue::BackgroundRepeats(layers.iter().map(|l| l.repeat).collect())),
    ])
}

/// `mask` / `-webkit-mask`: image, position, size and repeat per layer.
fn mask_shorthand(p: &mut Parser<'_>) -> Parsed {
    let layers = crate::background::mask_shorthand(p)?;
    Some(vec![
        (PropertyId::MaskImage, PropertyValue::BackgroundImages(layers.iter().map(|l| l.image.clone()).collect())),
        (PropertyId::MaskSize, PropertyValue::BackgroundSizes(layers.iter().map(|l| l.size.clone()).collect())),
        (PropertyId::MaskPosition, PropertyValue::BackgroundPositions(layers.iter().map(|l| l.position.clone()).collect())),
        (PropertyId::MaskRepeat, PropertyValue::BackgroundRepeats(layers.iter().map(|l| l.repeat).collect())),
    ])
}

/// `font: [style || weight]? size[/line-height]? family`.
fn font_shorthand(p: &mut Parser<'_>) -> Parsed {
    use PropertyId as P;
    use PropertyValue as V;
    let (mut style, mut weight) = (FontStyle::Normal, FontWeight::Absolute(400));
    let mut small_caps = false;
    for _ in 0..4 {
        if p.keyword("normal") {
            continue;
        }
        if p.keyword("small-caps") {
            small_caps = true;
            continue;
        }
        if let Some(s) = p.try_parse(font_style) {
            style = s;
        } else if let Some(w) = p.try_parse(font_weight) {
            weight = w;
        } else {
            break;
        }
    }
    let size = font_size(p)?;
    let mut lh = LineHeight::Normal;
    if let Some(Token::Delim('/')) = p.peek() {
        p.next();
        lh = line_height(p)?;
    }
    let family = font_family_list(p)?;
    Some(vec![
        (P::FontStyle, V::FontStyle(style)),
        (P::FontWeight, V::FontWeight(weight)),
        (P::FontSize, V::FontSize(size)),
        (P::LineHeight, V::LineHeight(lh)),
        (P::FontFamily, V::FontFamily(family)),
        (P::FontVariantCaps, V::ColumnFill(small_caps)),
    ])
}

fn display(p: &mut Parser<'_>) -> Option<Display> {
    let first = p.ident()?;
    // Two-value syntax (`block flow`, `inline flow-root`) — map common pairs.
    let second = p.ident();
    Some(match (first.as_str(), second.as_deref()) {
        ("none", None) => Display::None,
        ("block", None | Some("flow")) | ("flow", None) => Display::Block,
        ("inline", None | Some("flow")) => Display::Inline,
        ("inline-block", None) | ("inline", Some("flow-root")) => Display::InlineBlock,
        ("list-item", None) | ("block", Some("list-item")) => Display::ListItem,
        ("flex" | "-webkit-flex", None) | ("block", Some("flex")) => Display::Flex,
        ("-webkit-box", None) => Display::WebkitBox,
        ("-webkit-inline-box", None) => Display::WebkitInlineBox,
        ("inline-flex" | "-webkit-inline-flex", None) | ("inline", Some("flex")) => Display::InlineFlex,
        ("grid", None) => Display::Grid,
        ("inline-grid", None) => Display::InlineGrid,
        ("flow-root", None) | ("block", Some("flow-root")) => Display::FlowRoot,
        ("table", None) => Display::Table,
        ("inline-table", None) => Display::InlineTable,
        ("table-row-group", None) => Display::TableRowGroup,
        ("table-header-group", None) => Display::TableHeaderGroup,
        ("table-footer-group", None) => Display::TableFooterGroup,
        ("table-row", None) => Display::TableRow,
        ("table-cell", None) => Display::TableCell,
        ("table-column-group", None) => Display::TableColumnGroup,
        ("table-column", None) => Display::TableColumn,
        ("table-caption", None) => Display::TableCaption,
        ("contents", None) => Display::Contents,
        _ => return None,
    })
}

/// One `<shadow>` of `box-shadow` (CSS Backgrounds 3 §6.1): `inset`, two
/// to four lengths (the blur not negative) and a colour, in any order.
fn shadow(p: &mut Parser<'_>) -> Option<Shadow> {
    let (mut inset, mut lengths, mut color) = (false, None, None);
    loop {
        if !inset && p.keyword("inset") {
            inset = true;
        } else if lengths.is_none()
            && let Some(x) = p.try_parse(parse_length)
        {
            let y = p.try_parse(parse_length)?;
            let blur = p.try_parse(parse_length);
            if blur.as_ref().is_some_and(Length::is_negative) {
                return None;
            }
            let spread = if blur.is_some() { p.try_parse(parse_length) } else { None };
            lengths = Some((x, y, blur.unwrap_or(Length::Px(0.0)), spread.unwrap_or(Length::Px(0.0))));
        } else if color.is_none()
            && let Some(c) = p.try_parse(parse_color)
        {
            color = Some(c);
        } else {
            break;
        }
    }
    let (x, y, blur, spread) = lengths?;
    Some(Shadow { x, y, blur, spread, color: color.unwrap_or(Color::CurrentColor), inset })
}

fn border_width(p: &mut Parser<'_>) -> Option<Length> {
    match p.ident().as_deref() {
        Some("thin") => Some(Length::Px(1.0)),
        Some("medium") => Some(Length::Px(3.0)),
        Some("thick") => Some(Length::Px(5.0)),
        Some(_) => None,
        None => parse_length(p).filter(|l| !l.is_negative()),
    }
}

fn border_style(p: &mut Parser<'_>) -> Option<BorderStyle> {
    Some(match p.ident()?.as_str() {
        "none" => BorderStyle::None,
        "hidden" => BorderStyle::Hidden,
        "solid" => BorderStyle::Solid,
        "dashed" => BorderStyle::Dashed,
        "dotted" => BorderStyle::Dotted,
        "double" => BorderStyle::Double,
        "groove" => BorderStyle::Groove,
        "ridge" => BorderStyle::Ridge,
        "inset" => BorderStyle::Inset,
        "outset" => BorderStyle::Outset,
        _ => return None,
    })
}

/// `content` (CSS Generated Content 3 §1.1): `normal`, `none`, or a list
/// of strings, `attr()`, quotes, counters and images, optionally followed
/// by `/ alt-text` (ignored: it is for accessibility only).
fn content(p: &mut Parser<'_>) -> Option<Content> {
    if p.keyword("normal") {
        return Some(Content::Normal);
    }
    if p.keyword("none") {
        return Some(Content::None);
    }
    let mut items = Vec::new();
    while let Some(t) = p.peek() {
        if matches!(t, Token::Delim('/')) {
            // Alternative text: consume the rest.
            while p.next().is_some() {}
            break;
        }
        p.next();
        items.push(match t {
            Token::String(s) => ContentItem::String(s.clone()),
            Token::Ident(k) => match k.to_ascii_lowercase().as_str() {
                "open-quote" => ContentItem::OpenQuote,
                "close-quote" => ContentItem::CloseQuote,
                "no-open-quote" => ContentItem::NoOpenQuote,
                "no-close-quote" => ContentItem::NoCloseQuote,
                _ => return None,
            },
            Token::Function(f) => {
                let f = f.to_ascii_lowercase();
                let args = p.function_args();
                let first = args.iter().find_map(|a| match a {
                    Token::Ident(i) => Some(i.clone()),
                    Token::String(s) => Some(s.clone()),
                    _ => None,
                });
                match f.as_str() {
                    "attr" => ContentItem::Attr(first?.to_ascii_lowercase()),
                    "counter" | "counters" => {
                        // counter(name [, style]); counters(name, string [, style]).
                        let mut parts =
                            args.split(|t| matches!(t, Token::Comma)).map(|part| part.iter().find(|t| !matches!(t, Token::Whitespace)));
                        let Some(Some(Token::Ident(name))) = parts.next() else { return None };
                        let separator = if f == "counters" {
                            let Some(Some(Token::String(sep))) = parts.next() else { return None };
                            Some(sep.clone())
                        } else {
                            None
                        };
                        let style = match parts.next() {
                            Some(Some(Token::Ident(style))) => style.to_ascii_lowercase(),
                            Some(_) => return None,
                            None => "decimal".to_owned(),
                        };
                        ContentItem::Counter { name: name.clone(), separator, style }
                    }
                    "url" | "image-set" | "-webkit-image-set" | "linear-gradient" | "radial-gradient" => ContentItem::Image,
                    _ => return None,
                }
            }
            _ => return None,
        });
    }
    (!items.is_empty()).then_some(Content::Items(items))
}

fn font_family_list(p: &mut Parser<'_>) -> Option<Vec<FontFamily>> {
    let mut out = Vec::new();
    loop {
        let fam = match p.next()? {
            Token::String(s) => FontFamily::Named(s.clone()),
            Token::Ident(first) => {
                // Unquoted names may span several identifiers: `Times New Roman`.
                let mut words = vec![first.clone()];
                while let Some(Token::Ident(w)) = p.peek() {
                    words.push(w.clone());
                    p.next();
                }
                if words.len() == 1 {
                    match first.to_ascii_lowercase().as_str() {
                        "serif" => FontFamily::Serif,
                        "sans-serif" => FontFamily::SansSerif,
                        "monospace" => FontFamily::Monospace,
                        "cursive" => FontFamily::Cursive,
                        "fantasy" => FontFamily::Fantasy,
                        "system-ui" | "-apple-system" | "blinkmacsystemfont" => FontFamily::SystemUi,
                        _ => FontFamily::Named(first.clone()),
                    }
                } else {
                    FontFamily::Named(words.join(" "))
                }
            }
            _ => return None,
        };
        out.push(fam);
        match p.peek() {
            Some(Token::Comma) => {
                p.next();
            }
            None => return Some(out),
            _ => return None,
        }
    }
}

fn font_size(p: &mut Parser<'_>) -> Option<FontSize> {
    if let Some(kw) = p.try_parse(|p| p.ident()) {
        const KEYWORDS: [&str; 8] = ["xx-small", "x-small", "small", "medium", "large", "x-large", "xx-large", "xxx-large"];
        return match kw.as_str() {
            "smaller" => Some(FontSize::Smaller),
            "larger" => Some(FontSize::Larger),
            _ => KEYWORDS.iter().position(|k| *k == kw).and_then(|i| u8::try_from(i).ok()).map(FontSize::Keyword),
        };
    }
    non_negative_lp(p).map(FontSize::Length)
}

fn font_weight(p: &mut Parser<'_>) -> Option<FontWeight> {
    if let Some(Token::Number { value, .. }) = p.peek() {
        let v = *value;
        if (1.0..=1000.0).contains(&v) {
            p.next();
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            return Some(FontWeight::Absolute(v as u16));
        }
        return None;
    }
    Some(match p.ident()?.as_str() {
        "normal" => FontWeight::Absolute(400),
        "bold" => FontWeight::Absolute(700),
        "bolder" => FontWeight::Bolder,
        "lighter" => FontWeight::Lighter,
        _ => return None,
    })
}

fn font_style(p: &mut Parser<'_>) -> Option<FontStyle> {
    Some(match p.ident()?.as_str() {
        "normal" => FontStyle::Normal,
        "italic" => FontStyle::Italic,
        "oblique" => FontStyle::Oblique,
        _ => return None,
    })
}

fn line_height(p: &mut Parser<'_>) -> Option<LineHeight> {
    if p.keyword("normal") {
        return Some(LineHeight::Normal);
    }
    if let Some(Token::Number { value, .. }) = p.peek() {
        let v = *value;
        p.next();
        return (v >= 0.0).then_some(LineHeight::Number(v));
    }
    non_negative_lp(p).map(LineHeight::Length)
}

fn text_decoration_line(p: &mut Parser<'_>) -> Option<TextDecorationLine> {
    let mut line = TextDecorationLine::NONE;
    let mut any = false;
    while let Some(kw) = p.try_parse(|p| {
        let k = p.ident()?;
        matches!(k.as_str(), "none" | "underline" | "overline" | "line-through").then_some(k)
    }) {
        any = true;
        match kw.as_str() {
            "underline" => line.underline = true,
            "overline" => line.overline = true,
            "line-through" => line.line_through = true,
            _ => {}
        }
    }
    any.then_some(line)
}

fn list_style_type(p: &mut Parser<'_>) -> Option<ListStyleType> {
    Some(match p.ident()?.as_str() {
        "none" => ListStyleType::None,
        "disc" => ListStyleType::Disc,
        "circle" => ListStyleType::Circle,
        "square" => ListStyleType::Square,
        "decimal" => ListStyleType::Decimal,
        "lower-alpha" | "lower-latin" => ListStyleType::LowerAlpha,
        "upper-alpha" | "upper-latin" => ListStyleType::UpperAlpha,
        "lower-roman" => ListStyleType::LowerRoman,
        "upper-roman" => ListStyleType::UpperRoman,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::tokenize;
    use crate::values::Rgba;

    fn parse(name: &str, value: &str) -> Vec<(PropertyId, DeclaredValue)> {
        parse_declaration(name, &tokenize(value), false).into_iter().map(|d| (d.property, d.value)).collect()
    }

    fn val(v: PropertyValue) -> DeclaredValue {
        DeclaredValue::Value(v)
    }

    #[test]
    fn transition_properties_parse() {
        // FR-CSS-21 (CSS Transitions 1 §2).
        let v = parse("transition", "opacity .2s, transform 100ms ease-in 50ms, 1s cubic-bezier(0.1, 0.7, 1, 0.1) allow-discrete");
        let get = |id| v.iter().find(|d| d.0 == id).map(|d| d.1.clone());
        assert_eq!(
            get(PropertyId::TransitionProperty),
            Some(DeclaredValue::Value(PropertyValue::Names(vec!["opacity".into(), "transform".into(), "all".into()])))
        );
        assert_eq!(get(PropertyId::TransitionDuration), Some(DeclaredValue::Value(PropertyValue::Times(vec![0.2, 0.1, 1.0]))));
        assert_eq!(get(PropertyId::TransitionDelay), Some(DeclaredValue::Value(PropertyValue::Times(vec![0.0, 0.05, 0.0]))));
        assert_eq!(
            get(PropertyId::TransitionTimingFunction),
            Some(DeclaredValue::Value(PropertyValue::Easings(vec![
                Easing::EASE,
                Easing::CubicBezier([0.42, 0.0, 1.0, 1.0]),
                Easing::CubicBezier([0.1, 0.7, 1.0, 0.1])
            ])))
        );
        assert_eq!(parse("transition", "none").len(), 4);
        // Invalid: a negative duration, `none` in a list, two names, a bare number.
        for bad in ["opacity -1s", "none, opacity 1s", "opacity color 1s", "opacity 1"] {
            assert!(parse("transition", bad).is_empty(), "{bad}");
        }
        assert_eq!(parse("transition-duration", "1s, 20ms")[0].1, DeclaredValue::Value(PropertyValue::Times(vec![1.0, 0.02])));
        assert!(parse("transition-duration", "-1s").is_empty());
        assert_eq!(
            parse("transition-timing-function", "steps(3, start), linear")[0].1,
            DeclaredValue::Value(PropertyValue::Easings(vec![Easing::Steps(3, true), Easing::Linear]))
        );
    }

    #[test]
    fn logical_properties_map_to_physical_sides() {
        let px = |v| val(PropertyValue::LengthPercentage(LengthPercentage::Length(Length::Px(v))));
        assert_eq!(
            parse("padding-inline", "4px"),
            vec![(PropertyId::Padding(Side::Left), px(4.0)), (PropertyId::Padding(Side::Right), px(4.0))]
        );
        assert_eq!(
            parse("padding-block", "1px 2px"),
            vec![(PropertyId::Padding(Side::Top), px(1.0)), (PropertyId::Padding(Side::Bottom), px(2.0))]
        );
        assert_eq!(parse("padding-inline-start", "3px"), vec![(PropertyId::Padding(Side::Left), px(3.0))]);
        assert_eq!(parse("border-start-start-radius", "9999px"), parse("border-top-left-radius", "9999px"));
        assert_eq!(parse("border-start-end-radius", "8px"), parse("border-top-right-radius", "8px"));
        assert_eq!(parse("border-end-start-radius", "50%"), parse("border-bottom-left-radius", "50%"));
        assert_eq!(parse("border-end-end-radius", "2px 4px"), parse("border-bottom-right-radius", "2px 4px"));
        assert!(!parse("border-end-end-radius", "2px").is_empty());
        assert_eq!(parse("margin-block-end", "auto").len(), 1);
        assert_eq!(parse("inset-inline-end", "0").first().map(|d| d.0), Some(PropertyId::Inset(Side::Right)));
        assert_eq!(parse("border-block-width", "2px").len(), 2);
        assert_eq!(parse("border-inline", "1px solid red").len(), 6);
        assert_eq!(parse("inline-size", "10px").first().map(|d| d.0), parse("width", "10px").first().map(|d| d.0));
        assert!(parse("padding-inline", "1px 2px 3px").is_empty());
        // With var(), the longhands wait for substitution.
        let v = parse("padding-inline", "calc(var(--spacing) * 4)");
        let ids: Vec<PropertyId> = v.iter().map(|d| d.0).collect();
        assert!(
            ids.len() == 2 && ids.contains(&PropertyId::Padding(Side::Left)) && ids.contains(&PropertyId::Padding(Side::Right)),
            "{ids:?}"
        );
    }

    #[test]
    fn margin_shorthand_expands() {
        let px =
            |v| val(PropertyValue::LengthPercentageAuto(LengthPercentageAuto::LengthPercentage(LengthPercentage::Length(Length::Px(v)))));
        assert_eq!(
            parse("margin", "1px 2px 3px"),
            vec![
                (PropertyId::Margin(Side::Top), px(1.0)),
                (PropertyId::Margin(Side::Right), px(2.0)),
                (PropertyId::Margin(Side::Bottom), px(3.0)),
                (PropertyId::Margin(Side::Left), px(2.0)),
            ]
        );
    }

    #[test]
    fn border_shorthand_any_order() {
        let d = parse("border", "red 2px solid");
        assert_eq!(d.len(), 12);
        assert!(d.contains(&(PropertyId::BorderColor(Side::Left), val(PropertyValue::Color(Color::Rgba(Rgba::rgb(255, 0, 0)))))));
        assert!(d.contains(&(PropertyId::BorderWidth(Side::Bottom), val(PropertyValue::Length(Length::Px(2.0))))));
    }

    #[test]
    fn font_shorthand() {
        let d = parse("font", "italic bold 12px/1.5 \"Helvetica Neue\", Arial, sans-serif");
        assert!(d.contains(&(PropertyId::FontStyle, val(PropertyValue::FontStyle(FontStyle::Italic)))));
        assert!(d.contains(&(PropertyId::FontWeight, val(PropertyValue::FontWeight(FontWeight::Absolute(700))))));
        assert!(d.contains(&(PropertyId::LineHeight, val(PropertyValue::LineHeight(LineHeight::Number(1.5))))));
        assert!(d.contains(&(
            PropertyId::FontFamily,
            val(PropertyValue::FontFamily(vec![
                FontFamily::Named("Helvetica Neue".into()),
                FontFamily::Named("Arial".into()),
                FontFamily::SansSerif
            ]))
        )));
    }

    #[test]
    fn background_extracts_color() {
        let decls = parse("background", "url(a.png) #fff no-repeat");
        assert_eq!(decls[0], (PropertyId::BackgroundColor, val(PropertyValue::Color(Color::Rgba(Rgba::WHITE)))));
        assert_eq!(decls[1].0, PropertyId::BackgroundImage, "the shorthand also resets the image layers");
    }

    #[test]
    fn invalid_values_dropped() {
        assert!(parse("width", "-5px").is_empty());
        assert!(parse("padding", "-1px").is_empty());
        assert!(parse("color", "red blue").is_empty());
        assert!(parse("no-such-prop", "1px").is_empty());
    }

    #[test]
    fn css_wide_keywords_expand() {
        let d = parse("padding", "inherit");
        assert_eq!(d.len(), 4);
        assert!(d.iter().all(|(_, v)| *v == DeclaredValue::Inherit));
    }

    #[test]
    fn floats_and_positioning() {
        assert_eq!(parse("float", "left"), vec![(PropertyId::Float, val(PropertyValue::Float(Float::Left)))]);
        assert_eq!(parse("clear", "both"), vec![(PropertyId::Clear, val(PropertyValue::Clear(Clear::Both)))]);
        let flex = |v: &str| parse("flex", v).into_iter().map(|(_, v)| v).collect::<Vec<_>>();
        let pct0 = || LengthPercentageAuto::LengthPercentage(LengthPercentage::Percent(0.0));
        let px = |v: f32| LengthPercentageAuto::LengthPercentage(LengthPercentage::Length(Length::Px(v)));
        let triple = |g: f32, s: f32, b: LengthPercentageAuto| {
            vec![val(PropertyValue::Number(g)), val(PropertyValue::Number(s)), val(PropertyValue::LengthPercentageAuto(b))]
        };
        assert_eq!(flex("1"), triple(1.0, 1.0, pct0()));
        assert_eq!(flex("2 3"), triple(2.0, 3.0, pct0()));
        assert_eq!(flex("1 1 100px"), triple(1.0, 1.0, px(100.0)));
        assert_eq!(flex("100px"), triple(1.0, 1.0, px(100.0)));
        assert_eq!(flex("none"), triple(0.0, 0.0, LengthPercentageAuto::Auto));
        assert_eq!(flex("auto"), triple(1.0, 1.0, LengthPercentageAuto::Auto));
        assert!(flex("-1").is_empty());
        assert_eq!(parse("flex-flow", "column wrap").len(), 2);
        assert_eq!(
            parse("justify-content", "space-between"),
            vec![(PropertyId::JustifyContent, val(PropertyValue::ContentAlignment(ContentAlignment::SpaceBetween)))]
        );
        assert!(parse("align-items", "auto").is_empty(), "auto is only valid for align-self");
        assert_eq!(parse("gap", "10px 5%").len(), 2);
        let px = |v: f32| LengthPercentage::Length(Length::Px(v));
        assert_eq!(
            parse("transform", "translate(-50%, 10px) rotate(90deg) scale(2) skewX(0.5rad) matrix(1,0,0,1,3,4)"),
            vec![(
                PropertyId::Transform,
                val(PropertyValue::Transform(vec![
                    TransformFunction::Translate(LengthPercentage::Percent(-50.0), px(10.0)),
                    TransformFunction::Rotate(std::f32::consts::FRAC_PI_2),
                    TransformFunction::Scale(2.0, 2.0),
                    TransformFunction::Skew(0.5, 0.0),
                    TransformFunction::Matrix([1.0, 0.0, 0.0, 1.0, 3.0, 4.0]),
                ]))
            )]
        );
        assert_eq!(parse("transform", "none"), vec![(PropertyId::Transform, val(PropertyValue::Transform(vec![])))]);
        assert!(parse("transform", "rotate(10px)").is_empty());
        assert_eq!(
            parse("transform-origin", "left bottom"),
            vec![(PropertyId::TransformOrigin, val(PropertyValue::Pair(LengthPercentage::Percent(0.0), LengthPercentage::Percent(100.0))))]
        );
        let r = parse("border-radius", "10px 20px / 5px");
        assert_eq!(r.len(), 4);
        assert_eq!(r[1].1, val(PropertyValue::Pair(px(20.0), px(5.0))));
        assert_eq!(r[2].1, val(PropertyValue::Pair(px(10.0), px(5.0))));
        assert_eq!(
            parse("overflow", "hidden auto"),
            vec![
                (PropertyId::OverflowX, val(PropertyValue::Overflow(Overflow::Hidden))),
                (PropertyId::OverflowY, val(PropertyValue::Overflow(Overflow::Auto)))
            ]
        );
        assert_eq!(
            parse("vertical-align", "middle"),
            vec![(PropertyId::VerticalAlign, val(PropertyValue::VerticalAlign(VerticalAlign::Middle)))]
        );
        assert_eq!(
            parse("vertical-align", "-3px"),
            vec![(
                PropertyId::VerticalAlign,
                val(PropertyValue::VerticalAlign(VerticalAlign::Shift(LengthPercentage::Length(Length::Px(-3.0)))))
            )]
        );
        assert_eq!(parse("position", "absolute"), vec![(PropertyId::Position, val(PropertyValue::Position(Position::Absolute)))]);
        assert_eq!(parse("z-index", "-3"), vec![(PropertyId::ZIndex, val(PropertyValue::ZIndex(Some(-3))))]);
        assert_eq!(parse("z-index", "auto"), vec![(PropertyId::ZIndex, val(PropertyValue::ZIndex(None)))]);
        assert!(parse("z-index", "1.5").is_empty());
        assert_eq!(parse("inset", "0 auto").len(), 4);
        assert_eq!(parse("left", "10%").len(), 1);
    }

    #[test]
    fn multi_word_family() {
        assert_eq!(
            parse("font-family", "Times New Roman, serif"),
            vec![(
                PropertyId::FontFamily,
                val(PropertyValue::FontFamily(vec![FontFamily::Named("Times New Roman".into()), FontFamily::Serif]))
            )]
        );
    }
}
