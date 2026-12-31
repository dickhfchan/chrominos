//! `@supports` conditions and `CSS.supports()` (CSS Conditional 3 §6,
//! Conditional 4 §2–3, CSSOM `CSS` namespace).
//!
//! A `(property: value)` feature holds when this engine's own declaration
//! parser accepts the declaration, so a condition says what the cascade
//! will in fact use; `selector()` holds when the selector parser accepts
//! one complex selector. Anything else in parentheses or a function is
//! `<general-enclosed>` and false.

use crate::properties::parse_declaration;
use crate::selectors::parse_selector_list;
use crate::tokenizer::{Token, tokenize};

/// Whether `tokens` (an `@supports` prelude) are a condition that holds.
/// A prelude that is not a `<supports-condition>` is false, so its block
/// is not used (Chrome drops the rule).
#[must_use]
pub fn condition_holds(tokens: &[Token]) -> bool {
    condition(trim(tokens)).unwrap_or(false)
}

/// `CSS.supports(property, value)`: whether `property: value` is a
/// declaration this engine accepts. `!important` is not part of a value.
#[must_use]
pub fn declaration_supported(property: &str, value: &str) -> bool {
    let tokens = tokenize(value);
    let value = trim(&tokens);
    if value.is_empty() || value.iter().any(|t| matches!(t, Token::Delim('!'))) {
        return false;
    }
    let name = if property.starts_with("--") { property.to_owned() } else { property.to_ascii_lowercase() };
    if name == "--" || !is_ident(&name) {
        return false;
    }
    !parse_declaration(&name, value, false).is_empty()
}

/// `CSS.supports(conditionText)`: the text as a condition, else wrapped in
/// parentheses (so `CSS.supports("color: red")` works).
#[must_use]
pub fn text_holds(text: &str) -> bool {
    let tokens = tokenize(text);
    if let Some(v) = condition(trim(&tokens)) {
        return v;
    }
    let mut wrapped = vec![Token::LeftParen];
    wrapped.extend(tokens);
    wrapped.push(Token::RightParen);
    condition(trim(&wrapped)).unwrap_or(false)
}

fn is_ident(name: &str) -> bool {
    matches!(tokenize(name).as_slice(), [Token::Ident(_)])
}

fn trim(t: &[Token]) -> &[Token] {
    let start = t.iter().position(|t| *t != Token::Whitespace).unwrap_or(t.len());
    let end = t.iter().rposition(|t| *t != Token::Whitespace).map_or(start, |e| e + 1);
    &t[start..end]
}

/// One `<supports-in-parens>` or a keyword: the tokens of a condition
/// split at top level.
enum Part<'a> {
    /// `( … )`: its inner tokens.
    Parens(&'a [Token]),
    /// `name( … )`: the name and its arguments.
    Function(&'a str, &'a [Token]),
    /// `not`, `and`, `or`.
    Keyword(String),
}

/// Splits a condition into its top-level parts; `None` when something
/// else is there (a stray token makes the whole prelude invalid).
fn parts(t: &[Token]) -> Option<Vec<Part<'_>>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < t.len() {
        match &t[i] {
            Token::Whitespace => i += 1,
            Token::Ident(k) => {
                out.push(Part::Keyword(k.to_ascii_lowercase()));
                i += 1;
            }
            Token::LeftParen | Token::Function(_) => {
                let close = matching(t, i)?;
                let inner = &t[i + 1..close];
                out.push(match &t[i] {
                    Token::Function(name) => Part::Function(name, inner),
                    _ => Part::Parens(inner),
                });
                i = close + 1;
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The index of the `)` closing the block or function opened at `open`.
fn matching(t: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, tok) in t.iter().enumerate().skip(open) {
        match tok {
            Token::LeftParen | Token::Function(_) => depth += 1,
            Token::RightParen => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// `<supports-condition> = not <in-parens> | <in-parens> [ and <in-parens> ]*
/// | <in-parens> [ or <in-parens> ]*`. `None`: not that grammar.
fn condition(t: &[Token]) -> Option<bool> {
    let parts = parts(t)?;
    match parts.as_slice() {
        [] => None,
        [Part::Keyword(k), one] if k == "not" => in_parens(one).map(|v| !v),
        [first, rest @ ..] => {
            let mut value = in_parens(first)?;
            if rest.is_empty() {
                return Some(value);
            }
            if rest.len() % 2 != 0 {
                return None;
            }
            let Part::Keyword(op) = &rest[0] else { return None };
            if op != "and" && op != "or" {
                return None;
            }
            for pair in rest.chunks(2) {
                let Part::Keyword(k) = &pair[0] else { return None };
                if k != op {
                    return None;
                }
                let v = in_parens(&pair[1])?;
                value = if op == "and" { value && v } else { value || v };
            }
            Some(value)
        }
    }
}

/// `<supports-in-parens> = ( <supports-condition> ) | <supports-feature> |
/// <general-enclosed>`. A keyword here is not valid.
fn in_parens(p: &Part<'_>) -> Option<bool> {
    match p {
        Part::Keyword(_) => None,
        Part::Parens(inner) => {
            let inner = trim(inner);
            if let Some(v) = condition(inner) {
                return Some(v);
            }
            Some(declaration(inner))
        }
        Part::Function(name, args) => Some(match name.to_ascii_lowercase().as_str() {
            "selector" => selector(trim(args)),
            "font-format" => font_format(trim(args)),
            "font-tech" => font_tech(trim(args)),
            _ => false,
        }),
    }
}

/// `<supports-decl> = ( <declaration> )`, `!important` allowed.
fn declaration(t: &[Token]) -> bool {
    let Some(Token::Ident(name)) = t.first() else { return false };
    let rest = trim(&t[1..]);
    let Some((Token::Colon, value)) = rest.split_first() else { return false };
    let mut value = trim(value);
    // A trailing `!important`.
    if let Some(bang) = value.iter().rposition(|t| matches!(t, Token::Delim('!'))) {
        if let [Token::Ident(kw)] = trim(&value[bang + 1..]) {
            if kw.eq_ignore_ascii_case("important") {
                value = trim(&value[..bang]);
            }
        }
    }
    if value.is_empty() || value.iter().any(|t| matches!(t, Token::Delim('!'))) {
        return false;
    }
    let name = if name.starts_with("--") { name.clone() } else { name.to_ascii_lowercase() };
    !parse_declaration(&name, value, false).is_empty()
}

/// `selector(<complex-selector>)`: one selector the engine parses.
fn selector(t: &[Token]) -> bool {
    // A custom `::-webkit-` pseudo-element parses but is not supported.
    let known = t.windows(3).all(|w| match w {
        [Token::Colon, Token::Colon, Token::Ident(n) | Token::Function(n)] => crate::selectors::known_pseudo_element(n),
        _ => true,
    });
    known && !t.is_empty() && parse_selector_list(t).is_some_and(|l| l.len() == 1)
}

/// `font-format(<font-format>)`: the formats `@font-face` loads here.
fn font_format(t: &[Token]) -> bool {
    match t {
        [Token::Ident(k)] => matches!(k.to_ascii_lowercase().as_str(), "truetype" | "opentype" | "woff" | "woff2" | "collection"),
        _ => false,
    }
}

/// `font-tech(<font-tech>)`: OpenType features and variable fonts.
fn font_tech(t: &[Token]) -> bool {
    match t {
        [Token::Ident(k)] => matches!(k.to_ascii_lowercase().as_str(), "features-opentype" | "variations"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holds(s: &str) -> bool {
        condition_holds(&tokenize(s))
    }

    #[test]
    fn conditions_follow_the_grammar() {
        assert!(holds("(display: flex)"));
        assert!(!holds("(display: no-such)"));
        assert!(!holds("(no-such-property: 1)"));
        assert!(holds("not (display: no-such)"));
        assert!(holds("(display: flex) and (color: red)"));
        assert!(!holds("(display: flex) and (color: nope)"));
        assert!(holds("(display: nope) or (color: red)"));
        assert!(holds("((display: nope) or (color: red)) and (top: 0)"));
        // Mixing `and` and `or` without parentheses is invalid.
        assert!(!holds("(top: 0) and (left: 0) or (right: 0)"));
        assert!(!holds("not (top: 0) and (left: 0)"));
        assert!(holds("(color: red !important)"));
        assert!(holds("(--x: anything at all)"));
        assert!(holds("(width: var(--w))"));
        assert!(holds("selector(a > b)"));
        assert!(!holds("selector(a, b)"));
        assert!(!holds("selector(a >)"));
        assert!(!holds("unknown(x)"));
        assert!(!holds("(unknown thing)"));
        assert!(holds("font-format(woff2)"));
        assert!(!holds("font-format(svg)"));
        assert!(!holds("display: flex"));
    }

    #[test]
    fn css_supports_forms() {
        assert!(declaration_supported("display", "flex"));
        assert!(declaration_supported("DISPLAY", "flex"));
        assert!(!declaration_supported("display", "flex !important"));
        assert!(!declaration_supported("display", ""));
        assert!(declaration_supported("--x", "1"));
        assert!(text_holds("display: flex"));
        assert!(text_holds("(display: flex) and (top: 0)"));
        assert!(!text_holds("display: nope"));
    }
}
