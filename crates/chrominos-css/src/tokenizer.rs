//! CSS tokenizer, following [CSS Syntax Level 3 §4].
//!
//! Comments are dropped. `url(` is emitted as a [`Token::Function`] and the
//! argument as a string-ish ident; that is sufficient for the properties we
//! support today.
//!
//! [CSS Syntax Level 3 §4]: https://www.w3.org/TR/css-syntax-3/#tokenization

/// A CSS token.
#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    /// An identifier, e.g. `color` or `-webkit-box`.
    Ident(String),
    /// A function name including the opening paren, stored without it: `rgb`.
    Function(String),
    /// `@media` → `AtKeyword("media")`.
    AtKeyword(String),
    /// `#abc`. `is_id` is true when the value is a valid identifier.
    Hash {
        /// The text after `#`.
        value: String,
        /// Whether it would be a valid ID selector.
        is_id: bool,
    },
    /// A quoted string with escapes resolved.
    String(String),
    /// A number. `is_integer` distinguishes `1` from `1.0`.
    Number {
        /// Numeric value.
        value: f32,
        /// Whether the source had no fraction or exponent.
        is_integer: bool,
    },
    /// `50%`.
    Percentage(f32),
    /// `12px`, `1.5em` (unit lower-cased).
    Dimension {
        /// Numeric value.
        value: f32,
        /// Lower-cased unit.
        unit: String,
    },
    /// One or more whitespace characters.
    Whitespace,
    /// `:`
    Colon,
    /// `;`
    Semicolon,
    /// `,`
    Comma,
    /// `{`
    LeftBrace,
    /// `}`
    RightBrace,
    /// `(`
    LeftParen,
    /// `)`
    RightParen,
    /// `[`
    LeftBracket,
    /// `]`
    RightBracket,
    /// Any other single code point.
    Delim(char),
    /// `<!--` or `-->` (ignored at top level).
    Cdx,
}

/// Tokenizes a full stylesheet / declaration list.
#[must_use]
pub fn tokenize(input: &str) -> Vec<Token> {
    let mut t = Lexer { chars: input.chars().collect(), pos: 0, pending: Vec::new() };
    let mut out = Vec::new();
    while let Some(tok) = t.next_token() {
        let colon = tok == Token::Colon;
        out.push(tok);
        out.append(&mut t.pending);
        // The value of `unicode-range` (`U+0400-04FF, U+1E??`) is not
        // made of this grammar's tokens (`+1E00` would be a number): it is
        // kept as written, in one string token, for the @font-face parser
        // (CSS Syntax 3 §4.3.11 gives it a token of its own).
        if colon
            && let Some(Token::Ident(name)) = out[..out.len() - 1].iter().rev().find(|t| **t != Token::Whitespace)
            && name.eq_ignore_ascii_case("unicode-range")
        {
            let start = t.pos;
            while t.pos < t.chars.len() && !matches!(t.chars[t.pos], ';' | '}') {
                t.pos += 1;
            }
            out.push(Token::String(t.chars[start..t.pos].iter().collect::<String>().trim().to_owned()));
        }
    }
    out
}

struct Lexer {
    chars: Vec<char>,
    pos: usize,
    /// Tokens to emit after the current one (an unquoted `url(…)`).
    pending: Vec<Token>,
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || !c.is_ascii()
}

fn is_name(c: char) -> bool {
    is_name_start(c) || c.is_ascii_digit() || c == '-'
}

impl Lexer {
    fn peek_at(&self, n: usize) -> Option<char> {
        self.chars.get(self.pos + n).copied()
    }

    fn peek(&self) -> Option<char> {
        self.peek_at(0)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn valid_escape_at(&self, n: usize) -> bool {
        self.peek_at(n) == Some('\\') && self.peek_at(n + 1).is_some_and(|c| c != '\n')
    }

    fn starts_ident_at(&self, n: usize) -> bool {
        match self.peek_at(n) {
            Some('-') => self.peek_at(n + 1).is_some_and(|c| is_name_start(c) || c == '-') || self.valid_escape_at(n + 1),
            Some(c) if is_name_start(c) => true,
            Some('\\') => self.valid_escape_at(n),
            _ => false,
        }
    }

    fn starts_number(&self) -> bool {
        match self.peek() {
            Some('+' | '-') => {
                self.peek_at(1).is_some_and(|c| c.is_ascii_digit())
                    || (self.peek_at(1) == Some('.') && self.peek_at(2).is_some_and(|c| c.is_ascii_digit()))
            }
            Some('.') => self.peek_at(1).is_some_and(|c| c.is_ascii_digit()),
            Some(c) => c.is_ascii_digit(),
            None => false,
        }
    }

    fn escape(&mut self) -> char {
        // Precondition: the backslash was consumed.
        let mut hex = String::new();
        while hex.len() < 6 && self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
            hex.push(self.bump().unwrap_or('0'));
        }
        if hex.is_empty() {
            return self.bump().unwrap_or('\u{FFFD}');
        }
        if self.peek().is_some_and(char::is_whitespace) {
            self.bump();
        }
        u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32).filter(|&c| c != '\0').unwrap_or('\u{FFFD}')
    }

    /// After `url(`: whether the argument is a quoted string.
    fn quoted_url_follows(&self) -> bool {
        let mut i = 0;
        while self.peek_at(i).is_some_and(char::is_whitespace) {
            i += 1;
        }
        matches!(self.peek_at(i), Some('"' | '\''))
    }

    /// Consumes an unquoted URL up to and including `)`. Returns the URL
    /// and whether the `)` was found (a bad URL is consumed to `)` and
    /// yields an empty string).
    fn url_body(&mut self) -> (String, bool) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.pos += 1;
        }
        let mut url = String::new();
        let mut bad = false;
        loop {
            if self.valid_escape_at(0) {
                self.pos += 1;
                url.push(self.escape());
                continue;
            }
            match self.bump() {
                None => return (if bad { String::new() } else { url }, false),
                Some(')') => return (if bad { String::new() } else { url }, true),
                Some(c) if c.is_whitespace() => {
                    while self.peek().is_some_and(char::is_whitespace) {
                        self.pos += 1;
                    }
                    if !matches!(self.peek(), Some(')') | None) {
                        bad = true;
                    }
                }
                Some('"' | '\'' | '(') => bad = true,
                Some(c) => url.push(c),
            }
        }
    }

    fn name(&mut self) -> String {
        let mut s = String::new();
        loop {
            match self.peek() {
                Some(c) if is_name(c) => {
                    s.push(c);
                    self.pos += 1;
                }
                Some('\\') if self.valid_escape_at(0) => {
                    self.pos += 1;
                    s.push(self.escape());
                }
                _ => return s,
            }
        }
    }

    fn number(&mut self) -> (f32, bool) {
        let start = self.pos;
        let mut is_integer = true;
        if matches!(self.peek(), Some('+' | '-')) {
            self.pos += 1;
        }
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.peek() == Some('.') && self.peek_at(1).is_some_and(|c| c.is_ascii_digit()) {
            is_integer = false;
            self.pos += 1;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some('e' | 'E'))
            && (self.peek_at(1).is_some_and(|c| c.is_ascii_digit())
                || (matches!(self.peek_at(1), Some('+' | '-')) && self.peek_at(2).is_some_and(|c| c.is_ascii_digit())))
        {
            is_integer = false;
            self.pos += 2;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        (text.parse().unwrap_or(0.0), is_integer)
    }

    fn numeric(&mut self) -> Token {
        let (value, is_integer) = self.number();
        if self.starts_ident_at(0) {
            let unit = self.name().to_ascii_lowercase();
            Token::Dimension { value, unit }
        } else if self.peek() == Some('%') {
            self.pos += 1;
            Token::Percentage(value)
        } else {
            Token::Number { value, is_integer }
        }
    }

    fn string(&mut self, quote: char) -> Token {
        let mut s = String::new();
        while let Some(c) = self.bump() {
            match c {
                c if c == quote => break,
                '\n' => break, // bad-string; recover by ending it
                '\\' => match self.peek() {
                    None => {}
                    Some('\n') => {
                        self.pos += 1;
                    }
                    Some(_) => s.push(self.escape()),
                },
                c => s.push(c),
            }
        }
        Token::String(s)
    }

    fn next_token(&mut self) -> Option<Token> {
        // Skip comments.
        while self.peek() == Some('/') && self.peek_at(1) == Some('*') {
            self.pos += 2;
            while self.pos < self.chars.len() && !(self.peek() == Some('*') && self.peek_at(1) == Some('/')) {
                self.pos += 1;
            }
            self.pos = (self.pos + 2).min(self.chars.len());
        }
        let c = self.peek()?;
        let tok = match c {
            c if c.is_whitespace() => {
                while self.peek().is_some_and(char::is_whitespace) {
                    self.pos += 1;
                }
                Token::Whitespace
            }
            '"' | '\'' => {
                self.pos += 1;
                self.string(c)
            }
            '#' => {
                self.pos += 1;
                if self.peek().is_some_and(is_name) || self.valid_escape_at(0) {
                    let is_id = self.starts_ident_at(0);
                    Token::Hash { value: self.name(), is_id }
                } else {
                    Token::Delim('#')
                }
            }
            '(' => {
                self.pos += 1;
                Token::LeftParen
            }
            ')' => {
                self.pos += 1;
                Token::RightParen
            }
            '[' => {
                self.pos += 1;
                Token::LeftBracket
            }
            ']' => {
                self.pos += 1;
                Token::RightBracket
            }
            '{' => {
                self.pos += 1;
                Token::LeftBrace
            }
            '}' => {
                self.pos += 1;
                Token::RightBrace
            }
            ',' => {
                self.pos += 1;
                Token::Comma
            }
            ':' => {
                self.pos += 1;
                Token::Colon
            }
            ';' => {
                self.pos += 1;
                Token::Semicolon
            }
            '<' if self.chars[self.pos..].starts_with(&['<', '!', '-', '-']) => {
                self.pos += 4;
                Token::Cdx
            }
            '-' if self.peek_at(1) == Some('-') && self.peek_at(2) == Some('>') => {
                self.pos += 3;
                Token::Cdx
            }
            '@' => {
                self.pos += 1;
                if self.starts_ident_at(0) { Token::AtKeyword(self.name().to_ascii_lowercase()) } else { Token::Delim('@') }
            }
            _ if self.starts_number() => self.numeric(),
            _ if self.starts_ident_at(0) => {
                let name = self.name();
                if self.peek() == Some('(') {
                    self.pos += 1;
                    if name.eq_ignore_ascii_case("url") && !self.quoted_url_follows() {
                        // An unquoted URL (`<url-token>`, CSS Syntax 3
                        // §4.3.6) is emitted in the same shape as the quoted
                        // form: `url(` String `)`.
                        let (url, closed) = self.url_body();
                        self.pending.push(Token::String(url));
                        if closed {
                            self.pending.push(Token::RightParen);
                        }
                    }
                    Token::Function(name.to_ascii_lowercase())
                } else {
                    Token::Ident(name)
                }
            }
            c => {
                self.pos += 1;
                Token::Delim(c)
            }
        };
        Some(tok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Token::*;

    #[test]
    fn basic_rule() {
        assert_eq!(
            tokenize("a.b > #c{margin:-1.5em 10% /*x*/ 0}"),
            vec![
                Ident("a".into()),
                Delim('.'),
                Ident("b".into()),
                Whitespace,
                Delim('>'),
                Whitespace,
                Hash { value: "c".into(), is_id: true },
                LeftBrace,
                Ident("margin".into()),
                Colon,
                Dimension { value: -1.5, unit: "em".into() },
                Whitespace,
                Percentage(10.0),
                Whitespace,
                Whitespace,
                Number { value: 0.0, is_integer: true },
                RightBrace,
            ]
        );
    }

    #[test]
    fn functions_strings_at_rules() {
        assert_eq!(
            tokenize(r#"@media rgb("a\"b")"#),
            vec![AtKeyword("media".into()), Whitespace, Function("rgb".into()), String("a\"b".into()), RightParen]
        );
    }

    #[test]
    fn hash_colors_are_not_ids_when_starting_with_digit() {
        assert_eq!(tokenize("#123"), vec![Hash { value: "123".into(), is_id: false }]);
    }

    #[test]
    fn unquoted_urls() {
        assert_eq!(
            tokenize("url( //a.com/x.woff?t=1# ) url('q')"),
            vec![
                Function("url".into()),
                String("//a.com/x.woff?t=1#".into()),
                RightParen,
                Whitespace,
                Function("url".into()),
                String("q".into()),
                RightParen
            ]
        );
        assert_eq!(tokenize("url(a b)"), vec![Function("url".into()), String(std::string::String::new()), RightParen], "bad url");
        assert_eq!(tokenize("url(a\\)b)"), vec![Function("url".into()), String("a)b".into()), RightParen], "escaped paren");
    }

    #[test]
    fn escapes() {
        assert_eq!(tokenize(r"\31 0"), vec![Ident("10".into())]);
    }
}
