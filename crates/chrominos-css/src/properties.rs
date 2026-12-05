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

/// A longhand property.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum PropertyId {
    Display,
    Color,
    BackgroundColor,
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
    FontFamily,
    FontSize,
    FontWeight,
    FontStyle,
    LineHeight,
    TextAlign,
    TextDecorationLine,
    TextTransform,
    WhiteSpace,
    ListStyleType,
    Visibility,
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
    OverflowX,
    OverflowY,
    Opacity,
    Transform,
    TransformOrigin,
    /// `border-*-radius`, corners in the order top-left, top-right,
    /// bottom-right, bottom-left (0–3).
    BorderRadius(u8),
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
                | PropertyId::WhiteSpace
                | PropertyId::ListStyleType
                | PropertyId::Visibility
        )
    }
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
#[derive(Clone, Copy, Debug, PartialEq)]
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
#[derive(Clone, Copy, Debug, PartialEq)]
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

/// `visibility`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum Visibility {
    Visible,
    Hidden,
    Collapse,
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
#[derive(Clone, Copy, Debug, PartialEq)]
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
    WhiteSpace(WhiteSpace),
    ListStyleType(ListStyleType),
    Visibility(Visibility),
    BoxSizing(BoxSizing),
    Float(Float),
    Clear(Clear),
    /// `vertical-align`.
    VerticalAlign(VerticalAlign),
    Position(Position),
    /// `z-index`: `None` = `auto`.
    ZIndex(Option<i32>),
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
    /// An `<integer>` (`order`).
    Integer(i32),
    /// `overflow-x`, `overflow-y`.
    Overflow(Overflow),
    /// `transform` (empty = `none`).
    Transform(Vec<TransformFunction>),
    /// A pair of `<length-percentage>`s: `transform-origin` (x y) or a
    /// corner radius (horizontal vertical).
    Pair(LengthPercentage, LengthPercentage),
}

/// One 2-D transform function (CSS Transforms 1 §12). Angles are radians.
#[derive(Clone, Debug, PartialEq)]
pub enum TransformFunction {
    /// `matrix(a, b, c, d, e, f)`.
    Matrix([f32; 6]),
    /// `translate()`, `translateX()`, `translateY()` (`translate3d`'s z is ignored).
    Translate(LengthPercentage, LengthPercentage),
    /// `scale()`, `scaleX()`, `scaleY()`.
    Scale(f32, f32),
    /// `rotate()` / `rotateZ()`, clockwise.
    Rotate(f32),
    /// `skew()`, `skewX()`, `skewY()`.
    Skew(f32, f32),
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
    let name = name.to_ascii_lowercase();
    let decl = |property, value| Declaration { property, value, important };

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

/// The longhands a (possibly shorthand) property name expands to.
fn longhands_of(name: &str) -> Vec<PropertyId> {
    let sides = |f: fn(Side) -> PropertyId| Side::ALL.iter().map(|&s| f(s)).collect::<Vec<_>>();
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
        "background" => vec![PropertyId::BackgroundColor],
        "list-style" => vec![PropertyId::ListStyleType],
        "text-decoration" => vec![PropertyId::TextDecorationLine],
        "inset" => sides(PropertyId::Inset),
        "flex" => vec![PropertyId::FlexGrow, PropertyId::FlexShrink, PropertyId::FlexBasis],
        "flex-flow" => vec![PropertyId::FlexDirection, PropertyId::FlexWrap],
        "gap" | "grid-gap" => vec![PropertyId::RowGap, PropertyId::ColumnGap],
        "overflow" => vec![PropertyId::OverflowX, PropertyId::OverflowY],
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
    if let Some(rest) = name.strip_prefix("border-") {
        let (side, what) = rest.split_once('-')?;
        let side = side_from(side)?;
        return match what {
            "width" => Some(P::BorderWidth(side)),
            "style" => Some(P::BorderStyle(side)),
            "color" => Some(P::BorderColor(side)),
            _ => None,
        };
    }
    Some(match name {
        "display" => P::Display,
        "color" => P::Color,
        "background-color" => P::BackgroundColor,
        "width" => P::Width,
        "height" => P::Height,
        "min-width" => P::MinWidth,
        "min-height" => P::MinHeight,
        "max-width" => P::MaxWidth,
        "max-height" => P::MaxHeight,
        "box-sizing" => P::BoxSizing,
        "font-family" => P::FontFamily,
        "font-size" => P::FontSize,
        "font-weight" => P::FontWeight,
        "font-style" => P::FontStyle,
        "line-height" => P::LineHeight,
        "text-align" => P::TextAlign,
        "text-decoration-line" => P::TextDecorationLine,
        "text-transform" => P::TextTransform,
        "white-space" => P::WhiteSpace,
        "list-style-type" => P::ListStyleType,
        "visibility" => P::Visibility,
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
        "overflow-x" => P::OverflowX,
        "overflow-y" => P::OverflowY,
        "opacity" => P::Opacity,
        "transform" | "-webkit-transform" => P::Transform,
        "transform-origin" | "-webkit-transform-origin" => P::TransformOrigin,
        "border-top-left-radius" => P::BorderRadius(0),
        "border-top-right-radius" => P::BorderRadius(1),
        "border-bottom-right-radius" => P::BorderRadius(2),
        "border-bottom-left-radius" => P::BorderRadius(3),
        _ => return None,
    })
}

type Parsed = Option<Vec<(PropertyId, PropertyValue)>>;

fn one(id: PropertyId, v: PropertyValue) -> Parsed {
    Some(vec![(id, v)])
}

fn parse_value(name: &str, p: &mut Parser<'_>) -> Parsed {
    use PropertyId as P;
    use PropertyValue as V;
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
        "inset" => four_sides(p, P::Inset, |p| parse_length_percentage_auto(p).map(V::LengthPercentageAuto)),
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
        other => {
            if let Some(side) = side_of_border_shorthand(other) {
                return border_side(p, side);
            }
            let id = longhand_id(other)?;
            parse_longhand(id, p).map(|v| vec![(id, v)])
        }
    }
}

/// Parses the value of a single longhand.
fn parse_longhand(id: PropertyId, p: &mut Parser<'_>) -> Option<PropertyValue> {
    use PropertyId as P;
    use PropertyValue as V;
    Some(match id {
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
        P::BorderRadius(_) => {
            let h = non_negative_lp(p)?;
            let v = p.try_parse(non_negative_lp).unwrap_or(h);
            V::Pair(h, v)
        }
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
                if let LengthPercentageAuto::LengthPercentage(lp) = v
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
            let v = parse_length_percentage_auto(p)?;
            if let LengthPercentageAuto::LengthPercentage(lp) = v
                && lp_is_negative(lp)
            {
                return None;
            }
            V::LengthPercentageAuto(v)
        }
        P::MaxWidth | P::MaxHeight => {
            if p.keyword("none") {
                V::LengthPercentageAuto(LengthPercentageAuto::Auto)
            } else {
                V::LengthPercentageAuto(LengthPercentageAuto::LengthPercentage(non_negative_lp(p)?))
            }
        }
        P::Padding(_) => V::LengthPercentage(non_negative_lp(p)?),
        P::BorderWidth(_) => V::Length(border_width(p)?),
        P::BorderStyle(_) => V::BorderStyle(border_style(p)?),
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
            "left" | "-webkit-left" => TextAlign::Left,
            "right" | "-webkit-right" => TextAlign::Right,
            "center" | "-webkit-center" => TextAlign::Center,
            "justify" => TextAlign::Justify,
            _ => return None,
        }),
        P::TextDecorationLine => V::TextDecorationLine(text_decoration_line(p)?),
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
        P::ListStyleType => V::ListStyleType(list_style_type(p)?),
        P::Visibility => V::Visibility(match p.ident()?.as_str() {
            "visible" => Visibility::Visible,
            "hidden" => Visibility::Hidden,
            "collapse" => Visibility::Collapse,
            _ => return None,
        }),
    })
}

fn lp_is_negative(lp: LengthPercentage) -> bool {
    match lp {
        LengthPercentage::Length(l) => l.is_negative(),
        LengthPercentage::Percent(v) => v < 0.0,
    }
}

fn non_negative_lp(p: &mut Parser<'_>) -> Option<LengthPercentage> {
    p.try_parse(|p| parse_length_percentage(p).filter(|lp| !lp_is_negative(*lp)))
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
fn gap_value(p: &mut Parser<'_>) -> Option<PropertyValue> {
    if p.keyword("normal") {
        return Some(PropertyValue::LengthPercentage(LengthPercentage::Length(Length::Px(0.0))));
    }
    non_negative_lp(p).map(PropertyValue::LengthPercentage)
}

/// `<angle>` in radians (a unitless 0 is accepted, as browsers do).
fn angle(p: &mut Parser<'_>) -> Option<f32> {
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

/// `<transform-list>` (2-D functions; 3-D translate/scale/rotateZ forms
/// are reduced to 2-D).
fn transform_list(p: &mut Parser<'_>) -> Option<Vec<TransformFunction>> {
    use TransformFunction as F;
    let zero = LengthPercentage::Length(Length::Px(0.0));
    let mut out = Vec::new();
    while !p.is_exhausted() {
        let Token::Function(name) = p.next()? else { return None };
        let args = p.function_args();
        let f = match name.to_ascii_lowercase().as_str() {
            "matrix" => {
                let v = comma_args(args, number)?;
                F::Matrix(v.try_into().ok()?)
            }
            "translate" | "translate3d" => {
                let v = comma_args(args, parse_length_percentage)?;
                if v.len() > 3 {
                    return None;
                }
                F::Translate(v[0], v.get(1).copied().unwrap_or(zero))
            }
            "translatex" => F::Translate(*comma_args(args, parse_length_percentage)?.first()?, zero),
            "translatey" => F::Translate(zero, *comma_args(args, parse_length_percentage)?.first()?),
            "scale" | "scale3d" => {
                let v = comma_args(args, number)?;
                F::Scale(v[0], v.get(1).copied().unwrap_or(v[0]))
            }
            "scalex" => F::Scale(*comma_args(args, number)?.first()?, 1.0),
            "scaley" => F::Scale(1.0, *comma_args(args, number)?.first()?),
            "rotate" | "rotatez" => F::Rotate(*comma_args(args, angle)?.first()?),
            "skew" => {
                let v = comma_args(args, angle)?;
                F::Skew(v[0], v.get(1).copied().unwrap_or(0.0))
            }
            "skewx" => F::Skew(*comma_args(args, angle)?.first()?, 0.0),
            "skewy" => F::Skew(0.0, *comma_args(args, angle)?.first()?),
            _ => return None,
        };
        out.push(f);
    }
    (!out.is_empty()).then_some(out)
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
        Some(match v.len() {
            1 => [v[0]; 4],
            2 => [v[0], v[1], v[0], v[1]],
            3 => [v[0], v[1], v[2], v[1]],
            4 => [v[0], v[1], v[2], v[3]],
            _ => return None,
        })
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
        h
    };
    Some((0..4u8).map(|i| (PropertyId::BorderRadius(i), PropertyValue::Pair(h[i as usize], v[i as usize]))).collect())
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

/// `background`: only the colour layer is applied; images/positions are
/// skipped so that e.g. `background: url(x.png) #fff no-repeat` still sets
/// the colour.
fn background(p: &mut Parser<'_>) -> Parsed {
    let mut color = None;
    while let Some(t) = p.peek() {
        if color.is_none()
            && let Some(c) = parse_color(p)
        {
            color = Some(c);
            continue;
        }
        if let Token::Function(_) = t {
            p.next();
            p.function_args();
        } else {
            p.next();
        }
    }
    one(PropertyId::BackgroundColor, PropertyValue::Color(color.unwrap_or(Color::Rgba(crate::values::Rgba::TRANSPARENT))))
}

/// `font: [style || weight]? size[/line-height]? family`.
fn font_shorthand(p: &mut Parser<'_>) -> Parsed {
    use PropertyId as P;
    use PropertyValue as V;
    let (mut style, mut weight) = (FontStyle::Normal, FontWeight::Absolute(400));
    for _ in 0..4 {
        if p.keyword("normal") || p.keyword("small-caps") {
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
        ("flex" | "-webkit-flex" | "-webkit-box", None) | ("block", Some("flex")) => Display::Flex,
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
        assert_eq!(
            parse("background", "url(a.png) #fff no-repeat"),
            vec![(PropertyId::BackgroundColor, val(PropertyValue::Color(Color::Rgba(Rgba::WHITE))))]
        );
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
        let pct0 = LengthPercentageAuto::LengthPercentage(LengthPercentage::Percent(0.0));
        let px = |v: f32| LengthPercentageAuto::LengthPercentage(LengthPercentage::Length(Length::Px(v)));
        let triple = |g: f32, s: f32, b: LengthPercentageAuto| {
            vec![val(PropertyValue::Number(g)), val(PropertyValue::Number(s)), val(PropertyValue::LengthPercentageAuto(b))]
        };
        assert_eq!(flex("1"), triple(1.0, 1.0, pct0));
        assert_eq!(flex("2 3"), triple(2.0, 3.0, pct0));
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
