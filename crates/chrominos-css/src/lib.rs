//! # chrominos-css
//!
//! CSS syntax and values, independent of the DOM:
//!
//! | module | responsibility | Blink counterpart |
//! |---|---|---|
//! | [`tokenizer`] | CSS Syntax §4 tokens | `css/parser/css_tokenizer` |
//! | [`parser`] | rules, at-rules, declaration blocks | `css/parser/css_parser_impl` |
//! | [`selectors`] | selector parsing, specificity, matching | `css/selector_checker` |
//! | [`calc`] | `calc()`, `min()`, `max()`, `clamp()` | `css/css_math_expression_node` |
//! | [`custom`] | custom properties, `var()` substitution | `css/css_variable_data` |
//! | [`font_face`] | `@font-face` descriptors | `css/css_font_face_rule` |
//! | [`values`] | colours, lengths, percentages | `css/css_primitive_value` |
//! | [`properties`] | typed longhands, shorthand expansion | `css/properties/` |
//! | [`media`] | media query evaluation | `css/media_query_evaluator` |
//!
//! ```
//! use chrominos_css::Stylesheet;
//! let sheet = Stylesheet::parse("h1, .title { color: #333; margin: 0 auto }");
//! assert_eq!(sheet.rules.len(), 1);
//! ```

pub mod hash;
pub mod background;
pub mod calc;
mod color_names;
pub mod container;
pub mod cssom;
pub mod grid;
pub use color_names::lookup as named_color;
pub mod custom;
pub mod font_face;
pub mod media;
pub mod parser;
pub mod properties;
pub mod selectors;
pub mod supports;
pub mod tokenizer;
pub mod values;

pub use container::{ContainerCondition, ContainerSize};
pub use font_face::{FontFaceRule, FontFaceSource};
pub use media::{MediaEnvironment, MediaQueryList};
pub use parser::{CssRule, Keyframe, Keyframes, StyleRule, Stylesheet, parse_declaration_list};
pub use properties::{Declaration, DeclaredValue, PropertyId, PropertyValue, Side};
pub use selectors::{AncestorFilter, BucketKey, ContextFeatures, Element, HasReads, PlaceFeatures, Selector, Specificity};
pub use values::{Color, Length, LengthPercentage, LengthPercentageAuto, Rgba};
