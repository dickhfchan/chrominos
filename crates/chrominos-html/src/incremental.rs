//! A parser that stops at scripts and takes input written while stopped.
//!
//! The HTML parser (HTML §13.2) pauses after each `</script>` so the script
//! runs with the document parsed up to it, and `document.write` inserts
//! text at the *insertion point* (just after that end tag) which the
//! parser then reads before the rest of the input. [`IncrementalParser`]
//! keeps the input as one string; writes are spliced into it and the
//! tokenizer is rebuilt over it from its saved [`TokenizerState`].
//!
//! The document is lent out between steps: [`IncrementalParser::pump`]
//! takes it, adds tokens to it and gives it back, so script can read and
//! change it while the parser waits.
//!
//! Corresponds to Blink's `HTMLDocumentParser` and its insertion point
//! (`HTMLInputStream`).

use crate::tokenizer::{Token, Tokenizer, TokenizerState};
use crate::tree_builder::TreeBuilder;
use chrominos_dom::{Document, NodeId};

/// Why [`IncrementalParser::pump`] returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pause {
    /// A `</script>` closed this script element: run it, then pump again.
    Script(NodeId),
    /// The parser reached the limit it was given (the insertion point), or
    /// the end of input of a document that is still open for writing.
    Waiting,
    /// The end of the input (the document has been finished).
    End,
}

/// An HTML parser driven token by token, with an insertion point.
pub struct IncrementalParser {
    builder: TreeBuilder,
    src: String,
    tokenizer: TokenizerState,
    /// Insertion points (byte offsets into `src`), innermost last: each
    /// running parser-blocking script has one, just after its end tag.
    insertion_points: Vec<usize>,
    /// Whether all input has arrived (`false` after `document.open` until
    /// `document.close`).
    closed: bool,
    finished: bool,
}

impl IncrementalParser {
    /// Whether the parser will still insert into or past `node`.
    #[must_use]
    pub fn holds(&self, node: chrominos_dom::NodeId) -> bool {
        !self.finished && self.builder.holds(node)
    }

    /// A parser for a whole document's source.
    #[must_use]
    pub fn new(src: &str, scripting: bool) -> Self {
        let tokenizer = Tokenizer::new("").with_scripting(scripting).state();
        Self { builder: TreeBuilder::new().with_scripting(scripting), src: src.to_owned(), tokenizer, insertion_points: Vec::new(), closed: true, finished: false }
    }

    /// A parser for a whole document's source that builds under `root`, a
    /// node of the document it is given standing for the document (a
    /// frame's document held in its parent's tree).
    #[must_use]
    pub fn with_root(src: &str, scripting: bool, root: NodeId) -> Self {
        let mut p = Self::new(src, scripting);
        p.builder.set_root(root);
        p
    }

    /// A script-created parser (`document.open`, HTML §3.5.1): no input
    /// yet, and open until [`IncrementalParser::close`].
    #[must_use]
    pub fn open(scripting: bool) -> Self {
        let mut p = Self::new("", scripting);
        p.closed = false;
        p.insertion_points.push(0);
        p
    }

    /// A script-created parser (see [`IncrementalParser::open`]) that
    /// builds under `root` (see [`IncrementalParser::with_root`]).
    #[must_use]
    pub fn open_with_root(scripting: bool, root: NodeId) -> Self {
        let mut p = Self::open(scripting);
        p.builder.set_root(root);
        p
    }

    /// Where in the source the text of the script the parser just stopped
    /// after (`text`, ending at its end tag) begins: its line and column
    /// (0-based, the column in UTF-16 code units), as a script's location
    /// in its document for its errors and stacks (HTML §8.1.3.4 "create a
    /// classic script" with the element's position). `None` if the text is
    /// not there as is.
    #[must_use]
    pub fn script_position(&self, text: &str) -> Option<(u32, u32)> {
        let before = self.src.get(..self.tokenizer.pos)?;
        let end = before.rfind("</")?;
        let start = end.checked_sub(text.len()).filter(|&s| before.get(s..end) == Some(text))?;
        let head = &before[..start];
        let line = head.bytes().filter(|&b| b == b'\n').count();
        let col = head.rfind('\n').map_or(head, |i| &head[i + 1..]).encode_utf16().count();
        Some((u32::try_from(line).ok()?, u32::try_from(col).ok()?))
    }

    /// Whether the parser builds under a node of its own (see
    /// [`IncrementalParser::with_root`]).
    #[must_use]
    pub fn has_root(&self) -> bool {
        self.builder.has_root()
    }

    /// Whether the parser has finished the document.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Whether a start tag is left in the input: the parser still has
    /// elements to add (end tags, text and comments after the last one
    /// add nothing that shows).
    #[must_use]
    pub fn has_start_tags_left(&self) -> bool {
        !self.finished && self.src.as_bytes().get(self.tokenizer.pos..).is_some_and(|rest| rest.windows(2).any(|w| w[0] == b'<' && w[1].is_ascii_alphabetic()))
    }

    /// Whether `document.write` has somewhere to put text (HTML §8.4.3:
    /// the insertion point is defined).
    #[must_use]
    pub fn has_insertion_point(&self) -> bool {
        !self.finished && !self.insertion_points.is_empty()
    }

    /// Sets the insertion point just before the next input character (a
    /// script is about to run), remembering the one before.
    pub fn push_insertion_point(&mut self) {
        self.insertion_points.push(self.tokenizer.pos);
    }

    /// Restores the insertion point the last push replaced.
    pub fn pop_insertion_point(&mut self) {
        self.insertion_points.pop();
    }

    /// The current insertion point.
    #[must_use]
    pub fn insertion_point(&self) -> Option<usize> {
        if self.finished { None } else { self.insertion_points.last().copied() }
    }

    /// Inserts `text` at the insertion point (which moves past it).
    /// Returns `false`, doing nothing, without an insertion point.
    pub fn write(&mut self, text: &str) -> bool {
        let Some(&at) = self.insertion_points.last() else { return false };
        if self.finished {
            return false;
        }
        self.src.insert_str(at, text);
        // Insertion points at or after `at` (the current one, and outer
        // ones further on) move with the text after them.
        for ip in &mut self.insertion_points {
            if *ip >= at {
                *ip += text.len();
            }
        }
        true
    }

    /// No more input will come (`document.close`).
    pub fn close(&mut self) {
        self.closed = true;
        self.insertion_points.clear();
    }

    /// Parses into `doc` until a script ends, the insertion point (when
    /// `to_insertion_point`) or the end of input. `doc` must be the
    /// document this parser has been building.
    pub fn pump(&mut self, doc: &mut Document, to_insertion_point: bool) -> Pause {
        if self.finished {
            return Pause::End;
        }
        let limit = if to_insertion_point { self.insertion_points.last().copied() } else { None };
        self.builder.swap_document(doc);
        let pause = self.run(limit);
        if pause == Pause::End {
            self.builder.finish_in_place();
            self.finished = true;
        }
        self.builder.swap_document(doc);
        pause
    }

    fn run(&mut self, limit: Option<usize>) -> Pause {
        let end = limit.unwrap_or(self.src.len()).min(self.src.len());
        loop {
            if self.tokenizer.pos >= end {
                return if limit.is_none() && self.closed { Pause::End } else { Pause::Waiting };
            }
            let view = &self.src[..end];
            let before = self.tokenizer.clone();
            let mut t = Tokenizer::resume(view, before.clone());
            let Some(tok) = t.next_token() else {
                return if limit.is_none() && self.closed { Pause::End } else { Pause::Waiting };
            };
            let after = t.state();
            // A token cut off by the limit is left for when more input
            // comes: a tag or comment without its `>`, the text of a
            // `<script>` whose end tag is not there yet, a lone `<`. Text
            // may stop anywhere.
            if after.pos >= end && (limit.is_some() || !self.closed) && !complete(&tok, &before, &self.src[before.pos..after.pos]) {
                return Pause::Waiting;
            }
            self.tokenizer = after;
            let script_end = matches!(&tok, Token::EndTag { name } if name == "script");
            let current = self.builder.current_node();
            self.builder.process_token(tok);
            if script_end && self.builder.current_node() != current && is_script(&self.builder, current) {
                return Pause::Script(current);
            }
        }
    }
}

/// Whether `tok`, which ends at the end of the available input, would be
/// the same token with more input after it.
fn complete(tok: &Token, before: &TokenizerState, raw: &str) -> bool {
    match tok {
        _ if before.in_text_element() => false,
        // A lone `<` may start a tag; a reference may be cut short.
        Token::Text(_) => !raw.starts_with('<') && raw.rfind('&').is_none_or(|i| raw[i..].contains(';')),
        Token::Comment(_) => raw.ends_with("-->"),
        _ => raw.ends_with('>'),
    }
}

fn is_script(builder: &TreeBuilder, n: NodeId) -> bool {
    builder.local_name_of(n) == "script"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(doc: &Document) -> String {
        fn walk(doc: &Document, n: NodeId, out: &mut String) {
            for c in doc.children(n) {
                if let Some(e) = doc.node(c).as_element() {
                    out.push_str(&format!("<{}>", e.local_name));
                    walk(doc, c, out);
                    out.push_str(&format!("</{}>", e.local_name));
                } else if let Some(t) = doc.node(c).as_text() {
                    out.push_str(t);
                }
            }
        }
        let mut s = String::new();
        walk(doc, doc.root(), &mut s);
        s
    }

    #[test]
    fn knows_whether_elements_are_left_to_parse() {
        let mut p = IncrementalParser::new("<head><script>1</script></head><body><p>x</p><script>2</script>\n</body></html>\n", true);
        let mut doc = Document::new();
        assert!(p.has_start_tags_left());
        assert!(matches!(p.pump(&mut doc, false), Pause::Script(_)));
        assert!(p.has_start_tags_left(), "the body is still to come");
        assert!(matches!(p.pump(&mut doc, false), Pause::Script(_)));
        assert!(!p.has_start_tags_left(), "only end tags and whitespace remain");
        assert_eq!(p.pump(&mut doc, false), Pause::End);
        assert!(!p.has_start_tags_left());
    }

    #[test]
    fn stops_after_each_script_and_reads_writes_first() {
        let mut p = IncrementalParser::new("<body><script>1</script><p>after</p>", true);
        let mut doc = Document::new();
        let Pause::Script(s) = p.pump(&mut doc, false) else { panic!("no script") };
        assert_eq!(doc.text_content(s), "1");
        assert_eq!(html(&doc), "<html><head></head><body><script>1</script></body></html>");
        p.push_insertion_point();
        assert!(p.write("<div>"));
        assert_eq!(p.pump(&mut doc, true), Pause::Waiting);
        assert!(p.write("w"));
        assert_eq!(p.pump(&mut doc, true), Pause::Waiting);
        p.pop_insertion_point();
        assert_eq!(p.pump(&mut doc, false), Pause::End);
        assert_eq!(html(&doc), "<html><head></head><body><script>1</script><div>w<p>after</p></div></body></html>");
        assert!(!p.write("late"));
    }

    #[test]
    fn a_partial_tag_waits_for_the_rest() {
        let mut p = IncrementalParser::new("<body><script></script>z", true);
        let mut doc = Document::new();
        assert!(matches!(p.pump(&mut doc, false), Pause::Script(_)));
        p.push_insertion_point();
        p.write("<sp");
        assert_eq!(p.pump(&mut doc, true), Pause::Waiting);
        p.write("an>x");
        assert_eq!(p.pump(&mut doc, true), Pause::Waiting);
        assert!(html(&doc).ends_with("<span>x</span></body></html>"), "{}", html(&doc));
        p.pop_insertion_point();
        assert_eq!(p.pump(&mut doc, false), Pause::End);
        assert!(html(&doc).ends_with("<span>xz</span></body></html>"), "{}", html(&doc));
    }

    #[test]
    fn a_written_script_pauses_inside_the_write() {
        let mut p = IncrementalParser::new("<body><script></script>tail", true);
        let mut doc = Document::new();
        assert!(matches!(p.pump(&mut doc, false), Pause::Script(_)));
        p.push_insertion_point();
        p.write("A<script>inner</script>B");
        let Pause::Script(inner) = p.pump(&mut doc, true) else { panic!("no inner script") };
        assert_eq!(doc.text_content(inner), "inner");
        // The inner script writes at its own insertion point, before "B".
        p.push_insertion_point();
        p.write("C");
        assert_eq!(p.pump(&mut doc, true), Pause::Waiting);
        p.pop_insertion_point();
        assert_eq!(p.pump(&mut doc, true), Pause::Waiting);
        p.pop_insertion_point();
        assert_eq!(p.pump(&mut doc, false), Pause::End);
        assert!(html(&doc).ends_with("<script></script>A<script>inner</script>CBtail</body></html>"), "{}", html(&doc));
    }

    #[test]
    fn an_opened_document_waits_for_close() {
        let mut p = IncrementalParser::open(true);
        let mut doc = Document::new();
        p.write("<p>one");
        assert_eq!(p.pump(&mut doc, true), Pause::Waiting);
        p.write("</p>two");
        assert_eq!(p.pump(&mut doc, true), Pause::Waiting);
        p.close();
        assert_eq!(p.pump(&mut doc, false), Pause::End);
        assert_eq!(html(&doc), "<html><head></head><body><p>one</p>two</body></html>");
    }
}
