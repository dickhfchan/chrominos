//! Custom properties and `var()` substitution ([CSS Variables 1]).
//!
//! A custom property (`--name: …`) keeps its value as raw tokens. A
//! declaration of a normal property whose value contains `var()` cannot be
//! parsed until the element's custom properties are known; it is kept as a
//! [`DeclaredValue::Unparsed`](crate::DeclaredValue::Unparsed) and resolved
//! at computed-value time by [`resolve_unparsed`]. A value that fails to
//! parse after substitution is *invalid at computed-value time* and behaves
//! as `unset` (§3.1), as in Blink's `CSSVariableResolver`.
//!
//! [CSS Variables 1]: https://www.w3.org/TR/css-variables-1/

use crate::properties::{DeclaredValue, PropertyId, parse_declaration};
use crate::tokenizer::Token;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// A custom property's value: its tokens, with no surrounding whitespace.
pub type CustomValue = Arc<[Token]>;

/// Interned custom property names, so [`PropertyId::Custom`] stays `Copy`.
#[derive(Default)]
struct Interner {
    ids: HashMap<Arc<str>, u32>,
    names: Vec<Arc<str>>,
}

fn interner() -> &'static Mutex<Interner> {
    static I: OnceLock<Mutex<Interner>> = OnceLock::new();
    I.get_or_init(Mutex::default)
}

/// The id of the custom property `name` (including the leading `--`;
/// case-sensitive).
///
/// # Panics
/// If more than `u32::MAX` names are interned.
#[must_use]
pub fn custom_property_id(name: &str) -> u32 {
    let mut i = interner().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&id) = i.ids.get(name) {
        return id;
    }
    let id = u32::try_from(i.names.len()).expect("custom property names fit in u32");
    let name: Arc<str> = Arc::from(name);
    i.names.push(Arc::clone(&name));
    i.ids.insert(name, id);
    id
}

/// The name of an interned custom property.
#[must_use]
pub fn custom_property_name(id: u32) -> Arc<str> {
    let i = interner().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    i.names.get(id as usize).cloned().unwrap_or_else(|| Arc::from(""))
}

/// Whether `tokens` contain a `var()` reference at any depth.
#[must_use]
pub fn contains_var(tokens: &[Token]) -> bool {
    tokens.iter().any(|t| matches!(t, Token::Function(f) if f == "var"))
}

/// Whether `tokens` use `env()`.
#[must_use]
pub fn contains_env(tokens: &[Token]) -> bool {
    tokens.iter().any(|t| matches!(t, Token::Function(f) if f.eq_ignore_ascii_case("env")))
}

/// Replaces every `env(name [, fallback])` (CSS Environment Variables 1
/// §3) with its value on this desktop browser: the safe-area and
/// on-screen keyboard insets are `0px`; another name takes its fallback.
/// `None`: a name without a value or fallback, which makes the
/// declaration invalid.
#[must_use]
pub fn substitute_env(tokens: &[Token]) -> Option<Vec<Token>> {
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        i += 1;
        if !matches!(t, Token::Function(f) if f.eq_ignore_ascii_case("env")) {
            out.push(t.clone());
            continue;
        }
        let start = i;
        let mut depth = 1;
        while i < tokens.len() && depth > 0 {
            match &tokens[i] {
                Token::Function(_) | Token::LeftParen => depth += 1,
                Token::RightParen => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        let args = &tokens[start..i.saturating_sub(1).max(start)];
        let mut parts = args.splitn(2, |t| *t == Token::Comma);
        let name = parts.next().unwrap_or_default();
        let name = match name.iter().filter(|t| **t != Token::Whitespace).collect::<Vec<_>>().as_slice() {
            [Token::Ident(n)] => n.clone(),
            _ => return None,
        };
        let zero = name.starts_with("safe-area-inset-") || name.starts_with("safe-area-max-inset-") || name.starts_with("keyboard-inset-");
        if zero {
            out.push(Token::Dimension { value: 0.0, unit: "px".to_owned() });
        } else {
            out.extend(substitute_env(parts.next()?)?);
        }
    }
    Some(out)
}

/// Replaces every `var(--name [, fallback])` in `tokens`, looking each name
/// up with `lookup`. A missing reference uses its fallback (itself
/// substituted); without one the whole value is invalid and `None` is
/// returned.
pub fn substitute(tokens: &[Token], lookup: &mut dyn FnMut(&str) -> Option<CustomValue>) -> Option<Vec<Token>> {
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        i += 1;
        if !matches!(t, Token::Function(f) if f == "var") {
            out.push(t.clone());
            continue;
        }
        // Arguments up to the matching `)`.
        let start = i;
        let mut depth = 1;
        while i < tokens.len() {
            match tokens[i] {
                Token::Function(_) | Token::LeftParen => depth += 1,
                Token::RightParen => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        let args = &tokens[start..i.min(tokens.len())];
        i += 1; // the `)`
        let mut parts = args.iter().skip_while(|t| **t == Token::Whitespace);
        let Some(Token::Ident(name)) = parts.next() else { return None };
        if !name.starts_with("--") {
            return None;
        }
        let rest: Vec<Token> = parts.cloned().collect();
        let rest = trim(&rest);
        let fallback = match rest.first() {
            None => None,
            Some(Token::Comma) => Some(&rest[1..]),
            Some(_) => return None,
        };
        if let Some(value) = lookup(name) {
            out.extend(value.iter().cloned());
        } else {
            out.extend(substitute(trim(fallback?), lookup)?);
        }
    }
    Some(out)
}

fn trim(t: &[Token]) -> &[Token] {
    let start = t.iter().position(|x| *x != Token::Whitespace).unwrap_or(t.len());
    let end = t.iter().rposition(|x| *x != Token::Whitespace).map_or(start, |e| e + 1);
    &t[start..end]
}

/// Resolves a declaration that was stored unparsed because it contains
/// `var()`: substitutes custom properties, parses `property` (which may be
/// a shorthand) and returns the value for longhand `id`. Invalid at
/// computed-value time → `unset`.
pub fn resolve_unparsed(
    id: PropertyId,
    property: &str,
    tokens: &[Token],
    lookup: &mut dyn FnMut(&str) -> Option<CustomValue>,
) -> DeclaredValue {
    substitute(tokens, lookup)
        .and_then(|toks| parse_declaration(property, trim(&toks), false).into_iter().find(|d| d.property == id))
        .map_or(DeclaredValue::Unset, |d| d.value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::properties::{PropertyValue, Side};
    use crate::tokenizer::tokenize;
    use crate::values::{Length, LengthPercentage, LengthPercentageAuto};

    fn vars(name: &str) -> Option<CustomValue> {
        match name {
            "--a" => Some(Arc::from(tokenize("10px"))),
            "--b" => Some(Arc::from(tokenize("1px 2px"))),
            _ => None,
        }
    }

    fn px(v: f32) -> DeclaredValue {
        DeclaredValue::Value(PropertyValue::LengthPercentageAuto(LengthPercentageAuto::LengthPercentage(LengthPercentage::Length(
            Length::Px(v),
        ))))
    }

    #[test]
    fn substitutes_with_fallbacks() {
        let r = |src: &str, id| resolve_unparsed(id, "margin", &tokenize(src), &mut vars);
        assert_eq!(r("var(--a)", PropertyId::Margin(Side::Left)), px(10.0));
        assert_eq!(r("var(--b)", PropertyId::Margin(Side::Right)), px(2.0), "a shorthand from one variable");
        assert_eq!(r("var(--nope, 3px)", PropertyId::Margin(Side::Top)), px(3.0));
        assert_eq!(r("var(--nope, var(--a))", PropertyId::Margin(Side::Top)), px(10.0), "nested fallback");
        assert_eq!(r("var(--nope)", PropertyId::Margin(Side::Top)), DeclaredValue::Unset, "invalid at computed-value time");
        assert_eq!(r("var(--a) var(--a) red", PropertyId::Margin(Side::Top)), DeclaredValue::Unset, "parse failure after substitution");
    }

    #[test]
    fn empty_fallback_is_valid() {
        let toks = tokenize("var(--nope,)");
        assert_eq!(substitute(&toks, &mut vars), Some(Vec::new()));
    }

    #[test]
    fn interning_is_stable() {
        let a = custom_property_id("--x-test");
        assert_eq!(custom_property_id("--x-test"), a);
        assert_ne!(custom_property_id("--X-test"), a, "names are case-sensitive");
        assert_eq!(&*custom_property_name(a), "--x-test");
    }
}
