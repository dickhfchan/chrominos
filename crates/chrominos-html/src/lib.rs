//! # chrominos-html
//!
//! HTML parsing: a WHATWG-style [`tokenizer`] and a simplified
//! [`tree_builder`] that produce a [`chrominos_dom::Document`].
//!
//! Corresponds to Blink's `third_party/blink/renderer/core/html/parser`.
//!
//! ```
//! let doc = chrominos_html::parse("<!doctype html><title>Hi</title><p>Hello");
//! let body = doc.body().unwrap();
//! assert_eq!(doc.text_content(body), "Hello");
//! ```

pub mod entities;
pub mod tokenizer;
pub mod tree_builder;

pub use tokenizer::{Token, Tokenizer};
pub use tree_builder::{TreeBuilder, VOID_ELEMENTS};

use chrominos_dom::Document;

/// Parses a complete HTML document.
///
/// Never fails: like a browser, the parser recovers from any malformed input.
#[must_use]
pub fn parse(src: &str) -> Document {
    TreeBuilder::new().parse(src)
}
