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
pub mod incremental;
pub mod tokenizer;
pub mod tree_builder;

pub use incremental::{IncrementalParser, Pause};
pub use tokenizer::{Token, Tokenizer, TokenizerState};
pub use tree_builder::{TreeBuilder, VOID_ELEMENTS};

use chrominos_dom::Document;

/// Parses a complete HTML document.
///
/// Never fails: like a browser, the parser recovers from any malformed input.
#[must_use]
pub fn parse(src: &str) -> Document {
    TreeBuilder::new().parse(src)
}

/// Parses a complete HTML document with the scripting flag set as given:
/// pass `true` when the document's scripts will run (HTML §13.2.3.5), so
/// `<noscript>` content stays inert raw text.
#[must_use]
pub fn parse_with_scripting(src: &str, scripting: bool) -> Document {
    TreeBuilder::new().with_scripting(scripting).parse(src)
}

/// Parses markup for `innerHTML` and friends: a document whose `<body>`
/// holds the nodes, with declarative shadow roots left as templates.
#[must_use]
pub fn parse_fragment_document(markup: &str) -> Document {
    TreeBuilder::new().with_scripting(true).for_fragment().parse(&format!("<body>{markup}"))
}
