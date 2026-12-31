//! Computed values: what the cascade hands to layout.
//!
//! Relative units (`em`, `rem`, `vw`, keywords) are resolved here. Percentages
//! stay percentages because their basis (the containing block) is only known
//! during layout — exactly the computed/used value split of CSS 2 §6.1.

use chrominos_css::Rgba;
pub use chrominos_css::background::{BgBox, LinearDirection};
use chrominos_css::calc::CalcNode;
pub use chrominos_css::properties::{Appearance, ContentAlignment, FlexDirection, FlexWrap, ItemAlignment, Overflow, OverflowWrap};
pub use chrominos_css::properties::{BorderCollapse, PointerEvents, Position};
use chrominos_css::properties::{
    BorderStyle, BoxSizing, Clear, Display, Float, FontFamily, FontStyle, ListStyleType, TextAlign, TextDecorationLine, TextTransform,
    Visibility, WhiteSpace,
};
use chrominos_css::values::Length;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

/// A computed grid track list (CSS Grid 1 §7.2).
pub type GridTrackList = chrominos_css::grid::TrackList<LengthPercentage>;
/// A computed track sizing function.
pub type GridTrackSize = chrominos_css::grid::TrackSize<LengthPercentage>;

/// A computed `<length-percentage>`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LengthPercentage {
    /// Absolute pixels.
    Px(f32),
    /// Percentage (0–100) of a basis supplied by layout.
    Percent(f32),
    /// `px + percent% of the basis`: a `calc()` mixing lengths and
    /// percentages (`calc(100% - 20px)`).
    Calc {
        /// Absolute part.
        px: f32,
        /// Percentage part, 0–100.
        percent: f32,
    },
    /// A math function that cannot be linearised (`min(100%, 600px)`),
    /// evaluated exactly once the basis is known.
    Expr(CalcExpr),
}

/// An interned computed math expression: a [`CalcNode`] whose lengths are
/// all px. Interning keeps [`LengthPercentage`] `Copy`; distinct
/// expressions are few (they come from stylesheet text).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CalcExpr(u32);

#[derive(Default)]
struct ExprTable {
    nodes: Vec<Arc<CalcNode>>,
    ids: HashMap<String, u32>,
}

fn expr_table() -> &'static RwLock<ExprTable> {
    static T: OnceLock<RwLock<ExprTable>> = OnceLock::new();
    T.get_or_init(RwLock::default)
}

impl CalcExpr {
    /// Interns `node` (whose lengths must already be px).
    ///
    /// # Panics
    /// If more than `u32::MAX` distinct expressions are interned.
    #[must_use]
    pub fn intern(node: CalcNode) -> Self {
        let key = format!("{node:?}");
        if let Some(&id) = expr_table().read().unwrap_or_else(std::sync::PoisonError::into_inner).ids.get(&key) {
            return Self(id);
        }
        let mut t = expr_table().write().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(&id) = t.ids.get(&key) {
            return Self(id);
        }
        let id = u32::try_from(t.nodes.len()).expect("calc expressions fit in u32");
        t.nodes.push(Arc::new(node));
        t.ids.insert(key, id);
        Self(id)
    }

    /// Evaluates the expression with percentages of `basis`.
    #[must_use]
    pub fn resolve(self, basis: f32) -> f32 {
        let node = Arc::clone(&expr_table().read().unwrap_or_else(std::sync::PoisonError::into_inner).nodes[self.0 as usize]);
        node.resolve(basis, &|l| if let Length::Px(v) = l { *v } else { 0.0 })
    }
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
            Self::Calc { px, percent } => px + basis * percent / 100.0,
            Self::Expr(e) => e.resolve(basis),
        }
    }

    /// The computed form of `px + percent%`: plain px or percent when one
    /// part is zero.
    #[must_use]
    pub fn from_parts(px: f32, percent: f32) -> Self {
        if percent == 0.0 {
            Self::Px(px)
        } else if px == 0.0 {
            Self::Percent(percent)
        } else {
            Self::Calc { px, percent }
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
    /// `px + percent% of the basis` (see [`LengthPercentage::Calc`]).
    Calc {
        /// Absolute part.
        px: f32,
        /// Percentage part, 0–100.
        percent: f32,
    },
    /// A non-linear math function (see [`LengthPercentage::Expr`]).
    Expr(CalcExpr),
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
            Self::Calc { px, percent } => Some(px + basis * percent / 100.0),
            Self::Expr(e) => Some(e.resolve(basis)),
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
            (Self::Calc { px, percent }, Some(b)) => Some(px + b * percent / 100.0),
            (Self::Expr(e), Some(b)) => Some(e.resolve(b)),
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

/// A gradient with colours and lengths resolved (CSS Images 3 §3).
#[derive(Clone, Debug, PartialEq)]
pub struct ComputedGradient {
    /// Geometry.
    pub shape: GradientShape,
    /// Colour stops: colour and optional position along the gradient line.
    pub stops: Vec<(Rgba, Option<LengthPercentage>)>,
    /// `repeating-*`.
    pub repeating: bool,
}

/// A computed `<image>`: a gradient, or a URL (resolved against the
/// stylesheet's URL when the sheet was loaded; relative URLs left are
/// relative to the document).
#[derive(Clone, Debug, PartialEq)]
pub enum ComputedImage {
    /// A gradient.
    Gradient(ComputedGradient),
    /// `url()`.
    Url(Arc<str>),
}

/// A computed `background-size`/`mask-size` (CSS Backgrounds 3 §3.9).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BgSize {
    /// `cover`.
    Cover,
    /// `contain`.
    Contain,
    /// Width and height; `None` is `auto`.
    Explicit(Option<LengthPercentage>, Option<LengthPercentage>),
}

/// The layers of `background-*` or `mask-*` beyond images and boxes.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageLayers {
    /// Images, topmost first (`None`: no image, or one not rendered).
    pub image: Arc<[Option<ComputedImage>]>,
    /// Sizes, repeated to match the images.
    pub size: Arc<[BgSize]>,
    /// Positions: offsets whose percentages are of the area minus the
    /// image (§3.6).
    pub position: Arc<[(LengthPercentage, LengthPercentage)]>,
    /// Whether each layer tiles horizontally and vertically.
    pub repeat: Arc<[(bool, bool)]>,
}

impl Default for ImageLayers {
    fn default() -> Self {
        Self {
            image: Arc::from([]),
            size: Arc::from([BgSize::Explicit(None, None)]),
            position: Arc::from([(LengthPercentage::Percent(0.0), LengthPercentage::Percent(0.0))]),
            repeat: Arc::from([(true, true)]),
        }
    }
}

impl ImageLayers {
    /// Layer `i`'s size, position and repeat (lists cycle, §2.2).
    #[must_use]
    pub fn layer(&self, i: usize) -> (BgSize, (LengthPercentage, LengthPercentage), (bool, bool)) {
        let pick = |n: usize| if n == 0 { 0 } else { i % n };
        (
            self.size.get(pick(self.size.len())).copied().unwrap_or(BgSize::Explicit(None, None)),
            self.position
                .get(pick(self.position.len()))
                .copied()
                .unwrap_or((LengthPercentage::Percent(0.0), LengthPercentage::Percent(0.0))),
            self.repeat.get(pick(self.repeat.len())).copied().unwrap_or((true, true)),
        )
    }

    /// Whether any layer has an image.
    #[must_use]
    pub fn any(&self) -> bool {
        self.image.iter().any(Option::is_some)
    }
}

/// The geometry of a [`ComputedGradient`].
#[derive(Clone, Debug, PartialEq)]
pub enum GradientShape {
    /// `linear-gradient()`.
    Linear(LinearDirection),
    /// `radial-gradient()`.
    Radial {
        /// `circle` (else an ellipse).
        circle: bool,
        /// The ending shape's size.
        size: RadialExtent,
        /// Centre, relative to the background positioning area.
        at: (LengthPercentage, LengthPercentage),
    },
}

/// How far a radial gradient's ending shape reaches.
#[derive(Clone, Debug, PartialEq)]
#[allow(missing_docs)]
pub enum RadialExtent {
    ClosestSide,
    FarthestSide,
    ClosestCorner,
    FarthestCorner,
    /// Explicit radii (equal for a circle).
    Explicit(LengthPercentage, LengthPercentage),
}

/// One computed shadow of `box-shadow`: lengths in px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxShadow {
    /// The offsets.
    pub x: f32,
    #[allow(missing_docs)]
    pub y: f32,
    /// The blur radius.
    pub blur: f32,
    /// The spread distance.
    pub spread: f32,
    /// The colour.
    pub color: Rgba,
    /// Whether the colour is `currentcolor`.
    pub current: bool,
    /// Whether it is an inner shadow.
    pub inset: bool,
}

/// The full set of computed values for one element.
///
/// Field order groups inherited properties first. Side-indexed arrays use
/// `[top, right, bottom, left]` (see [`chrominos_css::Side`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ComputedStyle {
    // --- inherited -------------------------------------------------------
    /// Custom properties (`--name`), by interned id, with `var()`
    /// references already substituted. Always inherited (CSS Variables 1
    /// §2); shared with the parent until an element declares one.
    pub custom_properties: CustomProperties,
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
    /// `overflow-wrap`
    pub overflow_wrap: OverflowWrap,
    /// `list-style-type`
    pub list_style_type: ListStyleType,
    /// `visibility`
    pub visibility: Visibility,
    /// `visibility` without the element's own animation of it
    /// ([`crate::StyleContext::animated_visibility`]).
    pub own_visibility: Visibility,
    /// `pointer-events` (inherited)
    pub pointer_events: PointerEvents,
    /// Text decorations in effect on this element's text: the union of its
    /// own `text-decoration-line` and those propagated from ancestors
    /// (CSS Text Decoration 3 §2).
    pub applied_text_decorations: TextDecorationLine,
    /// Colour used for decorations (that of the decorating box).
    pub text_decoration_color: Rgba,

    // --- not inherited ---------------------------------------------------
    /// `display`
    pub display: Display,
    /// An absolutely positioned box whose `display` was inline-level before
    /// positioning blockified it (CSS 2 §9.7). In a line, its static
    /// position is where the line has got to; a box that was block-level
    /// starts as a block box would: at the line's start, below content
    /// already on the line (CSS 2 §10.3.7, as Chrome places it).
    pub positioned_from_inline: bool,
    /// `background-color`
    pub background_color: Rgba,
    /// `background-image` layers, topmost first (`None`: no image, or one
    /// that is not rendered yet).
    pub background_image: Arc<[Option<ComputedImage>]>,
    /// `background-size`, `-position` and `-repeat` (its `image` is
    /// unused: see `background_image`).
    pub background_layers: ImageLayers,
    /// `mask-image`, `-size`, `-position` and `-repeat` (CSS Masking 1 §7).
    pub mask: ImageLayers,
    /// `background-clip`, per layer (repeated to match the images).
    pub background_clip: Arc<[BgBox]>,
    /// `background-origin`, per layer.
    pub background_origin: Arc<[BgBox]>,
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
    /// Which sides' colours are `currentcolor` (Blink paints 3-D border
    /// styles in a fixed colour then).
    pub border_color_current: [bool; 4],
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
    /// `overflow-anchor: none` (CSS Scroll Anchoring 1 §3): the box and
    /// its descendants are not scroll anchors.
    pub overflow_anchor_none: bool,
    /// `object-fit` (CSS Images 3 §5.5): 0 `fill`, 1 `contain`, 2 `cover`,
    /// 3 `none`, 4 `scale-down`.
    pub object_fit: u8,
    /// `object-position` (CSS Images 3 §5.6): where the replaced content
    /// sits in its box, `(x, y)`; `50% 50%` initially.
    pub object_position: (LengthPercentage, LengthPercentage),
    /// `box-shadow` (CSS Backgrounds 3 §6.1), the first on top.
    pub box_shadow: Arc<[BoxShadow]>,
    /// The element's own `text-decoration-line` (not inherited).
    pub text_decoration_line: TextDecorationLine,
    /// `float` (forced to `none` for absolutely positioned boxes).
    pub float: Float,
    /// `clear`
    pub clear: Clear,
    /// `content` (used by `::before`/`::after`).
    pub content: chrominos_css::properties::Content,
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
    /// `justify-items` (`Normal` initially; `legacy` computes to it).
    pub justify_items: ItemAlignment,
    /// `justify-self`.
    pub justify_self: ItemAlignment,
    /// `grid-template-columns` / `grid-template-rows`.
    pub grid_template_columns: Arc<GridTrackList>,
    /// `grid-template-rows`.
    pub grid_template_rows: Arc<GridTrackList>,
    /// `grid-template-areas`.
    pub grid_template_areas: Option<Arc<chrominos_css::grid::GridAreas>>,
    /// `grid-auto-columns`.
    pub grid_auto_columns: Arc<[GridTrackSize]>,
    /// `grid-auto-rows`.
    pub grid_auto_rows: Arc<[GridTrackSize]>,
    /// `grid-auto-flow`.
    pub grid_auto_flow: chrominos_css::grid::AutoFlow,
    /// `grid-row-start`, `grid-column-start`, `grid-row-end`,
    /// `grid-column-end` (the `grid-area` order).
    pub grid_placement: Arc<[chrominos_css::grid::GridLine; 4]>,
    /// `row-gap`
    pub row_gap: LengthPercentage,
    /// `column-gap`
    pub column_gap: LengthPercentage,
    /// `border-spacing` (horizontal, vertical), in px.
    pub border_spacing: (f32, f32),
    /// `border-collapse`
    pub border_collapse: BorderCollapse,
    /// `overflow-x` (after the visible/clip ↔ scrollable fix-up of
    /// CSS Overflow 3 §3.1)
    pub overflow_x: Overflow,
    /// `overflow-y`
    pub overflow_y: Overflow,
    /// `opacity`, in [0, 1].
    pub opacity: f32,
    /// `transition-property`: lower-cased names, `all` or `none`.
    pub transition_property: Arc<[String]>,
    /// `transition-duration`, in seconds.
    pub transition_duration: Arc<[f32]>,
    /// `transition-delay`, in seconds.
    pub transition_delay: Arc<[f32]>,
    /// `transition-timing-function`.
    pub transition_timing_function: Arc<[chrominos_css::properties::Easing]>,
    /// `animation-name`: names as written, or `none` (CSS Animations 1).
    pub animation_name: Arc<[String]>,
    /// `animation-duration`, in seconds.
    pub animation_duration: Arc<[f32]>,
    /// `animation-delay`, in seconds.
    pub animation_delay: Arc<[f32]>,
    /// `animation-timing-function`.
    pub animation_timing_function: Arc<[chrominos_css::properties::Easing]>,
    /// `animation-iteration-count` (`infinite` is `f32::INFINITY`).
    pub animation_iteration_count: Arc<[f32]>,
    /// `animation-direction` keywords.
    pub animation_direction: Arc<[String]>,
    /// `animation-fill-mode` keywords.
    pub animation_fill_mode: Arc<[String]>,
    /// `animation-play-state` keywords.
    pub animation_play_state: Arc<[String]>,
    /// `clip`: `rect()` offsets from the border box's top-left corner (top,
    /// right, bottom, left; `None` = that border edge), or `None` for
    /// `auto`. Only absolutely positioned boxes are clipped.
    pub clip: Option<[Option<f32>; 4]>,
    /// `clip-path: inset()`: how far the clip is inside the border box's
    /// top, right, bottom and left edges; `None` for `none`. The box and
    /// everything inside it are clipped, and it forms a stacking context.
    pub clip_path: Option<[LengthPercentage; 4]>,
    /// `width: min-content | max-content | fit-content`; `width` is then
    /// `auto` and layout takes the width from the content.
    pub width_keyword: Option<chrominos_css::properties::SizeKeyword>,
    /// The same keywords for `height`, `min-width`, `max-width`,
    /// `min-height` and `max-height`; the length is then `auto` (`none`).
    pub size_keywords: SizeKeywords,
    /// Whether `column-width` and `column-count` are set: either makes
    /// the box a multi-column container, which is a block formatting
    /// context root (CSS Multi-column 1 §2). Its content is laid out in
    /// one column.
    pub multicol: (bool, bool),
    /// `column-width` in px (`None`: `auto`).
    pub column_width: Option<f32>,
    /// `column-count` (`None`: `auto`).
    pub column_count: Option<u32>,
    /// `column-gap: normal`: 1em in a multi-column container.
    pub column_gap_normal: bool,
    /// `column-rule`: width (0 when the style draws nothing), style and
    /// colour.
    pub column_rule: (f32, chrominos_css::properties::BorderStyle, Rgba),
    /// `column-fill: balance` (the initial value).
    pub column_balance: bool,
    /// `break-inside: avoid` (and its variants).
    pub break_inside_avoid: bool,
    /// `orphans` and `widows` (inherited).
    pub orphans_widows: (u16, u16),
    /// `column-span: all`.
    pub column_span_all: bool,
    /// `break-before` / `break-after` force a column break.
    pub break_column: (bool, bool),
    /// `word-spacing` in px (inherited).
    pub word_spacing: f32,
    /// `letter-spacing` in px (inherited).
    pub letter_spacing: f32,
    /// `-webkit-line-clamp` (`None` = `none`).
    pub line_clamp: Option<u32>,
    /// Whether the box clamps its lines: `display: -webkit-box` (or
    /// `-webkit-inline-box`), `-webkit-box-orient: vertical` and a
    /// `-webkit-line-clamp`, which Chrome computes to `flow-root` (or
    /// `inline-block`) and lays out as a block container.
    pub clamps: bool,
    /// The `-webkit-box-*` properties (the 2009 flexbox draft).
    pub legacy_box: LegacyBox,
    /// `content-visibility: hidden`: the box is laid out as if empty.
    pub content_hidden: bool,
    /// `font-variant-caps: small-caps` (inherited).
    pub small_caps: bool,
    /// `counter-reset`, `counter-increment` and `counter-set` (CSS Lists 3
    /// §4): counter names and values, in order.
    pub counter_reset: Vec<(String, i32)>,
    #[allow(missing_docs)]
    pub counter_increment: Vec<(String, i32)>,
    #[allow(missing_docs)]
    pub counter_set: Vec<(String, i32)>,
    /// `aspect-ratio`: `(auto, width / height)`; `None` is plain `auto`.
    /// With the `auto` flag a replaced element that has a natural ratio
    /// keeps it.
    pub aspect_ratio: Option<(bool, f32)>,
    /// `caption-side: bottom` (inherited): a table caption with it is
    /// placed below the table's rows.
    pub caption_bottom: bool,
    /// `fill` (inherited; `currentcolor` kept, resolved at use).
    pub fill: chrominos_css::properties::SvgPaint,
    /// `stroke` (inherited).
    pub stroke: chrominos_css::properties::SvgPaint,
    /// `stroke-width` (inherited; percentages of the viewport diagonal are
    /// not resolved, they apply to SVG user space).
    pub stroke_width: LengthPercentage,
    /// `container-type`.
    pub container_type: chrominos_css::properties::ContainerType,
    /// `container-name` (empty for `none`).
    pub container_name: Arc<[String]>,
    /// `appearance`.
    pub appearance: Appearance,
    /// Whether `resize` is not `none` (a scroll container then shows a
    /// resize grip).
    pub resizable: bool,
    /// Whether an author rule set the background (a styled form control
    /// loses its native look).
    pub author_background: bool,
    /// Whether an author rule set any border or border-radius longhand.
    pub author_border: bool,
    /// Whether the box is a flex or grid item (its parent's `display` is
    /// flex or grid and it is not absolutely positioned): `z-index` then
    /// applies even when it is `static` (CSS Flexbox 1 §4.3, Grid 2 §9.5).
    pub flex_or_grid_item: bool,
    /// `transform` (empty = `none`).
    pub transform: Arc<[TransformOp]>,
    /// `transform-origin` (x, y), relative to the border box.
    pub transform_origin: (LengthPercentage, LengthPercentage),
    /// `border-*-radius` (horizontal, vertical), corners top-left,
    /// top-right, bottom-right, bottom-left. Percentages refer to the
    /// border box's width / height.
    pub border_radius: [(LengthPercentage, LengthPercentage); 4],
}

/// Intrinsic sizing keywords (CSS Sizing 3 §3.1) on the sizes other than
/// `width`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub struct SizeKeywords {
    pub height: Option<chrominos_css::properties::SizeKeyword>,
    pub min_width: Option<chrominos_css::properties::SizeKeyword>,
    pub max_width: Option<chrominos_css::properties::SizeKeyword>,
    pub min_height: Option<chrominos_css::properties::SizeKeyword>,
    pub max_height: Option<chrominos_css::properties::SizeKeyword>,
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
    /// x, y and a z in px.
    Translate3d(LengthPercentage, LengthPercentage, f32),
    Scale3d(f32, f32, f32),
    /// About the axis (x, y, z), radians.
    Rotate3d(f32, f32, f32, f32),
    /// The distance in px; infinite for `none`.
    Perspective(f32),
    /// Column-major, as `matrix3d()` writes it.
    Matrix3d([f32; 16]),
}

/// A 4×4 transform matrix, column-major as `matrix3d()` lists it: entry
/// `c * 4 + r` is row `r` of column `c`, so a 2-D `matrix(a, b, c, d, e,
/// f)` is `[a, b, 0, 0, c, d, 0, 0, 0, 0, 1, 0, e, f, 0, 1]`.
pub type Matrix4 = [f32; 16];

/// The identity [`Matrix4`].
pub const IDENTITY4: Matrix4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// `a · b`: `b` applied first.
#[must_use]
pub fn mat4_mul(a: &Matrix4, b: &Matrix4) -> Matrix4 {
    std::array::from_fn(|i| {
        let (c, r) = (i / 4, i % 4);
        (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum()
    })
}

/// Whether a [`Matrix4`] is a 2-D affine matrix (CSS Transforms 2 §5.1:
/// what `matrix()` can write).
#[must_use]
pub fn mat4_is_2d(m: &Matrix4) -> bool {
    [2, 3, 6, 7, 8, 9, 11, 14].iter().all(|&i| m[i] == 0.0) && m[10] == 1.0 && m[15] == 1.0
}

impl TransformOp {
    /// The function's matrix for a reference box of `w` × `h` px (CSS
    /// Transforms 2 §12: the mathematical descriptions).
    #[must_use]
    pub fn matrix(&self, w: f32, h: f32) -> Matrix4 {
        let affine = |a: f32, b: f32, c: f32, d: f32, e: f32, f: f32| [a, b, 0.0, 0.0, c, d, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, e, f, 0.0, 1.0];
        // Exact at multiples of 90°, as Chrome's are, so `rotateY(180deg)`
        // has no stray 1e-8 terms.
        let sin_cos = |a: f32| {
            let quarter = a / std::f32::consts::FRAC_PI_2;
            if (quarter - quarter.round()).abs() < 1e-6 {
                match (quarter.round() as i64).rem_euclid(4) {
                    0 => (0.0, 1.0),
                    1 => (1.0, 0.0),
                    2 => (0.0, -1.0),
                    _ => (-1.0, 0.0),
                }
            } else {
                a.sin_cos()
            }
        };
        match *self {
            Self::Matrix([a, b, c, d, e, f]) => affine(a, b, c, d, e, f),
            Self::Translate(x, y) => affine(1.0, 0.0, 0.0, 1.0, x.resolve(w), y.resolve(h)),
            Self::Scale(x, y) => affine(x, 0.0, 0.0, y, 0.0, 0.0),
            Self::Rotate(a) => {
                let (sin, cos) = sin_cos(a);
                affine(cos, sin, -sin, cos, 0.0, 0.0)
            }
            Self::Skew(x, y) => affine(1.0, y.tan(), x.tan(), 1.0, 0.0, 0.0),
            Self::Translate3d(x, y, z) => {
                let mut m = IDENTITY4;
                m[12] = x.resolve(w);
                m[13] = y.resolve(h);
                m[14] = z;
                m
            }
            Self::Scale3d(x, y, z) => {
                let mut m = IDENTITY4;
                m[0] = x;
                m[5] = y;
                m[10] = z;
                m
            }
            Self::Rotate3d(x, y, z, a) => {
                let len = (x * x + y * y + z * z).sqrt();
                if len == 0.0 || !len.is_finite() {
                    return IDENTITY4;
                }
                let (x, y, z) = (x / len, y / len, z / len);
                // sin(a/2)·cos(a/2) and sin²(a/2), from a's own sine and cosine.
                let (sin, cos) = sin_cos(a);
                let sc = sin / 2.0;
                let sq = (1.0 - cos) / 2.0;
                [
                    1.0 - 2.0 * (y * y + z * z) * sq,
                    2.0 * (x * y * sq + z * sc),
                    2.0 * (x * z * sq - y * sc),
                    0.0,
                    2.0 * (x * y * sq - z * sc),
                    1.0 - 2.0 * (x * x + z * z) * sq,
                    2.0 * (y * z * sq + x * sc),
                    0.0,
                    2.0 * (x * z * sq + y * sc),
                    2.0 * (y * z * sq - x * sc),
                    1.0 - 2.0 * (x * x + y * y) * sq,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    1.0,
                ]
            }
            Self::Perspective(d) => {
                let mut m = IDENTITY4;
                if d.is_finite() {
                    // A distance under 1px is 1px (Transforms 2 §12).
                    m[11] = -1.0 / d.max(1.0);
                }
                m
            }
            Self::Matrix3d(m) => m,
        }
    }
}

/// The matrix of a transform list, first function outermost (CSS
/// Transforms 1 §6), percentages of a `w` × `h` reference box.
#[must_use]
pub fn transform_matrix4(ops: &[TransformOp], w: f32, h: f32) -> Matrix4 {
    ops.iter().fold(IDENTITY4, |m, op| mat4_mul(&m, &op.matrix(w, h)))
}

/// An element's custom properties: its parent's map itself when it
/// declares none. Sites define hundreds on the root, which every element
/// inherits, so two styles' maps are compared by identity first, then
/// value by value the same way (a restyled element's unchanged values are
/// still its parent's).
#[derive(Clone, Debug, Default)]
pub struct CustomProperties(Arc<CustomMap>);

/// Custom property values by interned id.
pub type CustomMap = HashMap<u32, chrominos_css::custom::CustomValue, std::hash::BuildHasherDefault<IdHasher>>;

/// Custom property ids are small interned integers: one multiply mixes
/// them well enough. SipHash cost more than the lookups it served when
/// an element copies the hundreds of properties a site sets on the root.
#[derive(Default)]
pub struct IdHasher(u64);

impl std::hash::Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(8) ^ u64::from(b)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
    }
    fn write_u32(&mut self, v: u32) {
        self.0 = (self.0 ^ u64::from(v)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

impl CustomProperties {
    /// A map of an element that declares custom properties.
    #[must_use]
    pub fn new(map: CustomMap) -> Self {
        Self(Arc::new(map))
    }
}

impl std::ops::Deref for CustomProperties {
    type Target = CustomMap;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl PartialEq for CustomProperties {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || self.0.len() == other.0.len() && self.0.iter().all(|(k, v)| other.0.get(k).is_some_and(|w| Arc::ptr_eq(v, w) || v == w))
    }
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
            custom_properties: CustomProperties::default(),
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
            overflow_wrap: OverflowWrap::Normal,
            list_style_type: ListStyleType::Disc,
            visibility: Visibility::Visible,
            own_visibility: Visibility::Visible,
            pointer_events: PointerEvents::Auto,
            applied_text_decorations: TextDecorationLine::NONE,
            text_decoration_color: Rgba::BLACK,
            display: Display::Inline,
            positioned_from_inline: false,
            background_color: Rgba::TRANSPARENT,
            background_image: Arc::from([]),
            background_clip: Arc::from([BgBox::BorderBox]),
            background_origin: Arc::from([BgBox::PaddingBox]),
            background_layers: ImageLayers::default(),
            mask: ImageLayers::default(),
            margin: [LengthPercentageAuto::Px(0.0); 4],
            padding: [LengthPercentage::ZERO; 4],
            border_width: [0.0; 4],
            border_style: [BorderStyle::None; 4],
            border_color: [Rgba::BLACK; 4],
            border_color_current: [true; 4],
            width: LengthPercentageAuto::Auto,
            height: LengthPercentageAuto::Auto,
            min_width: LengthPercentageAuto::Auto,
            min_height: LengthPercentageAuto::Auto,
            max_width: LengthPercentageAuto::Auto,
            max_height: LengthPercentageAuto::Auto,
            box_sizing: BoxSizing::ContentBox,
            overflow_anchor_none: false,
            object_fit: 0,
            object_position: (LengthPercentage::Percent(50.0), LengthPercentage::Percent(50.0)),
            box_shadow: Arc::from([]),
            text_decoration_line: TextDecorationLine::NONE,
            float: Float::None,
            clear: Clear::None,
            content: chrominos_css::properties::Content::Normal,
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
            justify_items: ItemAlignment::Normal,
            justify_self: ItemAlignment::Auto,
            grid_template_columns: Arc::new(GridTrackList::default()),
            grid_template_rows: Arc::new(GridTrackList::default()),
            grid_template_areas: None,
            grid_auto_columns: Arc::from([GridTrackSize::auto()]),
            grid_auto_rows: Arc::from([GridTrackSize::auto()]),
            grid_auto_flow: chrominos_css::grid::AutoFlow::default(),
            grid_placement: Arc::new(Default::default()),
            row_gap: LengthPercentage::ZERO,
            column_gap: LengthPercentage::ZERO,
            border_spacing: (0.0, 0.0),
            border_collapse: BorderCollapse::Separate,
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            opacity: 1.0,
            transition_property: Arc::from(["all".to_owned()]),
            transition_duration: Arc::from([0.0]),
            transition_delay: Arc::from([0.0]),
            transition_timing_function: Arc::from([chrominos_css::properties::Easing::EASE]),
            animation_name: Arc::from(["none".to_owned()]),
            animation_duration: Arc::from([0.0]),
            animation_delay: Arc::from([0.0]),
            animation_timing_function: Arc::from([chrominos_css::properties::Easing::EASE]),
            animation_iteration_count: Arc::from([1.0]),
            animation_direction: Arc::from(["normal".to_owned()]),
            animation_fill_mode: Arc::from(["none".to_owned()]),
            animation_play_state: Arc::from(["running".to_owned()]),
            clip: None,
            clip_path: None,
            width_keyword: None,
            size_keywords: SizeKeywords::default(),
            aspect_ratio: None,
            multicol: (false, false),
            column_width: None,
            column_count: None,
            column_gap_normal: true,
            column_rule: (3.0, chrominos_css::properties::BorderStyle::None, Rgba::BLACK),
            column_balance: true,
            break_inside_avoid: false,
            orphans_widows: (2, 2),
            column_span_all: false,
            break_column: (false, false),
            word_spacing: 0.0,
            letter_spacing: 0.0,
            line_clamp: None,
            clamps: false,
            legacy_box: LegacyBox::default(),
            content_hidden: false,
            small_caps: false,
            counter_reset: Vec::new(),
            counter_increment: Vec::new(),
            counter_set: Vec::new(),
            caption_bottom: false,
            fill: chrominos_css::properties::SvgPaint::Color(chrominos_css::Color::Rgba(chrominos_css::Rgba { r: 0, g: 0, b: 0, a: 255 })),
            stroke: chrominos_css::properties::SvgPaint::None,
            stroke_width: LengthPercentage::Px(1.0),
            container_type: chrominos_css::properties::ContainerType::Normal,
            container_name: Arc::from([]),
            appearance: Appearance::None,
            resizable: false,
            author_background: false,
            author_border: false,
            flex_or_grid_item: false,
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
            custom_properties: self.custom_properties.clone(),
            color: self.color,
            font_family: Arc::clone(&self.font_family),
            font_size: self.font_size,
            font_size_keyword: self.font_size_keyword,
            font_weight: self.font_weight,
            font_style: self.font_style,
            line_height: self.line_height,
            text_align: self.text_align,
            text_transform: self.text_transform,
            small_caps: self.small_caps,
            orphans_widows: self.orphans_widows,
            word_spacing: self.word_spacing,
            letter_spacing: self.letter_spacing,
            white_space: self.white_space,
            overflow_wrap: self.overflow_wrap,
            list_style_type: self.list_style_type,
            visibility: self.visibility,
            own_visibility: self.visibility,
            pointer_events: self.pointer_events,
            border_spacing: self.border_spacing,
            border_collapse: self.border_collapse,
            caption_bottom: self.caption_bottom,
            applied_text_decorations: self.applied_text_decorations,
            text_decoration_color: self.text_decoration_color,
            fill: self.fill.clone(),
            stroke: self.stroke.clone(),
            stroke_width: self.stroke_width,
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

    /// `z-index` where it applies: on positioned boxes and on flex and
    /// grid items (CSS 2 §9.9.1, Flexbox 1 §4.3, Grid 2 §9.5); `None`
    /// for `auto` and where it does not apply.
    #[must_use]
    pub fn used_z_index(&self) -> Option<i32> {
        if self.is_positioned() || self.flex_or_grid_item { self.z_index } else { None }
    }

    /// Whether the box forms a stacking context (CSS 2 Appendix E with
    /// CSS Color 4 §3.2): a `z-index` that applies, `opacity` < 1, a
    /// transform or a mask.
    #[must_use]
    pub fn creates_stacking_context(&self) -> bool {
        self.used_z_index().is_some() || self.opacity < 1.0 || self.has_transform() || self.mask.any() || self.clip_path.is_some()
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

    /// Whether the box is a flex container (`-webkit-box` too, which
    /// Chrome lays out with its flexbox code).
    #[must_use]
    pub fn is_flex_container(&self) -> bool {
        matches!(self.display, Display::Flex | Display::InlineFlex | Display::WebkitBox | Display::WebkitInlineBox)
    }

    /// Whether the box is a `-webkit-box` (or `-webkit-inline-box`).
    #[must_use]
    pub fn is_legacy_box(&self) -> bool {
        matches!(self.display, Display::WebkitBox | Display::WebkitInlineBox)
    }

    /// Whether the box is a grid container (CSS Grid 1 §5).
    #[must_use]
    pub fn is_grid_container(&self) -> bool {
        matches!(self.display, Display::Grid | Display::InlineGrid)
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

/// `-webkit-box-pack`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[allow(missing_docs)]
pub enum BoxPack {
    #[default]
    Start,
    End,
    Center,
    Justify,
}

/// `-webkit-box-align`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[allow(missing_docs)]
pub enum BoxAlign {
    #[default]
    Stretch,
    Start,
    End,
    Center,
    Baseline,
}

/// The `-webkit-box-*` properties: how a `-webkit-box` lays out its
/// children (Chrome maps them onto flexbox: orient and direction onto
/// `flex-direction`, pack onto `justify-content`, align onto
/// `align-items`, flex onto both `flex-grow` and `flex-shrink`, the
/// ordinal group onto `order`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegacyBox {
    /// `-webkit-box-orient: vertical`.
    pub vertical: bool,
    /// `-webkit-box-direction: reverse`.
    pub reverse: bool,
    #[allow(missing_docs)]
    pub pack: BoxPack,
    #[allow(missing_docs)]
    pub align: BoxAlign,
    /// `-webkit-box-flex`.
    pub flex: f32,
    /// `-webkit-box-ordinal-group`.
    pub ordinal_group: u32,
}

impl Default for LegacyBox {
    fn default() -> Self {
        Self { vertical: false, reverse: false, pack: BoxPack::Start, align: BoxAlign::Stretch, flex: 0.0, ordinal_group: 1 }
    }
}
