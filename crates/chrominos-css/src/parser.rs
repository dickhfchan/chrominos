//! Stylesheet parser ([CSS Syntax Level 3 §5], simplified).
//!
//! Produces a [`Stylesheet`] of [`CssRule`]s. Error recovery follows the spec's
//! spirit: an invalid selector drops its rule, an invalid declaration is
//! skipped up to the next `;`, and unknown at-rules are skipped as a block.
//!
//! [CSS Syntax Level 3 §5]: https://www.w3.org/TR/css-syntax-3/#parsing

use crate::media::MediaQueryList;
use crate::properties::{Declaration, parse_declaration};
use crate::selectors::{Selector, parse_selector_list};
use crate::tokenizer::{Token, tokenize};

/// A parsed stylesheet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stylesheet {
    /// Top-level rules in source order.
    pub rules: Vec<CssRule>,
}

/// A rule.
#[derive(Clone, Debug, PartialEq)]
pub enum CssRule {
    /// `selectors { declarations }`
    Style(StyleRule),
    /// `@media query { rules }`
    Media {
        /// The condition.
        query: MediaQueryList,
        /// Nested rules.
        rules: Vec<CssRule>,
    },
    /// `@import url(...) media;` — recorded so the engine can fetch it.
    Import {
        /// The URL as written.
        url: String,
        /// Optional media condition.
        query: MediaQueryList,
    },
}

/// A style rule.
#[derive(Clone, Debug, PartialEq)]
pub struct StyleRule {
    /// The selector list.
    pub selectors: Vec<Selector>,
    /// Longhand declarations (shorthands already expanded).
    pub declarations: Vec<Declaration>,
}

impl Stylesheet {
    /// Parses a stylesheet from source text.
    #[must_use]
    pub fn parse(css: &str) -> Self {
        let tokens = tokenize(css);
        let mut p = RuleParser { t: &tokens, pos: 0 };
        Self { rules: p.rule_list(true) }
    }

    /// Iterates over all style rules whose media conditions hold, in order.
    pub fn style_rules<'a>(&'a self, matches_media: &'a dyn Fn(&MediaQueryList) -> bool) -> impl Iterator<Item = &'a StyleRule> + 'a {
        let mut stack: Vec<std::slice::Iter<'a, CssRule>> = vec![self.rules.iter()];
        std::iter::from_fn(move || {
            loop {
                let top = stack.last_mut()?;
                match top.next() {
                    None => {
                        stack.pop();
                    }
                    Some(CssRule::Style(r)) => return Some(r),
                    Some(CssRule::Media { query, rules }) => {
                        if matches_media(query) {
                            stack.push(rules.iter());
                        }
                    }
                    Some(CssRule::Import { .. }) => {}
                }
            }
        })
    }
}

/// Parses the contents of a `style=""` attribute.
#[must_use]
pub fn parse_declaration_list(css: &str) -> Vec<Declaration> {
    let tokens = tokenize(css);
    declarations(&tokens)
}

struct RuleParser<'a> {
    t: &'a [Token],
    pos: usize,
}

impl<'a> RuleParser<'a> {
    fn peek(&self) -> Option<&'a Token> {
        self.t.get(self.pos)
    }

    /// Consumes a `{...}` block (the `{` already consumed) and returns its
    /// inner tokens.
    fn block(&mut self) -> &'a [Token] {
        let start = self.pos;
        let mut depth = 1;
        while let Some(t) = self.peek() {
            self.pos += 1;
            match t {
                Token::LeftBrace => depth += 1,
                Token::RightBrace => {
                    depth -= 1;
                    if depth == 0 {
                        return &self.t[start..self.pos - 1];
                    }
                }
                _ => {}
            }
        }
        &self.t[start..]
    }

    fn rule_list(&mut self, top_level: bool) -> Vec<CssRule> {
        let mut rules = Vec::new();
        while let Some(t) = self.peek() {
            match t {
                Token::Whitespace | Token::Semicolon => self.pos += 1,
                Token::Cdx if top_level => self.pos += 1,
                Token::AtKeyword(name) => {
                    let name = name.clone();
                    self.pos += 1;
                    if let Some(r) = self.at_rule(&name) {
                        rules.push(r);
                    }
                }
                _ => {
                    if let Some(r) = self.qualified_rule() {
                        rules.push(r);
                    }
                }
            }
        }
        rules
    }

    fn at_rule(&mut self, name: &str) -> Option<CssRule> {
        let start = self.pos;
        // Prelude runs to `;` or `{`.
        while let Some(t) = self.peek() {
            match t {
                Token::Semicolon => {
                    let prelude = &self.t[start..self.pos];
                    self.pos += 1;
                    return (name == "import").then(|| import_rule(prelude)).flatten();
                }
                Token::LeftBrace => {
                    let prelude = &self.t[start..self.pos];
                    self.pos += 1;
                    let body = self.block();
                    return match name {
                        "media" => {
                            let mut inner = RuleParser { t: body, pos: 0 };
                            Some(CssRule::Media { query: MediaQueryList::parse(prelude), rules: inner.rule_list(false) })
                        }
                        "supports" => {
                            // Optimistically assume support; we parse
                            // unsupported values out anyway.
                            let mut inner = RuleParser { t: body, pos: 0 };
                            Some(CssRule::Media { query: MediaQueryList::all(), rules: inner.rule_list(false) })
                        }
                        _ => None, // @font-face, @keyframes, @page …
                    };
                }
                _ => self.pos += 1,
            }
        }
        None
    }

    fn qualified_rule(&mut self) -> Option<CssRule> {
        let start = self.pos;
        while let Some(t) = self.peek() {
            if *t == Token::LeftBrace {
                let prelude = &self.t[start..self.pos];
                self.pos += 1;
                let body = self.block();
                let selectors = parse_selector_list(trim_ws(prelude))?;
                return Some(CssRule::Style(StyleRule { selectors, declarations: declarations(body) }));
            }
            self.pos += 1;
        }
        None
    }
}

fn import_rule(prelude: &[Token]) -> Option<CssRule> {
    let prelude = trim_ws(prelude);
    let (url, rest) = match prelude.first()? {
        Token::String(s) => (s.clone(), &prelude[1..]),
        Token::Function(f) if f == "url" => {
            let close = prelude.iter().position(|t| *t == Token::RightParen)?;
            let url = prelude[1..close].iter().find_map(|t| match t {
                Token::String(s) | Token::Ident(s) => Some(s.clone()),
                _ => None,
            })?;
            (url, &prelude[close + 1..])
        }
        _ => return None,
    };
    Some(CssRule::Import { url, query: MediaQueryList::parse(trim_ws(rest)) })
}

fn trim_ws(t: &[Token]) -> &[Token] {
    let start = t.iter().position(|x| *x != Token::Whitespace).unwrap_or(t.len());
    let end = t.iter().rposition(|x| *x != Token::Whitespace).map_or(start, |e| e + 1);
    &t[start..end]
}

/// Parses `name: value [!important]; ...`.
fn declarations(tokens: &[Token]) -> Vec<Declaration> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    let mut items: Vec<&[Token]> = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        match t {
            Token::Function(_) | Token::LeftParen | Token::LeftBrace | Token::LeftBracket => depth += 1,
            Token::RightParen | Token::RightBrace | Token::RightBracket => depth -= 1,
            Token::Semicolon if depth <= 0 => {
                items.push(&tokens[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    items.push(&tokens[start..]);

    for item in items {
        let item = trim_ws(item);
        let Some(Token::Ident(name)) = item.first() else { continue };
        let rest = trim_ws(&item[1..]);
        let Some(Token::Colon) = rest.first() else { continue };
        let mut value = trim_ws(&rest[1..]);
        let mut important = false;
        // Trailing `! important`.
        if let Some(Token::Ident(kw)) = value.last()
            && kw.eq_ignore_ascii_case("important")
        {
            let before = trim_ws(&value[..value.len() - 1]);
            if let Some(Token::Delim('!')) = before.last() {
                important = true;
                value = trim_ws(&before[..before.len() - 1]);
            }
        }
        out.extend(parse_declaration(name, value, important));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::MediaEnvironment;
    use crate::properties::{PropertyId, Side};

    #[test]
    fn parses_rules_and_skips_invalid() {
        let s = Stylesheet::parse("p { color: red; bogus: 1; margin: 0 !important } \n a:::x { color: blue } \n div{}");
        assert_eq!(s.rules.len(), 2, "the invalid selector rule is dropped");
        let CssRule::Style(p) = &s.rules[0] else { panic!() };
        assert_eq!(p.declarations.len(), 5);
        assert!(!p.declarations[0].important);
        assert!(p.declarations[1].important);
        assert_eq!(p.declarations[1].property, PropertyId::Margin(Side::Top));
    }

    #[test]
    fn media_rules_filter() {
        let s = Stylesheet::parse("a{} @media (max-width: 100px) { b{} } @media screen { c{} } @font-face { x: y } d{}");
        let env = MediaEnvironment { width: 800.0, height: 600.0 };
        let f = |q: &MediaQueryList| q.matches(&env);
        let names: Vec<_> = s.style_rules(&f).map(|r| format!("{:?}", r.selectors[0])).collect();
        assert_eq!(names.len(), 3);
    }

    #[test]
    fn imports() {
        let s = Stylesheet::parse("@import url(\"a.css\"); @import 'b.css' print;");
        assert_eq!(s.rules.len(), 2);
        assert!(matches!(&s.rules[0], CssRule::Import { url, .. } if url == "a.css"));
    }

    #[test]
    fn inline_style() {
        let d = parse_declaration_list("color: red; padding: 1px 2px");
        assert_eq!(d.len(), 5);
    }
}
