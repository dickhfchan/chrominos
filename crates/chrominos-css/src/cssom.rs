//! CSSOM declaration blocks (CSSOM §6.6–6.7): what `element.style` keeps.
//!
//! A declaration is checked as the cascade would parse it, and a
//! shorthand is kept as its longhands, so `style.margin = '1px 2px'` reads
//! back as `marginTop` `1px`, and `cssText` gives the shorthand again when
//! all its longhands are there. Values are kept as written but in the
//! form Chrome serializes a specified value: keywords in lower case,
//! numbers in their shortest form, a unitless zero length as `0px`,
//! `#abc`/`rgb()`/`hsl()` as `rgb()`/`rgba()`, `url("…")`.
//!
//! The shorthands expanded are the box-side ones (`margin`, `padding`,
//! `inset`, `border-width`/`-style`/`-color`, `scroll-margin`,
//! `scroll-padding`), the two-value ones (`gap`, `overflow`,
//! `overscroll-behavior`, `place-*`, the logical `-inline`/`-block`
//! pairs), `border-radius`, `border` and its sides, `outline`,
//! `column-rule`, `flex`, `flex-flow`, `text-decoration`,
//! `background-position` and a one-layer `background`. Others (`font`,
//! `transition`, `grid`, …) are kept as the shorthand alone.

use crate::properties::parse_declaration;
use crate::tokenizer::{Token, tokenize};

/// One declaration of a block: a longhand (or a shorthand kept whole),
/// its serialized value and priority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decl {
    /// The property name, lower case (custom properties keep theirs).
    pub name: String,
    /// The value as serialized.
    pub value: String,
    /// `!important`.
    pub important: bool,
}

/// Chrome's legacy `-webkit-` aliases: the property they name.
#[must_use]
pub fn unalias(name: &str) -> &str {
    match name {
        "-webkit-transform" => "transform",
        "-webkit-transform-origin" => "transform-origin",
        "-webkit-transform-style" => "transform-style",
        "-webkit-transition" => "transition",
        "-webkit-transition-property" => "transition-property",
        "-webkit-transition-duration" => "transition-duration",
        "-webkit-transition-delay" => "transition-delay",
        "-webkit-transition-timing-function" => "transition-timing-function",
        "-webkit-animation" => "animation",
        "-webkit-animation-name" => "animation-name",
        "-webkit-animation-duration" => "animation-duration",
        "-webkit-animation-delay" => "animation-delay",
        "-webkit-animation-timing-function" => "animation-timing-function",
        "-webkit-animation-iteration-count" => "animation-iteration-count",
        "-webkit-animation-direction" => "animation-direction",
        "-webkit-animation-fill-mode" => "animation-fill-mode",
        "-webkit-animation-play-state" => "animation-play-state",
        "-webkit-box-shadow" => "box-shadow",
        "-webkit-border-radius" => "border-radius",
        "-webkit-border-top-left-radius" => "border-top-left-radius",
        "-webkit-border-top-right-radius" => "border-top-right-radius",
        "-webkit-border-bottom-left-radius" => "border-bottom-left-radius",
        "-webkit-border-bottom-right-radius" => "border-bottom-right-radius",
        "-webkit-flex" => "flex",
        "-webkit-flex-grow" => "flex-grow",
        "-webkit-flex-shrink" => "flex-shrink",
        "-webkit-flex-basis" => "flex-basis",
        "-webkit-flex-direction" => "flex-direction",
        "-webkit-flex-wrap" => "flex-wrap",
        "-webkit-flex-flow" => "flex-flow",
        "-webkit-align-items" => "align-items",
        "-webkit-align-self" => "align-self",
        "-webkit-align-content" => "align-content",
        "-webkit-justify-content" => "justify-content",
        "-webkit-order" => "order",
        "-webkit-opacity" => "opacity",
        "-webkit-box-sizing" => "box-sizing",
        "-webkit-filter" => "filter",
        "-webkit-perspective" => "perspective",
        "-webkit-perspective-origin" => "perspective-origin",
        "-webkit-backface-visibility" => "backface-visibility",
        "-webkit-appearance" => "appearance",
        "-webkit-column-count" => "column-count",
        "-webkit-column-gap" => "column-gap",
        "-webkit-column-width" => "column-width",
        "-webkit-columns" => "columns",
        "grid-gap" => "gap",
        "grid-row-gap" => "row-gap",
        "grid-column-gap" => "column-gap",
        "word-wrap" => "overflow-wrap",
        "-webkit-user-select" => "user-select",
        other => other,
    }
}

const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];
const CORNERS: [&str; 4] = ["top-left", "top-right", "bottom-right", "bottom-left"];
const BORDER_IMAGE: [&str; 5] = ["border-image-source", "border-image-slice", "border-image-width", "border-image-outset", "border-image-repeat"];
const BG: [&str; 9] = [
    "background-image",
    "background-position-x",
    "background-position-y",
    "background-size",
    "background-repeat",
    "background-attachment",
    "background-origin",
    "background-clip",
    "background-color",
];

/// The longhands of a shorthand this module expands, in Chrome's order.
#[must_use]
pub fn longhands(name: &str) -> Option<Vec<String>> {
    let four = |f: &dyn Fn(&str) -> String| Some(SIDES.iter().map(|s| f(s)).collect());
    match name {
        "margin" | "padding" | "scroll-margin" | "scroll-padding" => four(&|s| format!("{name}-{s}")),
        "inset" => four(&|s| s.to_owned()),
        "border-width" | "border-style" | "border-color" => {
            let part = &name[7..];
            four(&|s| format!("border-{s}-{part}"))
        }
        "border-radius" => Some(CORNERS.iter().map(|c| format!("border-{c}-radius")).collect()),
        "border-top" | "border-right" | "border-bottom" | "border-left" => {
            Some(["width", "style", "color"].iter().map(|p| format!("{name}-{p}")).collect())
        }
        "border" => {
            let mut v: Vec<String> = Vec::new();
            for p in ["width", "style", "color"] {
                for s in SIDES {
                    v.push(format!("border-{s}-{p}"));
                }
            }
            v.extend(BORDER_IMAGE.iter().map(|s| (*s).to_owned()));
            Some(v)
        }
        "outline" => Some(vec!["outline-color".into(), "outline-style".into(), "outline-width".into()]),
        "column-rule" => Some(vec!["column-rule-width".into(), "column-rule-style".into(), "column-rule-color".into()]),
        "gap" => Some(vec!["row-gap".into(), "column-gap".into()]),
        "overflow" => Some(vec!["overflow-x".into(), "overflow-y".into()]),
        "overscroll-behavior" => Some(vec!["overscroll-behavior-x".into(), "overscroll-behavior-y".into()]),
        "place-items" | "place-self" | "place-content" => {
            let part = &name[6..];
            Some(vec![format!("align-{part}"), format!("justify-{part}")])
        }
        "flex" => Some(vec!["flex-grow".into(), "flex-shrink".into(), "flex-basis".into()]),
        "flex-flow" => Some(vec!["flex-direction".into(), "flex-wrap".into()]),
        "text-decoration" => Some(
            ["text-decoration-line", "text-decoration-thickness", "text-decoration-style", "text-decoration-color"]
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        ),
        "background-position" => Some(vec!["background-position-x".into(), "background-position-y".into()]),
        "border-image" => Some(BORDER_IMAGE.iter().map(|s| (*s).to_owned()).collect()),
        "background" => Some(BG.iter().map(|s| (*s).to_owned()).collect()),
        _ => {
            for base in ["margin", "padding", "inset", "scroll-margin", "scroll-padding"] {
                for axis in ["inline", "block"] {
                    if name == format!("{base}-{axis}") {
                        return Some(vec![format!("{name}-start"), format!("{name}-end")]);
                    }
                }
            }
            None
        }
    }
}

/// The shorthands that take a longhand, the biggest first (as Chrome
/// tries them when it writes a block).
fn shorthands_of(longhand: &str) -> Vec<&'static str> {
    const ALL: &[&str] = &[
        "border",
        "background",
        "margin",
        "padding",
        "inset",
        "scroll-margin",
        "scroll-padding",
        "border-width",
        "border-style",
        "border-color",
        "border-radius",
        "text-decoration",
        "border-top",
        "border-right",
        "border-bottom",
        "border-left",
        "outline",
        "column-rule",
        "flex",
        "gap",
        "overflow",
        "overscroll-behavior",
        "place-items",
        "place-self",
        "place-content",
        "flex-flow",
        "background-position",
        "border-image",
        "margin-inline",
        "margin-block",
        "padding-inline",
        "padding-block",
        "inset-inline",
        "inset-block",
        "scroll-margin-inline",
        "scroll-margin-block",
        "scroll-padding-inline",
        "scroll-padding-block",
    ];
    ALL.iter().copied().filter(|s| longhands(s).is_some_and(|l| l.iter().any(|x| x == longhand))).collect()
}

/// Whether the cascade's parser knows `name` (else Chrome's list of
/// names, checked by the caller, decides).
fn parser_knows(name: &str) -> bool {
    // A value no property takes: an unknown name and a known one both
    // fail it, so try a CSS-wide keyword, which every known one takes.
    !parse_declaration(name, &[Token::Ident("inherit".into())], false).is_empty()
}

fn is_wide(v: &str) -> bool {
    matches!(v, "inherit" | "initial" | "unset" | "revert" | "revert-layer")
}

/// Expands `name: value` into its declarations, serialized; `None` when
/// the value is invalid for a property the parser knows. `name` is lower
/// case and unaliased.
#[must_use]
pub fn expand(name: &str, value: &str) -> Option<Vec<(String, String)>> {
    let tokens = tokenize(value);
    let tokens = trim(&tokens);
    if tokens.is_empty() {
        return None;
    }
    if name.starts_with("--") {
        return Some(vec![(name.to_owned(), value.trim().to_owned())]);
    }
    let known = parser_knows(name);
    if known && parse_declaration(name, tokens, false).is_empty() {
        return None;
    }
    let comps = components(tokens);
    // A CSS-wide keyword, or a var() reference: every longhand gets it
    // (var(): pending substitution, which Chrome writes as "").
    if let [c] = comps.as_slice()
        && let [Token::Ident(k)] = c.as_slice()
        && is_wide(&k.to_ascii_lowercase())
    {
        let k = k.to_ascii_lowercase();
        return Some(match longhands(name) {
            Some(l) => l.into_iter().map(|n| (n, k.clone())).collect(),
            None => vec![(name.to_owned(), k)],
        });
    }
    let has_var = tokens.iter().any(|t| matches!(t, Token::Function(f) if f.eq_ignore_ascii_case("var") || f.eq_ignore_ascii_case("env")));
    let Some(lh) = longhands(name) else {
        return Some(vec![(name.to_owned(), serialize_value(name, tokens))]);
    };
    if has_var {
        return Some(vec![(name.to_owned(), serialize_value(name, tokens))]);
    }
    let ser = |c: &[Token], prop: &str| serialize_value(prop, c);
    let out: Option<Vec<String>> = match name {
        "margin" | "padding" | "scroll-margin" | "scroll-padding" | "inset" | "border-width" | "border-style" | "border-color" => {
            box4(&comps).map(|v| v.iter().zip(&lh).map(|(c, n)| ser(c, n)).collect())
        }
        "border-radius" => radius(&comps, &lh),
        "border-top" | "border-right" | "border-bottom" | "border-left" | "column-rule" => {
            border_side(&comps, &lh[0], &lh[1]).map(|[w, s, c]| vec![w, s, c])
        }
        "outline" => border_side(&comps, "outline-width", "outline-style").map(|[w, s, c]| vec![c, s, w]),
        "border" => border_side(&comps, "border-top-width", "border-top-style").map(|[w, s, c]| {
            let mut v = Vec::new();
            for x in [&w, &s, &c] {
                v.extend(std::iter::repeat_n(x.clone(), 4));
            }
            v.extend(std::iter::repeat_n("initial".to_owned(), 5));
            v
        }),
        "gap" | "overflow" | "overscroll-behavior" | "place-items" | "place-self" | "place-content" => match comps.as_slice() {
            [a] => Some(vec![ser(a, &lh[0]), ser(a, &lh[1])]),
            [a, b] => Some(vec![ser(a, &lh[0]), ser(b, &lh[1])]),
            _ => None,
        },
        "flex" => flex(&comps),
        "flex-flow" => {
            let mut dir = "row".to_owned();
            let mut wrap = "nowrap".to_owned();
            for c in &comps {
                let v = ser(c, "flex-direction");
                if matches!(v.as_str(), "nowrap" | "wrap" | "wrap-reverse") {
                    wrap = v;
                } else {
                    dir = v;
                }
            }
            Some(vec![dir, wrap])
        }
        "text-decoration" => text_decoration(&comps),
        "background-position" => position(&comps),
        "background" => background(&comps),
        // Not split: kept whole.
        "border-image" => None,
        _ => match comps.as_slice() {
            // A logical pair.
            [a] => Some(vec![ser(a, &lh[0]), ser(a, &lh[1])]),
            [a, b] => Some(vec![ser(a, &lh[0]), ser(b, &lh[1])]),
            _ => None,
        },
    };
    Some(match out {
        Some(v) => lh.into_iter().zip(v).collect(),
        // A form this module does not split: the shorthand alone.
        None => vec![(name.to_owned(), serialize_value(name, tokens))],
    })
}

fn trim(t: &[Token]) -> &[Token] {
    let start = t.iter().position(|t| *t != Token::Whitespace).unwrap_or(t.len());
    let end = t.iter().rposition(|t| *t != Token::Whitespace).map_or(start, |e| e + 1);
    &t[start..end]
}

/// A value's top-level components: functions and blocks whole; a `/` is
/// a component of its own, commas too.
fn components(t: &[Token]) -> Vec<Vec<Token>> {
    let mut out: Vec<Vec<Token>> = Vec::new();
    let mut cur: Vec<Token> = Vec::new();
    let mut depth = 0i32;
    for tok in t {
        match tok {
            Token::Whitespace if depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            Token::Delim('/') | Token::Comma if depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                out.push(vec![tok.clone()]);
            }
            _ => {
                if matches!(tok, Token::Function(_) | Token::LeftParen | Token::LeftBracket | Token::LeftBrace) {
                    depth += 1;
                } else if matches!(tok, Token::RightParen | Token::RightBracket | Token::RightBrace) {
                    depth -= 1;
                }
                cur.push(tok.clone());
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn box4(c: &[Vec<Token>]) -> Option<[Vec<Token>; 4]> {
    Some(match c {
        [a] => [a.clone(), a.clone(), a.clone(), a.clone()],
        [a, b] => [a.clone(), b.clone(), a.clone(), b.clone()],
        [a, b, d] => [a.clone(), b.clone(), d.clone(), b.clone()],
        [a, b, d, e] => [a.clone(), b.clone(), d.clone(), e.clone()],
        _ => return None,
    })
}

fn radius(c: &[Vec<Token>], lh: &[String]) -> Option<Vec<String>> {
    let slash = c.iter().position(|x| matches!(x.as_slice(), [Token::Delim('/')]));
    let (h, v) = match slash {
        Some(i) => (&c[..i], Some(&c[i + 1..])),
        None => (c, None),
    };
    let h = box4(h)?;
    let v = match v {
        Some(v) => Some(box4(v)?),
        None => None,
    };
    Some(
        (0..4)
            .map(|i| {
                let a = serialize_value(&lh[i], &h[i]);
                match &v {
                    Some(v) => {
                        let b = serialize_value(&lh[i], &v[i]);
                        if a == b { a } else { format!("{a} {b}") }
                    }
                    None => a,
                }
            })
            .collect(),
    )
}

fn takes(prop: &str, c: &[Token]) -> bool {
    !parse_declaration(prop, c, false).is_empty()
}

/// `<line-width> || <line-style> || <color>`, with the initial values
/// for what is left out.
fn border_side(c: &[Vec<Token>], width: &str, style: &str) -> Option<[String; 3]> {
    let (mut w, mut s, mut col) = (None, None, None);
    for x in c {
        if s.is_none() && takes(style, x) {
            s = Some(serialize_value(style, x));
        } else if w.is_none() && takes(width, x) {
            w = Some(serialize_value(width, x));
        } else if col.is_none() {
            col = Some(serialize_value("color", x));
        } else {
            return None;
        }
    }
    Some([w.unwrap_or_else(|| "medium".into()), s.unwrap_or_else(|| "none".into()), col.unwrap_or_else(|| "currentcolor".into())])
}

fn flex(c: &[Vec<Token>]) -> Option<Vec<String>> {
    let number = |x: &[Token]| matches!(x, [Token::Number { .. }]);
    if let [x] = c
        && let [Token::Ident(k)] = x.as_slice()
    {
        match k.to_ascii_lowercase().as_str() {
            "none" => return Some(vec!["0".into(), "0".into(), "auto".into()]),
            "auto" => return Some(vec!["1".into(), "1".into(), "auto".into()]),
            _ => {}
        }
    }
    let mut nums = Vec::new();
    let mut basis = None;
    for x in c {
        if number(x) && basis.is_none() || number(x) && nums.len() == 1 {
            // A unitless zero after two numbers is the basis.
            if nums.len() == 2 {
                basis = Some(serialize_value("flex-basis", x));
            } else {
                nums.push(serialize_value("flex-grow", x));
            }
        } else if basis.is_none() {
            basis = Some(serialize_value("flex-basis", x));
        } else {
            return None;
        }
    }
    let grow = nums.first().cloned().unwrap_or_else(|| "1".into());
    let shrink = nums.get(1).cloned().unwrap_or_else(|| "1".into());
    Some(vec![grow, shrink, basis.unwrap_or_else(|| "0%".into())])
}

fn text_decoration(c: &[Vec<Token>]) -> Option<Vec<String>> {
    let mut lines: Vec<String> = Vec::new();
    let (mut thick, mut style, mut color) = (None, None, None);
    for x in c {
        let v = serialize_value("text-decoration-line", x);
        if matches!(v.as_str(), "none" | "underline" | "overline" | "line-through" | "blink" | "spelling-error" | "grammar-error") {
            lines.push(v);
        } else if matches!(v.as_str(), "solid" | "double" | "dotted" | "dashed" | "wavy") && style.is_none() {
            style = Some(v);
        } else if thick.is_none() && (v == "auto" || v == "from-font" || matches!(x.as_slice(), [Token::Dimension { .. } | Token::Percentage(_)] | [Token::Function(_), ..]) && !takes("color", x)) {
            thick = Some(serialize_value("text-decoration-thickness", x));
        } else if color.is_none() {
            color = Some(serialize_value("color", x));
        } else {
            return None;
        }
    }
    Some(vec![
        if lines.is_empty() { "none".into() } else { lines.join(" ") },
        thick.unwrap_or_else(|| "auto".into()),
        style.unwrap_or_else(|| "solid".into()),
        color.unwrap_or_else(|| "currentcolor".into()),
    ])
}

/// `<bg-position>` as its x and y.
fn position(c: &[Vec<Token>]) -> Option<Vec<String>> {
    let s = |x: &[Token]| serialize_value("background-position", x);
    let v: Vec<String> = c.iter().map(|x| s(x)).collect();
    let vertical = |k: &str| matches!(k, "top" | "bottom");
    let horizontal = |k: &str| matches!(k, "left" | "right");
    Some(match v.as_slice() {
        [a] if vertical(a) => vec!["center".into(), a.clone()],
        [a] => vec![a.clone(), "center".into()],
        [a, b] if vertical(a) || horizontal(b) => vec![b.clone(), a.clone()],
        [a, b] => vec![a.clone(), b.clone()],
        [a, b, d, e] if vertical(a) => vec![format!("{d} {e}"), format!("{a} {b}")],
        [a, b, d, e] => vec![format!("{a} {b}"), format!("{d} {e}")],
        _ => return None,
    })
}

fn background(c: &[Vec<Token>]) -> Option<Vec<String>> {
    if c.iter().any(|x| matches!(x.as_slice(), [Token::Comma])) {
        return None;
    }
    let mut image = None;
    let mut pos: Vec<Vec<Token>> = Vec::new();
    let mut size: Vec<Vec<Token>> = Vec::new();
    let mut after_slash = false;
    let mut repeat: Vec<String> = Vec::new();
    let mut attach = None;
    let mut boxes: Vec<String> = Vec::new();
    let mut color = None;
    for x in c {
        let v = serialize_value("background-image", x);
        if matches!(x.as_slice(), [Token::Delim('/')]) {
            after_slash = true;
        } else if after_slash && size.len() < 2 && (takes("background-size", x) || v == "auto") && !matches!(v.as_str(), "repeat" | "no-repeat") {
            size.push(x.clone());
        } else if image.is_none() && takes("background-image", x) {
            image = Some(v);
        } else if matches!(v.as_str(), "repeat" | "repeat-x" | "repeat-y" | "no-repeat" | "space" | "round") {
            repeat.push(v);
        } else if matches!(v.as_str(), "scroll" | "fixed" | "local") {
            attach = Some(v);
        } else if matches!(v.as_str(), "border-box" | "padding-box" | "content-box" | "text") {
            boxes.push(v);
        } else if color.is_none() && takes("color", x) && !takes("background-position", x) {
            color = Some(serialize_value("color", x));
        } else {
            pos.push(x.clone());
        }
    }
    let init = || "initial".to_owned();
    let (px, py) = if pos.is_empty() {
        (init(), init())
    } else {
        let p = position(&pos)?;
        (p[0].clone(), p[1].clone())
    };
    let size = if size.is_empty() { init() } else { size.iter().map(|x| serialize_value("background-size", x)).collect::<Vec<_>>().join(" ") };
    Some(vec![
        image.unwrap_or_else(init),
        px,
        py,
        size,
        if repeat.is_empty() { init() } else { repeat.join(" ") },
        attach.unwrap_or_else(init),
        boxes.first().cloned().unwrap_or_else(init),
        boxes.get(1).or(boxes.first()).cloned().unwrap_or_else(init),
        color.unwrap_or_else(init),
    ])
}

/// Properties whose bare zero is a length (`0` is `0px`).
fn zero_is_length(prop: &str) -> bool {
    let p = prop;
    p.starts_with("margin")
        || p.starts_with("padding")
        || p.starts_with("scroll-margin")
        || p.starts_with("scroll-padding")
        || p.starts_with("inset")
        || matches!(p, "top" | "right" | "bottom" | "left" | "width" | "height" | "min-width" | "min-height" | "max-width" | "max-height")
        || matches!(p, "inline-size" | "block-size" | "min-inline-size" | "min-block-size" | "max-inline-size" | "max-block-size")
        || p.ends_with("-width") && !p.starts_with("column-width")
        || p.ends_with("-radius")
        || matches!(p, "gap" | "row-gap" | "column-gap" | "column-width" | "font-size" | "letter-spacing" | "word-spacing" | "text-indent")
        || matches!(p, "outline-offset" | "flex-basis" | "box-shadow" | "text-shadow" | "background-position" | "background-position-x")
        || matches!(p, "background-position-y" | "background-size" | "transform-origin" | "perspective-origin" | "perspective")
        || matches!(p, "object-position" | "text-underline-offset" | "text-decoration-thickness" | "border-spacing" | "vertical-align")
        || matches!(p, "translate" | "mask-position" | "mask-size" | "shape-margin" | "outline-width")
}

/// Properties whose identifiers keep their case.
fn keeps_case(prop: &str) -> bool {
    matches!(
        prop,
        "font-family"
            | "font"
            | "animation"
            | "animation-name"
            | "grid-area"
            | "grid-row"
            | "grid-column"
            | "grid-row-start"
            | "grid-row-end"
            | "grid-column-start"
            | "grid-column-end"
            | "grid-template-areas"
            | "grid-template"
            | "grid"
            | "counter-reset"
            | "counter-increment"
            | "counter-set"
            | "view-transition-name"
            | "view-transition-class"
            | "container-name"
            | "container"
            | "anchor-name"
            | "position-anchor"
            | "list-style-type"
            | "list-style"
            | "font-feature-settings"
            | "font-variation-settings"
            | "content"
            | "quotes"
            | "will-change"
            | "timeline-scope"
            | "scroll-timeline-name"
            | "view-timeline-name"
    ) || prop.starts_with("--")
}

/// A number as Chrome writes it: six significant digits at most, no
/// trailing zeros, no negative zero.
fn num(v: f32) -> String {
    if !v.is_finite() {
        return "0".to_owned();
    }
    if v == v.round() && v.abs() < 1e7 {
        let s = format!("{}", v.round() as i64);
        return if s == "-0" { "0".into() } else { s };
    }
    let digits = 6 - (v.abs().log10().floor() as i32 + 1);
    let s = format!("{:.*}", digits.clamp(0, 12) as usize, v);
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s };
    if s == "-0" { "0".to_owned() } else { s }
}

fn rgba(c: crate::values::Rgba) -> String {
    if c.a == 255 {
        return format!("rgb({}, {}, {})", c.r, c.g, c.b);
    }
    let exact = f32::from(c.a) / 255.0;
    let alpha = [2usize, 3, 4]
        .iter()
        .map(|&d| format!("{exact:.d$}"))
        .find(|s| s.parse::<f32>().is_ok_and(|v| (v * 255.0).round() as u8 == c.a))
        .unwrap_or_else(|| format!("{exact:.6}"));
    let alpha = if alpha.contains('.') { alpha.trim_end_matches('0').trim_end_matches('.').to_owned() } else { alpha };
    format!("rgba({}, {}, {}, {alpha})", c.r, c.g, c.b)
}

/// A legacy sRGB colour (`#hex`, `rgb[a]()`, `hsl[a]()`) as `rgb()`.
fn legacy_color(c: &[Token]) -> Option<String> {
    let simple = match c {
        [Token::Hash { .. }] => true,
        [Token::Function(f), ..] => matches!(f.to_ascii_lowercase().as_str(), "rgb" | "rgba" | "hsl" | "hsla"),
        _ => false,
    };
    if !simple {
        return None;
    }
    let mut p = crate::values::Parser::new(c);
    match crate::values::parse_color(&mut p) {
        Some(crate::values::Color::Rgba(rgb)) if p.is_exhausted() => Some(rgba(rgb)),
        _ => None,
    }
}

/// A value as Chrome serializes a specified value of `prop`.
#[must_use]
pub fn serialize_value(prop: &str, tokens: &[Token]) -> String {
    let comps = components(trim(tokens));
    let shadow = matches!(prop, "box-shadow" | "text-shadow");
    let mut out = String::new();
    // Shadows: each one's colour first (and `inset` last), as Chrome
    // writes them.
    let mut group: Vec<String> = Vec::new();
    let mut group_color: Option<String> = None;
    let mut group_inset = false;
    let flush = |out: &mut String, group: &mut Vec<String>, color: &mut Option<String>, inset: &mut bool| {
        let mut parts = Vec::new();
        if let Some(c) = color.take() {
            parts.push(c);
        }
        parts.append(group);
        if std::mem::take(inset) {
            parts.push("inset".into());
        }
        out.push_str(&parts.join(" "));
    };
    for c in &comps {
        if shadow {
            if let [Token::Comma] = c.as_slice() {
                flush(&mut out, &mut group, &mut group_color, &mut group_inset);
                out.push_str(", ");
                continue;
            }
            let v = component(prop, c);
            if v == "inset" {
                group_inset = true;
            } else if v != "none" && takes("color", c) {
                group_color = Some(v);
            } else {
                group.push(v);
            }
            continue;
        }
        match c.as_slice() {
            [Token::Comma] => out.push_str(", "),
            [Token::Delim('/')] => out.push_str(" / "),
            _ => {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
                out.push_str(&component(prop, c));
            }
        }
    }
    if shadow {
        flush(&mut out, &mut group, &mut group_color, &mut group_inset);
    }
    out
}

/// One component of a value.
fn component(prop: &str, c: &[Token]) -> String {
    if let Some(s) = legacy_color(c) {
        return s;
    }
    let mut out = String::new();
    write_tokens(prop, c, &mut out, None);
    out
}

fn write_tokens(prop: &str, toks: &[Token], out: &mut String, func: Option<&str>) {
    let zero_px = match func {
        Some(f) => f.starts_with("translate") || f == "perspective",
        None => zero_is_length(prop),
    };
    let zero_deg = func.is_some_and(|f| matches!(f, "rotate" | "rotatex" | "rotatey" | "rotatez" | "skew" | "skewx" | "skewy"));
    let mut i = 0;
    let mut first_in_args = true;
    while i < toks.len() {
        let t = &toks[i];
        match t {
            // Custom property names (`var(--Name)`) keep their case.
            Token::Ident(s) => out.push_str(&if keeps_case(prop) || s.starts_with("--") { s.clone() } else { s.to_ascii_lowercase() }),
            Token::Number { value, .. } => {
                if *value == 0.0 && zero_px {
                    out.push_str("0px");
                } else if *value == 0.0 && zero_deg {
                    out.push_str("0deg");
                } else {
                    out.push_str(&num(*value));
                }
            }
            Token::Percentage(v) => {
                out.push_str(&num(*v));
                out.push('%');
            }
            Token::Dimension { value, unit } => {
                out.push_str(&num(*value));
                out.push_str(&unit.to_ascii_lowercase());
            }
            Token::Hash { value, .. } => match legacy_color(std::slice::from_ref(t)) {
                Some(c) => out.push_str(&c),
                None => {
                    out.push('#');
                    out.push_str(value);
                }
            },
            Token::String(s) => {
                out.push('"');
                out.push_str(&s.replace('\\', "\\\\").replace('"', "\\\""));
                out.push('"');
            }
            Token::Whitespace => {
                if !out.ends_with(' ') && !out.ends_with('(') && !first_in_args {
                    out.push(' ');
                }
            }
            Token::Comma => {
                while out.ends_with(' ') {
                    out.pop();
                }
                out.push_str(", ");
                while toks.get(i + 1) == Some(&Token::Whitespace) {
                    i += 1;
                }
            }
            Token::Delim(d) => {
                if *d == '/' {
                    while out.ends_with(' ') {
                        out.pop();
                    }
                    out.push_str(" / ");
                    while toks.get(i + 1) == Some(&Token::Whitespace) {
                        i += 1;
                    }
                } else {
                    out.push(*d);
                }
            }
            Token::Function(f) => {
                let name = f.to_ascii_lowercase();
                // The arguments, to the matching parenthesis.
                let mut depth = 1;
                let mut j = i + 1;
                while j < toks.len() {
                    match &toks[j] {
                        Token::Function(_) | Token::LeftParen => depth += 1,
                        Token::RightParen => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                let args = trim(&toks[i + 1..j.min(toks.len())]);
                if name == "url" {
                    let text: String = args
                        .iter()
                        .map(|t| match t {
                            Token::Ident(s) | Token::String(s) => s.clone(),
                            _ => String::new(),
                        })
                        .collect();
                    out.push_str("url(\"");
                    out.push_str(&text.replace('\\', "\\\\").replace('"', "\\\""));
                    out.push_str("\")");
                } else if let Some(c) = legacy_color(&toks[i..(j + 1).min(toks.len())]) {
                    out.push_str(&c);
                } else {
                    out.push_str(function_name(&name));
                    out.push('(');
                    let inner_func = if name == "calc" || name == "min" || name == "max" || name == "clamp" { None } else { Some(name.as_str()) };
                    // Inside calc() and friends a zero is kept as written.
                    let mut inner = String::new();
                    write_tokens(if inner_func.is_none() { "" } else { prop }, args, &mut inner, inner_func.or(Some("")));
                    out.push_str(inner.trim_end());
                    out.push(')');
                }
                i = j + 1;
                first_in_args = false;
                continue;
            }
            Token::LeftParen => out.push('('),
            Token::RightParen => out.push(')'),
            Token::LeftBracket => out.push('['),
            Token::RightBracket => out.push(']'),
            Token::Colon => out.push(':'),
            _ => {}
        }
        first_in_args = false;
        i += 1;
    }
}

/// A function's name as Chrome writes it: the transform functions in
/// their camel case, the others in lower case.
fn function_name(lower: &str) -> &str {
    const CAMEL: &[&str] = &[
        "translateX", "translateY", "translateZ", "translate3d", "scaleX", "scaleY", "scaleZ", "scale3d", "rotateX", "rotateY", "rotateZ",
        "rotate3d", "skewX", "skewY", "matrix3d",
    ];
    CAMEL.iter().find(|c| c.eq_ignore_ascii_case(lower)).copied().unwrap_or(lower)
}

/// Initial values a shorthand's serialization leaves out.
fn is_default(longhand: &str, v: &str) -> bool {
    if v == "initial" {
        return true;
    }
    match longhand {
        l if l.ends_with("-width") && (l.starts_with("border-") || l.starts_with("outline") || l.starts_with("column-rule")) => v == "medium",
        l if l.ends_with("-style") && (l.starts_with("border-") || l.starts_with("outline") || l.starts_with("column-rule")) => v == "none",
        l if l.ends_with("-color") && !l.starts_with("background") => v == "currentcolor",
        "text-decoration-line" => v == "none",
        "text-decoration-thickness" => v == "auto",
        "text-decoration-style" => v == "solid",
        "background-image" => v == "none",
        "background-size" => v == "auto",
        "background-repeat" => v == "repeat",
        "background-attachment" => v == "scroll",
        "background-origin" => v == "padding-box",
        "background-clip" => v == "border-box",
        "background-color" => v == "transparent",
        "background-position-x" | "background-position-y" => v == "0%",
        _ => false,
    }
}

/// A shorthand's value from the longhands in `decls`: `""` when one is
/// missing or their priorities differ (CSSOM §6.7.2).
#[must_use]
pub fn shorthand_value(name: &str, decls: &[Decl]) -> String {
    let Some(lh) = longhands(name) else { return String::new() };
    let mut vals = Vec::with_capacity(lh.len());
    let mut imp = None;
    for l in &lh {
        let Some(d) = decls.iter().find(|d| &d.name == l) else { return String::new() };
        if *imp.get_or_insert(d.important) != d.important {
            return String::new();
        }
        vals.push(d.value.as_str());
    }
    // A CSS-wide keyword stands for the shorthand only when all have it.
    if vals.iter().any(|v| is_wide(v) && *v != "initial") || vals.iter().all(|v| *v == "initial") && name != "border-image" {
        return if vals.iter().all(|v| *v == vals[0]) { vals[0].to_owned() } else { String::new() };
    }
    if vals.iter().any(|v| is_wide(v)) && !matches!(name, "border" | "background" | "border-image") {
        return String::new();
    }
    let collapse4 = |v: &[&str]| -> String {
        let (t, r, b, l) = (v[0], v[1], v[2], v[3]);
        if r == l {
            if t == b {
                if t == r { t.to_owned() } else { format!("{t} {r}") }
            } else {
                format!("{t} {r} {b}")
            }
        } else {
            format!("{t} {r} {b} {l}")
        }
    };
    let join_non_default = |names: &[String], vals: &[&str], fallback: &str| -> String {
        let parts: Vec<&str> = names.iter().zip(vals).filter(|(n, v)| !is_default(n, v)).map(|(_, v)| *v).collect();
        if parts.is_empty() { fallback.to_owned() } else { parts.join(" ") }
    };
    match name {
        "margin" | "padding" | "scroll-margin" | "scroll-padding" | "inset" | "border-width" | "border-style" | "border-color" => {
            collapse4(&vals)
        }
        "border-radius" => {
            let split: Vec<(&str, &str)> = vals.iter().map(|v| v.split_once(' ').unwrap_or((v, v))).collect();
            let h: Vec<&str> = split.iter().map(|s| s.0).collect();
            let v: Vec<&str> = split.iter().map(|s| s.1).collect();
            let (hs, vs) = (collapse4(&h), collapse4(&v));
            if hs == vs { hs } else { format!("{hs} / {vs}") }
        }
        "border-top" | "border-right" | "border-bottom" | "border-left" | "column-rule" => join_non_default(&lh, &vals, "medium"),
        "outline" => {
            let order = [lh[2].clone(), lh[1].clone(), lh[0].clone()];
            join_non_default(&order, &[vals[2], vals[1], vals[0]], "medium")
        }
        "border" => {
            if vals[12..].iter().any(|v| *v != "initial") {
                return String::new();
            }
            for k in 0..3 {
                if vals[k * 4..k * 4 + 4].iter().any(|v| *v != vals[k * 4]) {
                    return String::new();
                }
            }
            let names = [lh[0].clone(), lh[4].clone(), lh[8].clone()];
            join_non_default(&names, &[vals[0], vals[4], vals[8]], "medium")
        }
        "flex" => vals.join(" "),
        "flex-flow" => {
            if vals[1] == "nowrap" { vals[0].to_owned() } else if vals[0] == "row" { vals[1].to_owned() } else { vals.join(" ") }
        }
        "text-decoration" => join_non_default(&lh, &vals, "none"),
        "background-position" => vals.join(" "),
        // Only the reset `border` gives (its own longhands are not split).
        "border-image" => {
            if vals.iter().all(|v| *v == "initial") { "none".to_owned() } else { String::new() }
        }
        "background" => {
            // image position / size repeat attachment origin clip color
            let mut parts: Vec<String> = Vec::new();
            let d = |i: usize| is_default(&lh[i], vals[i]);
            if !d(0) {
                parts.push(vals[0].to_owned());
            }
            let pos_set = !(d(1) && d(2));
            if pos_set || !d(3) {
                let px = if vals[1] == "initial" { "0%" } else { vals[1] };
                let py = if vals[2] == "initial" { "0%" } else { vals[2] };
                let mut p = format!("{px} {py}");
                if !d(3) {
                    p.push_str(" / ");
                    p.push_str(vals[3]);
                }
                parts.push(p);
            }
            for i in [4, 5] {
                if !d(i) {
                    parts.push(vals[i].to_owned());
                }
            }
            if !d(6) || !d(7) {
                let o = if vals[6] == "initial" { "padding-box" } else { vals[6] };
                let c = if vals[7] == "initial" { "border-box" } else { vals[7] };
                parts.push(if o == c { o.to_owned() } else { format!("{o} {c}") });
            }
            if !d(8) {
                parts.push(vals[8].to_owned());
            }
            if parts.is_empty() { "none".to_owned() } else { parts.join(" ") }
        }
        _ => {
            // Two-value shorthands.
            if vals[0] == vals[1] { vals[0].to_owned() } else { vals.join(" ") }
        }
    }
}

/// A block's `cssText` (CSSOM §6.7.2 "serialize a CSS declaration
/// block"): longhands folded into the biggest shorthand they complete.
#[must_use]
pub fn serialize_block(decls: &[Decl]) -> String {
    let mut done = vec![false; decls.len()];
    let mut out: Vec<String> = Vec::new();
    for i in 0..decls.len() {
        if done[i] {
            continue;
        }
        let d = &decls[i];
        let mut written = false;
        for sh in shorthands_of(&d.name) {
            let lh = longhands(sh).unwrap_or_default();
            if !lh.iter().all(|l| decls.iter().enumerate().any(|(k, x)| &x.name == l && !done[k])) {
                continue;
            }
            let v = shorthand_value(sh, decls);
            if v.is_empty() {
                continue;
            }
            for (k, x) in decls.iter().enumerate() {
                if lh.contains(&x.name) {
                    done[k] = true;
                }
            }
            out.push(format!("{sh}: {v}{};", if d.important { " !important" } else { "" }));
            written = true;
            break;
        }
        if !written {
            done[i] = true;
            out.push(format!("{}: {}{};", d.name, d.value, if d.important { " !important" } else { "" }));
        }
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(pairs: &[(&str, &str)]) -> Vec<Decl> {
        let mut v: Vec<Decl> = Vec::new();
        for (n, val) in pairs {
            for (name, value) in expand(n, val).unwrap() {
                if let Some(d) = v.iter_mut().find(|d| d.name == name) {
                    d.value = value;
                } else {
                    v.push(Decl { name, value, important: false });
                }
            }
        }
        v
    }

    #[test]
    fn shorthands_expand_and_fold_back() {
        let b = block(&[("margin", "1px 2px")]);
        assert_eq!(b.len(), 4);
        assert_eq!(b[3].value, "2px");
        assert_eq!(serialize_block(&b), "margin: 1px 2px;");
        let b = block(&[("padding", "1px 2px 3px"), ("padding-left", "9px")]);
        assert_eq!(serialize_block(&b), "padding: 1px 2px 3px 9px;");
        assert_eq!(serialize_block(&block(&[("border", "1px solid red")])), "border: 1px solid red;");
        assert_eq!(serialize_block(&block(&[("flex", "1")])), "flex: 1 1 0%;");
        assert_eq!(serialize_block(&block(&[("inset", "0")])), "inset: 0px;");
    }

    #[test]
    fn values_serialize_as_chrome_writes_them() {
        assert!(expand("width", "foo").is_none());
        assert_eq!(expand("color", "#ABC").unwrap()[0].1, "rgb(170, 187, 204)");
        assert_eq!(expand("color", "RED").unwrap()[0].1, "red");
        assert_eq!(expand("background-image", "url(a.png)").unwrap()[0].1, "url(\"a.png\")");
        assert_eq!(expand("box-shadow", "0 0 0 1px rgba(0,0,0,.1)").unwrap()[0].1, "rgba(0, 0, 0, 0.1) 0px 0px 0px 1px");
        assert_eq!(expand("margin-top", "-0px").unwrap()[0].1, "0px");
        assert_eq!(expand("transform", "translate(0, 10px)").unwrap()[0].1, "translate(0px, 10px)");
        assert_eq!(expand("width", "calc(100% - 10px)").unwrap()[0].1, "calc(100% - 10px)");
    }
}
