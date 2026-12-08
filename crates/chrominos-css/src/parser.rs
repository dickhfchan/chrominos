//! Stylesheet parser ([CSS Syntax Level 3 §5], simplified).
//!
//! Produces a [`Stylesheet`] of [`CssRule`]s. Error recovery follows the spec's
//! spirit: an invalid selector drops its rule, an invalid declaration is
//! skipped up to the next `;`, and unknown at-rules are skipped as a block.
//!
//! [CSS Syntax Level 3 §5]: https://www.w3.org/TR/css-syntax-3/#parsing

use crate::container::ContainerCondition;
use crate::media::MediaQueryList;
use crate::properties::{Declaration, parse_declaration};
use crate::selectors::{Selector, parse_selector_list};
use crate::tokenizer::{Token, tokenize};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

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
    /// `@font-face { … }`.
    FontFace(crate::font_face::FontFaceRule),
    /// Cascade layers declared here, in order (CSS Cascade 5 §6.4.2): an
    /// `@layer a, b;` statement, or the name of an `@layer a { … }` block
    /// (whose rules follow in a [`CssRule::Media`] group that always
    /// applies). Names are full dotted paths (`outer.inner`).
    LayerOrder(Vec<Arc<str>>),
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
    /// The cascade layer the rule is in (full dotted name), if any.
    pub layer: Option<Arc<str>>,
    /// The `@container` conditions the rule is nested in, outermost first;
    /// all must hold (CSS Conditional 5 §6).
    pub containers: Arc<[Arc<ContainerCondition>]>,
}

impl Stylesheet {
    /// Parses a stylesheet from source text.
    #[must_use]
    pub fn parse(css: &str) -> Self {
        let tokens = tokenize(css);
        let mut p = RuleParser { t: &tokens, pos: 0, layer: None, containers: Arc::from([]) };
        Self { rules: p.rule_list(true) }
    }

    /// The cascade layers this sheet declares, in order of first
    /// appearance, outside media conditions that do not hold.
    pub fn layer_names<'a>(&'a self, matches_media: &'a dyn Fn(&MediaQueryList) -> bool) -> Vec<Arc<str>> {
        fn walk(rules: &[CssRule], m: &dyn Fn(&MediaQueryList) -> bool, out: &mut Vec<Arc<str>>) {
            for r in rules {
                match r {
                    CssRule::LayerOrder(names) => out.extend(names.iter().cloned()),
                    CssRule::Media { query, rules } if m(query) => walk(rules, m, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.rules, matches_media, &mut out);
        out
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
                    Some(CssRule::Import { .. } | CssRule::FontFace(_) | CssRule::LayerOrder(_)) => {}
                }
            }
        })
    }

    /// Iterates over the `@font-face` rules whose media conditions hold,
    /// in order.
    pub fn font_faces<'a>(&'a self, matches_media: &'a dyn Fn(&MediaQueryList) -> bool) -> Vec<&'a crate::font_face::FontFaceRule> {
        fn walk<'a>(rules: &'a [CssRule], m: &dyn Fn(&MediaQueryList) -> bool, out: &mut Vec<&'a crate::font_face::FontFaceRule>) {
            for r in rules {
                match r {
                    CssRule::FontFace(f) => out.push(f),
                    CssRule::Media { query, rules } if m(query) => walk(rules, m, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.rules, matches_media, &mut out);
        out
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
    /// The enclosing cascade layer.
    layer: Option<Arc<str>>,
    /// The enclosing `@container` conditions.
    containers: Arc<[Arc<ContainerCondition>]>,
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
                    return match name {
                        "import" => import_rule(prelude),
                        // `@layer a, b.c;` declares layer order.
                        "layer" => {
                            let names = layer_names(prelude)?;
                            Some(CssRule::LayerOrder(names.iter().map(|n| self.sublayer(n)).collect()))
                        }
                        _ => None,
                    };
                }
                Token::LeftBrace => {
                    let prelude = &self.t[start..self.pos];
                    self.pos += 1;
                    let body = self.block();
                    return match name {
                        "media" => {
                            let mut inner = RuleParser { t: body, pos: 0, layer: self.layer.clone(), containers: Arc::clone(&self.containers) };
                            Some(CssRule::Media { query: MediaQueryList::parse(prelude), rules: inner.rule_list(false) })
                        }
                        "supports" => {
                            // Optimistically assume support; we parse
                            // unsupported values out anyway.
                            let mut inner = RuleParser { t: body, pos: 0, layer: self.layer.clone(), containers: Arc::clone(&self.containers) };
                            Some(CssRule::Media { query: MediaQueryList::all(), rules: inner.rule_list(false) })
                        }
                        // `@layer name { … }` (CSS Cascade 5 §6.4.2): the
                        // rules join the named layer; without a name, a
                        // new anonymous layer no other rule can join.
                        "layer" => {
                            let names = layer_names(prelude)?;
                            let full = match names.as_slice() {
                                [] => {
                                    static ANON: AtomicUsize = AtomicUsize::new(0);
                                    self.sublayer(&format!("\u{0}anon{}", ANON.fetch_add(1, Ordering::Relaxed)))
                                }
                                [one] => self.sublayer(one),
                                _ => return None, // a block takes at most one name
                            };
                            let mut inner = RuleParser { t: body, pos: 0, layer: Some(Arc::clone(&full)), containers: Arc::clone(&self.containers) };
                            let mut rules = vec![CssRule::LayerOrder(vec![full])];
                            rules.extend(inner.rule_list(false));
                            Some(CssRule::Media { query: MediaQueryList::all(), rules })
                        }
                        // `@container [name] <condition> { … }`: the rules
                        // carry the condition; the cascade checks it.
                        "container" => {
                            let cond = Arc::new(ContainerCondition::parse(prelude)?);
                            let containers: Arc<[Arc<ContainerCondition>]> = self.containers.iter().cloned().chain(std::iter::once(cond)).collect();
                            let mut inner = RuleParser { t: body, pos: 0, layer: self.layer.clone(), containers };
                            Some(CssRule::Media { query: MediaQueryList::all(), rules: inner.rule_list(false) })
                        }
                        "font-face" => crate::font_face::parse_font_face(body).map(CssRule::FontFace),
                        _ => None, // @keyframes, @page …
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
                return Some(CssRule::Style(StyleRule { selectors, declarations: declarations(body), layer: self.layer.clone(), containers: Arc::clone(&self.containers) }));
            }
            self.pos += 1;
        }
        None
    }
}

impl RuleParser<'_> {
    /// The full name of layer `name` declared inside the current layer.
    fn sublayer(&self, name: &str) -> Arc<str> {
        match &self.layer {
            Some(outer) => format!("{outer}.{name}").into(),
            None => name.into(),
        }
    }
}

/// An `@layer` prelude: comma-separated dotted names (`a, b.c`); empty
/// for an anonymous layer. `None` if malformed (the rule is dropped).
fn layer_names(prelude: &[Token]) -> Option<Vec<String>> {
    let mut names = Vec::new();
    let mut cur = String::new();
    let mut want_ident = true;
    for t in prelude {
        match t {
            Token::Whitespace => {}
            Token::Ident(s) if want_ident => {
                cur.push_str(s);
                want_ident = false;
            }
            Token::Delim('.') if !want_ident => {
                cur.push('.');
                want_ident = true;
            }
            Token::Comma if !want_ident => {
                names.push(std::mem::take(&mut cur));
                want_ident = true;
            }
            _ => return None,
        }
    }
    if !cur.is_empty() {
        if want_ident {
            return None; // trailing `.`
        }
        names.push(cur);
    } else if !names.is_empty() {
        return None; // trailing `,`
    }
    Some(names)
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
    fn layer_rules() {
        let s = Stylesheet::parse("@layer a, b.c; @layer b { @layer c { p { color: red } } @media (min-width: 1px) { q { color: red } } } @layer { r { color: red } } @layer x y { s { color: red } } t { color: red }");
        let all = |_: &MediaQueryList| true;
        let names: Vec<String> = s.layer_names(&all).iter().map(|n| n.to_string()).collect();
        assert_eq!(names[..4], ["a", "b.c", "b", "b.c"]);
        assert!(names[4].starts_with('\u{0}') && names.len() == 5, "one anonymous layer; the malformed block is dropped: {names:?}");
        let layers: Vec<Option<String>> = s.style_rules(&all).map(|r| r.layer.as_ref().map(ToString::to_string)).collect();
        assert_eq!(layers[..2], [Some("b.c".to_owned()), Some("b".to_owned())]);
        assert_eq!(layers[3], None, "t is unlayered");
        assert_eq!(layers.len(), 4);
    }

    #[test]
    fn inline_style() {
        let d = parse_declaration_list("color: red; padding: 1px 2px");
        assert_eq!(d.len(), 5);
    }
}
