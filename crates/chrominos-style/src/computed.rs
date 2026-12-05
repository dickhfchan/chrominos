//! Computed values: what the cascade hands to layout.
//!
//! Relative units (`em`, `rem`, `vw`, keywords) are resolved here. Percentages
//! stay percentages because their basis (the containing block) is only known
//! during layout — exactly the computed/used value split of CSS 2 §6.1.

use chrominos_css::Rgba;
pub use chrominos_css::properties::Position;
use chrominos_css::properties::{
    BorderStyle, BoxSizing, Clear, Display, Float, FontFamily, FontStyle, ListStyleType, TextAlign, TextDecorationLine, TextTransform,
    Visibility, WhiteSpace,
};
pub use chrominos_css::properties::{ContentAlignment, FlexDirection, FlexWrap, ItemAlignment, Overflow};
use std::sync::Arc;

/// A computed `<length-percentage>`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LengthPercentage {
    /// Absolute pixels.
    Px(f32),
    /// Percentage (0–100) of a basis supplied by layout.
    Percent(f32),
}

/// Computed `vertical-align`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs)]
pub enum VerticalAlign {
    Baseline,
    Sub,
    Super,
    TextTop,
    TextBottom,
    Middle,
    Top,
    Bottom,
    /// Raise by a length, or a percentage of `line-height`.
    Shift(LengthPercentage),
}

impl LengthPercentage {
    /// Zero pixels.
    pub const ZERO: Self = Self::Px(0.0);

    /// Resolves against `basis` (normally the containing block width).
    #[must_use]
    pub fn resolve(self, basis: f32) -> f32 {
        match self {
            Self::Px(v) => v,
            Self::Percent(p) => basis * p / 100.0,
        }
    }
}

/// A computed `<length-percentage> | auto` (or `none` for `max-*`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LengthPercentageAuto {
    /// Absolute pixels.
    Px(f32),
    /// Percentage of a basis supplied by layout.
    Percent(f32),
    /// `auto` / `none`.
    Auto,
}

impl LengthPercentageAuto {
    /// Resolves against `basis`; `None` for `auto`.
    #[must_use]
    pub fn resolve(self, basis: f32) -> Option<f32> {
        match self {
            Self::Px(v) => Some(v),
            Self::Percent(p) => Some(basis * p / 100.0),
            Self::Auto => None,
        }
    }

    /// Resolves against an optional basis: percentages of an indefinite
    /// basis behave as `auto` (CSS 2 §10.5).
    #[must_use]
    pub fn resolve_opt(self, basis: Option<f32>) -> Option<f32> {
        match (self, basis) {
            (Self::Px(v), _) => Some(v),
            (Self::Percent(p), Some(b)) => Some(b * p / 100.0),
            _ => None,
        }
    }

    /// Whether this is `auto`.
    #[must_use]
    pub fn is_auto(self) -> bool {
        matches!(self, Self::Auto)
    }
}

/// Computed `line-height`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineHeight {
    /// From font metrics.
    Normal,
    /// Multiplier of the element's own font size (inherits as a number).
    Number(f32),
    /// Absolute pixels.
    Px(f32),
}

/// The full set of computed values for one element.
///
/// Field order groups inherited properties first. Side-indexed arrays use
/// `[top, right, bottom, left]` (see [`chrominos_css::Side`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ComputedStyle {
    // --- inherited -------------------------------------------------------
    /// `color`
    pub color: Rgba,
    /// `font-family`
    pub font_family: Arc<[FontFamily]>,
    /// `font-size` in px.
    pub font_size: f32,
    /// Set when `font-size` derives from an absolute keyword (e.g. the
    /// initial `medium`); needed for the monospace 13px quirk.
    pub font_size_keyword: Option<u8>,
    /// `font-weight`, 1–1000.
    pub font_weight: u16,
    /// `font-style`
    pub font_style: FontStyle,
    /// `line-height`
    pub line_height: LineHeight,
    /// `text-align`
    pub text_align: TextAlign,
    /// `text-transform`
    pub text_transform: TextTransform,
    /// `white-space`
    pub white_space: WhiteSpace,
    /// `list-style-type`
    pub list_style_type: ListStyleType,
    /// `visibility`
    pub visibility: Visibility,
    /// Text decorations in effect on this element's text: the union of its
    /// own `text-decoration-line` and those propagated from ancestors
    /// (CSS Text Decoration 3 §2).
    pub applied_text_decorations: TextDecorationLine,
    /// Colour used for decorations (that of the decorating box).
    pub text_decoration_color: Rgba,

    // --- not inherited ---------------------------------------------------
    /// `display`
    pub display: Display,
    /// `background-color`
    pub background_color: Rgba,
    /// `margin-*`
    pub margin: [LengthPercentageAuto; 4],
    /// `padding-*`
    pub padding: [LengthPercentage; 4],
    /// Used border widths in px (0 when the style is `none`/`hidden`).
    pub border_width: [f32; 4],
    /// `border-*-style`
    pub border_style: [BorderStyle; 4],
    /// `border-*-color` with `currentcolor` resolved.
    pub border_color: [Rgba; 4],
    /// `width`
    pub width: LengthPercentageAuto,
    /// `height`
    pub height: LengthPercentageAuto,
    /// `min-width` (`Auto` behaves as 0)
    pub min_width: LengthPercentageAuto,
    /// `min-height` (`Auto` behaves as 0)
    pub min_height: LengthPercentageAuto,
    /// `max-width` (`Auto` = `none`)
    pub max_width: LengthPercentageAuto,
    /// `max-height` (`Auto` = `none`)
    pub max_height: LengthPercentageAuto,
    /// `box-sizing`
    pub box_sizing: BoxSizing,
    /// The element's own `text-decoration-line` (not inherited).
    pub text_decoration_line: TextDecorationLine,
    /// `float` (forced to `none` for absolutely positioned boxes).
    pub float: Float,
    /// `clear`
    pub clear: Clear,
    /// `vertical-align`
    pub vertical_align: VerticalAlign,
    /// `position`
    pub position: Position,
    /// `top`, `right`, `bottom`, `left` (`[top, right, bottom, left]`).
    pub inset: [LengthPercentageAuto; 4],
    /// `z-index` (`None` = `auto`).
    pub z_index: Option<i32>,
    /// `flex-direction`
    pub flex_direction: FlexDirection,
    /// `flex-wrap`
    pub flex_wrap: FlexWrap,
    /// `flex-grow`
    pub flex_grow: f32,
    /// `flex-shrink`
    pub flex_shrink: f32,
    /// `flex-basis` (`Auto` = `auto` / `content`)
    pub flex_basis: LengthPercentageAuto,
    /// `order`
    pub order: i32,
    /// `justify-content`
    pub justify_content: ContentAlignment,
    /// `align-content`
    pub align_content: ContentAlignment,
    /// `align-items`
    pub align_items: ItemAlignment,
    /// `align-self`
    pub align_self: ItemAlignment,
    /// `row-gap`
    pub row_gap: LengthPercentage,
    /// `column-gap`
    pub column_gap: LengthPercentage,
    /// `overflow-x` (after the visible/clip ↔ scrollable fix-up of
    /// CSS Overflow 3 §3.1)
    pub overflow_x: Overflow,
    /// `overflow-y`
    pub overflow_y: Overflow,
    /// `opacity`, in [0, 1].
    pub opacity: f32,
    /// `transform` (empty = `none`).
    pub transform: Arc<[TransformOp]>,
    /// `transform-origin` (x, y), relative to the border box.
    pub transform_origin: (LengthPercentage, LengthPercentage),
    /// `border-*-radius` (horizontal, vertical), corners top-left,
    /// top-right, bottom-right, bottom-left. Percentages refer to the
    /// border box's width / height.
    pub border_radius: [(LengthPercentage, LengthPercentage); 4],
}

/// A computed transform function (lengths absolute, percentages of the
/// border box kept for paint).
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs)]
pub enum TransformOp {
    Matrix([f32; 6]),
    Translate(LengthPercentage, LengthPercentage),
    Scale(f32, f32),
    /// Radians, clockwise.
    Rotate(f32),
    /// Radians.
    Skew(f32, f32),
}

/// Chromium's default `medium` font size.
pub const DEFAULT_FONT_SIZE: f32 = 16.0;
/// Chromium's default fixed-pitch (monospace) font size.
pub const DEFAULT_MONOSPACE_FONT_SIZE: f32 = 13.0;

impl ComputedStyle {
    /// The initial values of every property (CSS "initial" column).
    #[must_use]
    pub fn initial() -> Self {
        Self {
            color: Rgba::BLACK,
            font_family: Arc::from(vec![FontFamily::Serif]),
            font_size: DEFAULT_FONT_SIZE,
            font_size_keyword: Some(3),
            font_weight: 400,
            font_style: FontStyle::Normal,
            line_height: LineHeight::Normal,
            text_align: TextAlign::Start,
            text_transform: TextTransform::None,
            white_space: WhiteSpace::Normal,
            list_style_type: ListStyleType::Disc,
            visibility: Visibility::Visible,
            applied_text_decorations: TextDecorationLine::NONE,
            text_decoration_color: Rgba::BLACK,
            display: Display::Inline,
            background_color: Rgba::TRANSPARENT,
            margin: [LengthPercentageAuto::Px(0.0); 4],
            padding: [LengthPercentage::ZERO; 4],
            border_width: [0.0; 4],
            border_style: [BorderStyle::None; 4],
            border_color: [Rgba::BLACK; 4],
            width: LengthPercentageAuto::Auto,
            height: LengthPercentageAuto::Auto,
            min_width: LengthPercentageAuto::Auto,
            min_height: LengthPercentageAuto::Auto,
            max_width: LengthPercentageAuto::Auto,
            max_height: LengthPercentageAuto::Auto,
            box_sizing: BoxSizing::ContentBox,
            text_decoration_line: TextDecorationLine::NONE,
            float: Float::None,
            clear: Clear::None,
            vertical_align: VerticalAlign::Baseline,
            position: Position::Static,
            inset: [LengthPercentageAuto::Auto; 4],
            z_index: None,
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: LengthPercentageAuto::Auto,
            order: 0,
            justify_content: ContentAlignment::Normal,
            align_content: ContentAlignment::Normal,
            align_items: ItemAlignment::Normal,
            align_self: ItemAlignment::Auto,
            row_gap: LengthPercentage::ZERO,
            column_gap: LengthPercentage::ZERO,
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            opacity: 1.0,
            transform: Arc::from(Vec::new()),
            transform_origin: (LengthPercentage::Percent(50.0), LengthPercentage::Percent(50.0)),
            border_radius: [(LengthPercentage::ZERO, LengthPercentage::ZERO); 4],
        }
    }

    /// A child's starting point: inherited properties copied from `self`,
    /// everything else at its initial value.
    #[must_use]
    pub fn inherit(&self) -> Self {
        Self {
            color: self.color,
            font_family: Arc::clone(&self.font_family),
            font_size: self.font_size,
            font_size_keyword: self.font_size_keyword,
            font_weight: self.font_weight,
            font_style: self.font_style,
            line_height: self.line_height,
            text_align: self.text_align,
            text_transform: self.text_transform,
            white_space: self.white_space,
            list_style_type: self.list_style_type,
            visibility: self.visibility,
            applied_text_decorations: self.applied_text_decorations,
            text_decoration_color: self.text_decoration_color,
            ..Self::initial()
        }
    }

    /// `line-height` in px for layout. `normal` needs font metrics, which the
    /// caller supplies.
    #[must_use]
    pub fn used_line_height(&self, normal_line_spacing: f32) -> f32 {
        match self.line_height {
            LineHeight::Normal => normal_line_spacing,
            LineHeight::Number(n) => n * self.font_size,
            LineHeight::Px(px) => px,
        }
    }

    /// Whether the box clips its content on either axis.
    #[must_use]
    pub fn clips_overflow(&self) -> bool {
        self.overflow_x.clips() || self.overflow_y.clips()
    }

    /// Whether the box is a scroll container (`hidden`, `scroll`, `auto`).
    #[must_use]
    pub fn is_scroll_container(&self) -> bool {
        self.overflow_x.is_scrollable() || self.overflow_y.is_scrollable()
    }

    /// Whether the box forms a stacking context (CSS 2 Appendix E with
    /// CSS Color 4 §3.2): positioned with a `z-index`, or `opacity` < 1.
    #[must_use]
    pub fn creates_stacking_context(&self) -> bool {
        (self.is_positioned() && self.z_index.is_some()) || self.opacity < 1.0 || self.has_transform()
    }

    /// Whether `transform` is not `none` (the box then forms a stacking
    /// context and contains absolute and fixed descendants).
    #[must_use]
    pub fn has_transform(&self) -> bool {
        !self.transform.is_empty()
    }

    /// Whether any corner is rounded.
    #[must_use]
    pub fn has_border_radius(&self) -> bool {
        self.border_radius.iter().any(|&(h, v)| h != LengthPercentage::ZERO && v != LengthPercentage::ZERO)
    }

    /// Whether the box is a flex container.
    #[must_use]
    pub fn is_flex_container(&self) -> bool {
        matches!(self.display, Display::Flex | Display::InlineFlex)
    }

    /// Whether the box floats.
    #[must_use]
    pub fn is_floating(&self) -> bool {
        self.float != Float::None
    }

    /// Whether the box is absolutely positioned (`absolute` or `fixed`).
    #[must_use]
    pub fn is_absolutely_positioned(&self) -> bool {
        self.position.is_absolutely_positioned()
    }

    /// Whether the box is out of flow (floated or absolutely positioned).
    #[must_use]
    pub fn is_out_of_flow(&self) -> bool {
        self.is_floating() || self.is_absolutely_positioned()
    }

    /// Whether the box is positioned (`position` other than `static`), and
    /// so a containing block for absolutely positioned descendants.
    #[must_use]
    pub fn is_positioned(&self) -> bool {
        self.position != Position::Static
    }

    /// Whether the element generates no box.
    #[must_use]
    pub fn is_display_none(&self) -> bool {
        self.display == Display::None
    }

    /// Whether the family list is exactly the generic `monospace`, which is
    /// what triggers Chromium's 13px default.
    #[must_use]
    pub fn is_generic_monospace(&self) -> bool {
        matches!(&*self.font_family, [FontFamily::Monospace])
    }
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self::initial()
    }
}
