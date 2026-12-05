//! # chrominos-css
//!
//! CSS syntax and values, independent of the DOM:
//!
//! | module | responsibility | Blink counterpart |
//! |---|---|---|
//! | [`tokenizer`] | CSS Syntax §4 tokens | `css/parser/css_tokenizer` |
//! | [`parser`] | rules, at-rules, declaration blocks | `css/parser/css_parser_impl` |
//! | [`selectors`] | selector parsing, specificity, matching | `css/selector_checker` |
//! | [`values`] | colours, lengths, percentages | `css/css_primitive_value` |
//! | [`properties`] | typed longhands, shorthand expansion | `css/properties/` |
//! | [`media`] | media query evaluation | `css/media_query_evaluator` |
//!
//! ```
//! use chrominos_css::Stylesheet;
//! let sheet = Stylesheet::parse("h1, .title { color: #333; margin: 0 auto }");
//! assert_eq!(sheet.rules.len(), 1);
//! ```

mod color_names;
pub mod media;
pub mod parser;
pub mod properties;
pub mod selectors;
pub mod tokenizer;
pub mod values;

pub use media::{MediaEnvironment, MediaQueryList};
pub use parser::{CssRule, StyleRule, Stylesheet, parse_declaration_list};
pub use properties::{Declaration, DeclaredValue, PropertyId, PropertyValue, Side};
pub use selectors::{Element, Selector, Specificity};
pub use values::{Color, Length, LengthPercentage, LengthPercentageAuto, Rgba};
