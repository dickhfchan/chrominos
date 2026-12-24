//! HTML tokenizer.
//!
//! Implements the states of the [WHATWG tokenizer] needed for real-world
//! documents: data, tags with attributes (quoted / unquoted), self-closing
//! tags, comments, doctypes, bogus comments, character references, and the
//! RAWTEXT / RCDATA states used for `<style>`, `<script>`, `<title>` and
//! `<textarea>`.
//!
//! Instead of a literal one-state-per-function translation, each construct is
//! consumed by a small recursive-descent routine; the observable token stream
//! matches the spec for well-formed and commonly malformed input.
//!
//! [WHATWG tokenizer]: https://html.spec.whatwg.org/multipage/parsing.html#tokenization

use crate::entities;
use chrominos_dom::Attribute;

/// A token emitted by the [`Tokenizer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    /// `<!DOCTYPE name ...>`
    Doctype {
        /// Lower-cased doctype name.
        name: String,
        /// Its public and system identifiers, empty when missing.
        public_id: String,
        /// See `public_id`.
        system_id: String,
    },
    /// `<name attr=value ...>` or `<name/>`.
    StartTag {
        /// Lower-cased tag name.
        name: String,
        /// Attributes; duplicates are dropped (first one wins).
        attributes: Vec<Attribute>,
        /// Whether the tag ended in `/>`.
        self_closing: bool,
    },
    /// `</name>`.
    EndTag {
        /// Lower-cased tag name.
        name: String,
    },
    /// `<!-- ... -->`.
    Comment(String),
    /// A run of character data (references already decoded).
    Text(String),
}

/// Content model the tokenizer is currently in, switched by the tree builder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextMode {
    Data,
    /// Character references decoded, tags not recognised (title, textarea).
    RcData,
    /// Nothing decoded, tags not recognised (style, script, xmp...).
    RawText,
}

/// Where a [`Tokenizer`] is, so it can be rebuilt over a longer input
/// (`document.write` inserts text the parser has not reached yet).
#[derive(Clone, Debug)]
pub struct TokenizerState {
    /// Byte offset of the next input character.
    pub pos: usize,
    mode: TextMode,
    appropriate_end_tag: String,
    scripting: bool,
}

impl TokenizerState {
    /// Whether the tokenizer is inside a raw-text or RCDATA element (a
    /// `<script>` whose end tag it has not seen).
    #[must_use]
    pub fn in_text_element(&self) -> bool {
        self.mode != TextMode::Data
    }
}

/// Streaming HTML tokenizer over a `&str`.
pub struct Tokenizer<'a> {
    src: &'a str,
    pos: usize,
    mode: TextMode,
    /// The end tag that terminates RAWTEXT/RCDATA (e.g. `"style"`).
    appropriate_end_tag: String,
    /// The parser's scripting flag (HTML §13.2.3.5): when set,
    /// `<noscript>` content is raw text.
    scripting: bool,
}

impl<'a> Tokenizer<'a> {
    /// Creates a tokenizer at the start of `src`.
    #[must_use]
    pub fn new(src: &'a str) -> Self {
        Self { src, pos: 0, mode: TextMode::Data, appropriate_end_tag: String::new(), scripting: false }
    }

    /// A tokenizer over `src` continuing from `state` (taken from a
    /// tokenizer over a prefix-compatible input).
    #[must_use]
    pub fn resume(src: &'a str, state: TokenizerState) -> Self {
        Self { src, pos: state.pos, mode: state.mode, appropriate_end_tag: state.appropriate_end_tag, scripting: state.scripting }
    }

    /// Where this tokenizer is.
    #[must_use]
    pub fn state(&self) -> TokenizerState {
        TokenizerState { pos: self.pos, mode: self.mode, appropriate_end_tag: self.appropriate_end_tag.clone(), scripting: self.scripting }
    }

    /// Sets the scripting flag: when on, `<noscript>` content is tokenized
    /// as raw text (HTML §13.2.5.1, "RAWTEXT state").
    #[must_use]
    pub fn with_scripting(mut self, scripting: bool) -> Self {
        self.scripting = scripting;
        self
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn starts_with_ci(&self, s: &str) -> bool {
        self.rest().get(..s.len()).is_some_and(|p| p.eq_ignore_ascii_case(s))
    }

    fn skip_whitespace(&mut self) {
        while self.peek().is_some_and(is_html_whitespace) {
            self.bump();
        }
    }

    /// Called by the tree builder after emitting a start tag whose content is
    /// raw text (`<style>`, `<script>`, …).
    fn enter_text_mode_for(&mut self, tag: &str) {
        self.mode = match tag {
            "title" | "textarea" => TextMode::RcData,
            "style" | "script" | "xmp" | "iframe" | "noembed" | "noframes" => TextMode::RawText,
            // With the scripting flag on, `<noscript>` is a raw-text element
            // (§13.2.6.4.4, §13.2.6.4.7); off, its content is markup.
            "noscript" if self.scripting => TextMode::RawText,
            _ => return,
        };
        self.appropriate_end_tag = tag.to_owned();
    }

    /// Produces the next token, or `None` at end of input.
    pub fn next_token(&mut self) -> Option<Token> {
        if self.pos >= self.src.len() {
            return None;
        }
        match self.mode {
            TextMode::RawText | TextMode::RcData => Some(self.raw_text()),
            TextMode::Data => {
                if self.peek() == Some('<') {
                    if let Some(tok) = self.markup() {
                        if let Token::StartTag { name, self_closing: false, .. } = &tok {
                            self.enter_text_mode_for(&name.clone());
                        }
                        return Some(tok);
                    }
                    // A lone '<' that does not start markup is literal text.
                    self.bump();
                    let mut text = String::from("<");
                    text.push_str(&self.data_text());
                    return Some(Token::Text(text));
                }
                Some(Token::Text(self.data_text()))
            }
        }
    }

    /// Consumes character data up to the next `<`, decoding references.
    fn data_text(&mut self) -> String {
        let end = self.rest().find('<').map_or(self.src.len(), |i| self.pos + i);
        let raw = &self.src[self.pos..end];
        self.pos = end;
        entities::decode(raw, false)
    }

    /// RAWTEXT/RCDATA: everything up to `</appropriate-end-tag`.
    fn raw_text(&mut self) -> Token {
        let close = format!("</{}", self.appropriate_end_tag);
        let rest = self.rest();
        let lower = rest.to_ascii_lowercase();
        let mut search = 0;
        let end = loop {
            match lower[search..].find(&close) {
                Some(i) => {
                    let at = search + i;
                    // Must be followed by whitespace, '/', '>' or EOF.
                    let next = lower[at + close.len()..].chars().next();
                    if next.is_none_or(|c| is_html_whitespace(c) || c == '/' || c == '>') {
                        break at;
                    }
                    search = at + close.len();
                }
                None => break rest.len(),
            }
        };
        let raw = &rest[..end];
        self.pos += end;
        let decoded = if self.mode == TextMode::RcData { entities::decode(raw, false) } else { raw.to_owned() };
        self.mode = TextMode::Data;
        if decoded.is_empty() {
            // Immediately at the end tag: tokenize it normally.
            return self.next_token().unwrap_or(Token::Text(String::new()));
        }
        Token::Text(decoded)
    }

    /// At a `<`: tries to read a tag, comment or doctype. Returns `None` (and
    /// consumes nothing) when the `<` is just text.
    fn markup(&mut self) -> Option<Token> {
        let start = self.pos;
        self.bump(); // '<'
        match self.peek() {
            Some('!') => {
                self.bump();
                if self.rest().starts_with("--") {
                    self.pos += 2;
                    return Some(self.comment());
                }
                if self.starts_with_ci("doctype") {
                    self.pos += "doctype".len();
                    return Some(self.doctype());
                }
                Some(self.bogus_comment())
            }
            Some('/') => {
                self.bump();
                match self.peek() {
                    Some(c) if c.is_ascii_alphabetic() => {
                        let name = self.tag_name();
                        // Attributes on end tags are parsed and discarded.
                        let _ = self.attributes();
                        Some(Token::EndTag { name })
                    }
                    Some('>') => {
                        self.bump();
                        Some(Token::Text(String::new()))
                    }
                    _ => Some(self.bogus_comment()),
                }
            }
            Some('?') => Some(self.bogus_comment()),
            Some(c) if c.is_ascii_alphabetic() => {
                let name = self.tag_name();
                let (attributes, self_closing) = self.attributes();
                Some(Token::StartTag { name, attributes, self_closing })
            }
            _ => {
                self.pos = start;
                None
            }
        }
    }

    fn tag_name(&mut self) -> String {
        let mut name = String::new();
        while let Some(c) = self.peek() {
            if is_html_whitespace(c) || c == '/' || c == '>' {
                break;
            }
            name.push(c.to_ascii_lowercase());
            self.bump();
        }
        name
    }

    /// Parses attributes until `>` (consumed). Returns `(attrs, self_closing)`.
    fn attributes(&mut self) -> (Vec<Attribute>, bool) {
        let mut attrs: Vec<Attribute> = Vec::new();
        let mut self_closing = false;
        loop {
            self.skip_whitespace();
            match self.peek() {
                None => break,
                Some('>') => {
                    self.bump();
                    break;
                }
                Some('/') => {
                    self.bump();
                    if self.peek() == Some('>') {
                        self.bump();
                        self_closing = true;
                        break;
                    }
                }
                Some(_) => {
                    let mut name = String::new();
                    // The first character may be '=' (spec: part of the name).
                    if let Some(c) = self.bump() {
                        name.push(c.to_ascii_lowercase());
                    }
                    while let Some(c) = self.peek() {
                        if is_html_whitespace(c) || matches!(c, '/' | '>' | '=') {
                            break;
                        }
                        name.push(c.to_ascii_lowercase());
                        self.bump();
                    }
                    self.skip_whitespace();
                    let mut value = String::new();
                    if self.peek() == Some('=') {
                        self.bump();
                        self.skip_whitespace();
                        value = self.attribute_value();
                    }
                    if !attrs.iter().any(|a| a.name == name) {
                        attrs.push(Attribute { name, value });
                    }
                }
            }
        }
        (attrs, self_closing)
    }

    fn attribute_value(&mut self) -> String {
        match self.peek() {
            Some(q @ ('"' | '\'')) => {
                self.bump();
                let end = self.rest().find(q).map_or(self.src.len(), |i| self.pos + i);
                let raw = &self.src[self.pos..end];
                self.pos = (end + 1).min(self.src.len());
                entities::decode(raw, true)
            }
            _ => {
                let start = self.pos;
                while let Some(c) = self.peek() {
                    if is_html_whitespace(c) || c == '>' {
                        break;
                    }
                    self.bump();
                }
                entities::decode(&self.src[start..self.pos], true)
            }
        }
    }

    fn comment(&mut self) -> Token {
        // Abrupt closings `<!-->` and `<!--->` produce empty comments.
        for abrupt in [">", "->"] {
            if self.rest().starts_with(abrupt) {
                self.pos += abrupt.len();
                return Token::Comment(String::new());
            }
        }
        let rest = self.rest();
        match rest.find("-->") {
            Some(i) => {
                let text = rest[..i].to_owned();
                self.pos += i + 3;
                Token::Comment(text)
            }
            None => {
                self.pos = self.src.len();
                Token::Comment(rest.to_owned())
            }
        }
    }

    fn bogus_comment(&mut self) -> Token {
        let rest = self.rest();
        let end = rest.find('>').unwrap_or(rest.len());
        let text = rest[..end].to_owned();
        self.pos += (end + 1).min(rest.len());
        Token::Comment(text)
    }

    fn doctype(&mut self) -> Token {
        self.skip_whitespace();
        let name = self.tag_name();
        // The identifiers (HTML §13.2.5.56 on): `PUBLIC "p" "s"` or
        // `SYSTEM "s"`, each quoted either way.
        let quoted = |s: &str| -> Option<(String, usize)> {
            let t = s.trim_start_matches(|c: char| c.is_ascii_whitespace());
            let q = t.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let body = &t[1..];
            let len = body.find([q, '>']).unwrap_or(body.len());
            let closed = usize::from(body[len..].starts_with(q));
            Some((body[..len].replace('\0', "\u{FFFD}"), s.len() - t.len() + 1 + len + closed))
        };
        self.skip_whitespace();
        let (mut public_id, mut system_id) = (String::new(), String::new());
        if self.starts_with_ci("public") {
            self.pos += "public".len();
            if let Some((id, used)) = quoted(self.rest()) {
                public_id = id;
                self.pos += used;
                if let Some((id, used)) = quoted(self.rest()) {
                    system_id = id;
                    self.pos += used;
                }
            }
        } else if self.starts_with_ci("system") {
            self.pos += "system".len();
            if let Some((id, used)) = quoted(self.rest()) {
                system_id = id;
                self.pos += used;
            }
        }
        let rest = self.rest();
        let end = rest.find('>').map_or(rest.len(), |i| i + 1);
        self.pos += end;
        Token::Doctype { name, public_id, system_id }
    }
}

impl Iterator for Tokenizer<'_> {
    type Item = Token;
    fn next(&mut self) -> Option<Token> {
        self.next_token()
    }
}

/// HTML's definition of ASCII whitespace.
#[must_use]
pub fn is_html_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0C' | '\r')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(s: &str) -> Vec<Token> {
        Tokenizer::new(s).filter(|t| *t != Token::Text(String::new())).collect()
    }

    fn start(name: &str, attrs: &[(&str, &str)], sc: bool) -> Token {
        Token::StartTag { name: name.into(), attributes: attrs.iter().map(|(n, v)| Attribute::new(*n, *v)).collect(), self_closing: sc }
    }

    #[test]
    fn tags_and_attributes() {
        assert_eq!(
            toks(r#"<DIV Class="a b" id=x data-q='1' hidden>hi</div>"#),
            vec![
                start("div", &[("class", "a b"), ("id", "x"), ("data-q", "1"), ("hidden", "")], false),
                Token::Text("hi".into()),
                Token::EndTag { name: "div".into() },
            ]
        );
    }

    #[test]
    fn self_closing_and_duplicates() {
        assert_eq!(toks(r#"<br a=1 a="2"/>"#), vec![start("br", &[("a", "1")], true)]);
    }

    #[test]
    fn comments_and_doctype() {
        assert_eq!(
            toks("<!doctype html><!-- c --><!-->"),
            vec![Token::Doctype { name: "html".into(), public_id: String::new(), system_id: String::new() }, Token::Comment(" c ".into()), Token::Comment(String::new()),]
        );
    }

    #[test]
    fn raw_text_ignores_markup() {
        assert_eq!(
            toks("<style>a<b>{}</style >x"),
            vec![start("style", &[], false), Token::Text("a<b>{}".into()), Token::EndTag { name: "style".into() }, Token::Text("x".into()),]
        );
    }

    #[test]
    fn rcdata_decodes_references() {
        assert_eq!(
            toks("<title>a&amp;<b></title>"),
            vec![start("title", &[], false), Token::Text("a&<b>".into()), Token::EndTag { name: "title".into() },]
        );
    }

    #[test]
    fn lone_less_than_is_text() {
        assert_eq!(toks("1 < 2"), vec![Token::Text("1 ".into()), Token::Text("< 2".into())]);
    }
}
