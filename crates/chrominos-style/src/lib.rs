//! # chrominos-style
//!
//! Style resolution: given a DOM and stylesheets, compute every element's
//! [`ComputedStyle`]. Counterpart of Blink's `core/css/resolver`
//! (`StyleResolver`, `StyleCascade`) and `core/style/ComputedStyle`.
//!
//! ```
//! use chrominos_css::{MediaEnvironment, Stylesheet};
//! use chrominos_dom::Document;
//! use chrominos_style::{StyleContext, compute_styles};
//!
//! let mut doc = Document::new();
//! let html = doc.create_element("html", vec![]);
//! doc.append_child(doc.root(), html);
//! let sheets = [std::sync::Arc::new(Stylesheet::parse("html { color: red }"))];
//! let ctx = StyleContext {
//!     author_sheets: &sheets,
//!     viewport: MediaEnvironment { width: 800.0, height: 600.0, print: false },
//!     scripting: false,
//!     undisplayed: false,
//!     container_sizes: None,
//!     animated_visibility: None,
//! };
//! let styles = compute_styles(&doc, &ctx);
//! assert_eq!(styles.get(html).unwrap().color, chrominos_css::Rgba::rgb(255, 0, 0));
//! ```

pub mod cascade;
pub mod computed;
mod dom_adapter;

pub use cascade::{
    Generated, StyleCache, StyleContext, StyleMap, compute_styles, compute_styles_cached, keyframe_style, user_agent_stylesheet,
};
pub use computed::{
    Appearance, BgBox, BgSize, CalcExpr, ComputedGradient, ComputedImage, ComputedStyle, ContentAlignment, FlexDirection, FlexWrap,
    GradientShape, GridTrackList, GridTrackSize, ImageLayers, ItemAlignment, LengthPercentage, LengthPercentageAuto, LineHeight,
    LinearDirection, Matrix4, Overflow, OverflowWrap, Position, RadialExtent, SizeKeywords, TransformOp, VerticalAlign, IDENTITY4, mat4_is_2d, mat4_mul,
    transform_matrix4,
};
pub use dom_adapter::{DomElement, SiblingIndices};
