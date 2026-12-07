//! Math functions: `calc()`, `min()`, `max()` and `clamp()`
//! ([CSS Values 4 §10]).
//!
//! Parsing builds a type-checked [`CalcNode`] tree. Evaluation happens at
//! computed-value time, when font-relative and viewport units are known; the
//! result is linear in the percentage basis (`px + percent`), which layout
//! resolves once the containing block is known (Blink's
//! `CalculationValue` with its pixel and percent parts).
//!
//! `min()` / `max()` / `clamp()` whose arguments mix lengths and
//! percentages cannot be linearised before layout ([`CalcNode::is_linear`]);
//! their computed value keeps the tree with lengths in px
//! ([`CalcNode::absolutize`]) and layout evaluates it exactly with
//! [`CalcNode::resolve`], as Blink's `CalculationExpressionNode` does.
//!
//! [CSS Values 4 §10]: https://www.w3.org/TR/css-values-4/#math

use crate::tokenizer::Token;
use crate::values::{Length, Parser};

/// A node of a math-function expression.
#[derive(Clone, Debug, PartialEq)]
pub enum CalcNode {
    /// A length (never itself a [`Length::Calc`]).
    Length(Length),
    /// A percentage, 0–100 scale.
    Percent(f32),
    /// A plain number.
    Number(f32),
    /// The sum of the terms (subtraction is a negated term).
    Sum(Vec<CalcNode>),
    /// `-x`.
    Negate(Box<CalcNode>),
    /// `a * b`; at most one factor is not a number.
    Product(Box<CalcNode>, Box<CalcNode>),
    /// `a / b`; the divisor is a number.
    Quotient(Box<CalcNode>, Box<CalcNode>),
    /// `min(a, b, …)`.
    Min(Vec<CalcNode>),
    /// `max(a, b, …)`.
    Max(Vec<CalcNode>),
    /// `clamp(min, value, max)`.
    Clamp(Box<[CalcNode; 3]>),
}

/// What a math expression resolves to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcKind {
    /// A `<number>`.
    Number,
    /// A `<length>`, or a `<length-percentage>` when `percent` is set.
    Dimension {
        /// Whether a percentage appears anywhere in the expression.
        percent: bool,
    },
}

impl CalcKind {
    fn is_number(self) -> bool {
        self == CalcKind::Number
    }

    /// The type of a sum or comparison of two operands, if compatible.
    fn add(self, other: CalcKind) -> Option<CalcKind> {
        match (self, other) {
            (CalcKind::Number, CalcKind::Number) => Some(CalcKind::Number),
            (CalcKind::Dimension { percent: a }, CalcKind::Dimension { percent: b }) => Some(CalcKind::Dimension { percent: a || b }),
            _ => None,
        }
    }
}

/// An evaluated expression: `px + percent% of the basis` (for a number,
/// `px` holds the number).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Linear {
    /// Absolute part in px (or the value of a number).
    pub px: f32,
    /// Percentage part, 0–100 scale.
    pub percent: f32,
}

/// Whether `name` (a lower-cased function token) is a math function.
#[must_use]
pub fn is_math_function(name: &str) -> bool {
    matches!(name, "calc" | "-webkit-calc" | "min" | "max" | "clamp")
}

/// Parses the arguments of the math function `name`, returning the tree and
/// its type. `None` for syntax or type errors.
#[must_use]
pub fn parse_math_function(name: &str, args: &[Token]) -> Option<(CalcNode, CalcKind)> {
    match name {
        "calc" | "-webkit-calc" => whole(args, sum),
        "min" | "max" => {
            let mut kind: Option<CalcKind> = None;
            let mut items = Vec::new();
            for arg in split_commas(args) {
                let (node, k) = whole(arg, sum)?;
                kind = Some(match kind {
                    None => k,
                    Some(prev) => prev.add(k)?,
                });
                items.push(node);
            }
            let kind = kind?;
            Some((if name == "min" { CalcNode::Min(items) } else { CalcNode::Max(items) }, kind))
        }
        "clamp" => {
            let parts = split_commas(args);
            let [a, b, c] = parts.as_slice() else { return None };
            let (a, ka) = whole(a, sum)?;
            let (b, kb) = whole(b, sum)?;
            let (c, kc) = whole(c, sum)?;
            let kind = ka.add(kb)?.add(kc)?;
            Some((CalcNode::Clamp(Box::new([a, b, c])), kind))
        }
        _ => None,
    }
}

/// Parses all of `tokens` with `f`.
fn whole(tokens: &[Token], f: fn(&mut Parser<'_>) -> Option<(CalcNode, CalcKind)>) -> Option<(CalcNode, CalcKind)> {
    let mut p = Parser::new(tokens);
    let r = f(&mut p)?;
    p.is_exhausted().then_some(r)
}

/// Splits function arguments at top-level commas.
fn split_commas(tokens: &[Token]) -> Vec<&[Token]> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, t) in tokens.iter().enumerate() {
        match t {
            Token::Function(_) | Token::LeftParen => depth += 1,
            Token::RightParen => depth -= 1,
            Token::Comma if depth == 0 => {
                out.push(&tokens[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&tokens[start..]);
    out
}

/// `<calc-sum> = <calc-product> [ [ '+' | '-' ] <calc-product> ]*`
fn sum(p: &mut Parser<'_>) -> Option<(CalcNode, CalcKind)> {
    let (first, mut kind) = product(p)?;
    let mut terms = vec![first];
    loop {
        let negate = match p.peek() {
            Some(Token::Delim('+')) => false,
            Some(Token::Delim('-')) => true,
            _ => break,
        };
        p.next();
        let (term, k) = product(p)?;
        kind = kind.add(k)?;
        terms.push(if negate { CalcNode::Negate(Box::new(term)) } else { term });
    }
    let node = if terms.len() == 1 { terms.pop()? } else { CalcNode::Sum(terms) };
    Some((node, kind))
}

/// `<calc-product> = <calc-value> [ [ '*' | '/' ] <calc-value> ]*`
fn product(p: &mut Parser<'_>) -> Option<(CalcNode, CalcKind)> {
    let (mut node, mut kind) = value(p)?;
    loop {
        let divide = match p.peek() {
            Some(Token::Delim('*')) => false,
            Some(Token::Delim('/')) => true,
            _ => break,
        };
        p.next();
        let (rhs, rk) = value(p)?;
        if divide {
            if !rk.is_number() {
                return None;
            }
            node = CalcNode::Quotient(Box::new(node), Box::new(rhs));
        } else {
            kind = match (kind.is_number(), rk.is_number()) {
                (true, _) => rk,
                (false, true) => kind,
                (false, false) => return None,
            };
            node = CalcNode::Product(Box::new(node), Box::new(rhs));
        }
    }
    Some((node, kind))
}

/// `<calc-value> = <number> | <dimension> | <percentage> | ( <calc-sum> )`,
/// or a nested math function.
fn value(p: &mut Parser<'_>) -> Option<(CalcNode, CalcKind)> {
    match p.next()? {
        Token::Number { value, .. } => Some((CalcNode::Number(*value), CalcKind::Number)),
        Token::Percentage(v) => Some((CalcNode::Percent(*v), CalcKind::Dimension { percent: true })),
        Token::Dimension { value, unit } => {
            Some((CalcNode::Length(Length::from_unit(*value, unit)?), CalcKind::Dimension { percent: false }))
        }
        Token::LeftParen => {
            let args = p.function_args();
            whole(args, sum)
        }
        Token::Function(name) if is_math_function(name) => {
            let name = name.clone();
            let args = p.function_args();
            parse_math_function(&name, args)
        }
        _ => None,
    }
}

impl CalcNode {
    /// Evaluates the expression, resolving lengths with `length` (which
    /// returns px).
    pub fn eval(&self, length: &dyn Fn(&Length) -> f32) -> Linear {
        match self {
            CalcNode::Length(l) => Linear { px: length(l), percent: 0.0 },
            CalcNode::Percent(p) => Linear { px: 0.0, percent: *p },
            CalcNode::Number(n) => Linear { px: *n, percent: 0.0 },
            CalcNode::Sum(terms) => terms.iter().fold(Linear::default(), |acc, t| {
                let v = t.eval(length);
                Linear { px: acc.px + v.px, percent: acc.percent + v.percent }
            }),
            CalcNode::Negate(t) => {
                let v = t.eval(length);
                Linear { px: -v.px, percent: -v.percent }
            }
            CalcNode::Product(a, b) => {
                // Type checking guarantees one side is a number.
                let (va, vb) = (a.eval(length), b.eval(length));
                if a.is_number() {
                    Linear { px: vb.px * va.px, percent: vb.percent * va.px }
                } else {
                    Linear { px: va.px * vb.px, percent: va.percent * vb.px }
                }
            }
            CalcNode::Quotient(a, b) => {
                let (va, d) = (a.eval(length), b.eval(length).px);
                Linear { px: va.px / d, percent: va.percent / d }
            }
            CalcNode::Min(items) => compare(items.iter().map(|i| i.eval(length)), f32::min),
            CalcNode::Max(items) => compare(items.iter().map(|i| i.eval(length)), f32::max),
            CalcNode::Clamp(abc) => {
                let [lo, v, hi] = [abc[0].eval(length), abc[1].eval(length), abc[2].eval(length)];
                // clamp(lo, v, hi) = max(lo, min(v, hi)).
                let inner = compare([v, hi].into_iter(), f32::min);
                compare([lo, inner].into_iter(), f32::max)
            }
        }
    }

    /// Whether this node is a plain number (sufficient for products, whose
    /// operands were type-checked).
    fn is_number(&self) -> bool {
        match self {
            CalcNode::Number(_) => true,
            CalcNode::Length(_) | CalcNode::Percent(_) => false,
            CalcNode::Sum(t) | CalcNode::Min(t) | CalcNode::Max(t) => t.first().is_some_and(CalcNode::is_number),
            CalcNode::Negate(t) => t.is_number(),
            CalcNode::Product(a, b) => a.is_number() && b.is_number(),
            CalcNode::Quotient(a, _) => a.is_number(),
            CalcNode::Clamp(abc) => abc[1].is_number(),
        }
    }

    /// Evaluates the expression with percentages resolved against `basis`
    /// (exact for `min()`/`max()`/`clamp()` too).
    pub fn resolve(&self, basis: f32, length: &dyn Fn(&Length) -> f32) -> f32 {
        let r = |n: &CalcNode| n.resolve(basis, length);
        match self {
            CalcNode::Length(l) => length(l),
            CalcNode::Percent(p) => basis * p / 100.0,
            CalcNode::Number(n) => *n,
            CalcNode::Sum(terms) => terms.iter().map(r).sum(),
            CalcNode::Negate(t) => -r(t),
            CalcNode::Product(a, b) => r(a) * r(b),
            CalcNode::Quotient(a, b) => r(a) / r(b),
            CalcNode::Min(items) => items.iter().map(r).fold(f32::INFINITY, f32::min),
            CalcNode::Max(items) => items.iter().map(r).fold(f32::NEG_INFINITY, f32::max),
            CalcNode::Clamp(abc) => r(&abc[0]).max(r(&abc[1]).min(r(&abc[2]))),
        }
    }

    /// Whether linear evaluation ([`Self::eval`]) is exact: no `min()`,
    /// `max()` or `clamp()` compares operands that contain percentages.
    #[must_use]
    pub fn is_linear(&self) -> bool {
        match self {
            CalcNode::Length(_) | CalcNode::Percent(_) | CalcNode::Number(_) => true,
            CalcNode::Sum(t) => t.iter().all(CalcNode::is_linear),
            CalcNode::Negate(t) => t.is_linear(),
            CalcNode::Product(a, b) | CalcNode::Quotient(a, b) => a.is_linear() && b.is_linear(),
            CalcNode::Min(t) | CalcNode::Max(t) => t.iter().all(|n| n.is_linear() && !n.has_percent()),
            CalcNode::Clamp(abc) => abc.iter().all(|n| n.is_linear() && !n.has_percent()),
        }
    }

    fn has_percent(&self) -> bool {
        match self {
            CalcNode::Percent(_) => true,
            CalcNode::Length(_) | CalcNode::Number(_) => false,
            CalcNode::Sum(t) | CalcNode::Min(t) | CalcNode::Max(t) => t.iter().any(CalcNode::has_percent),
            CalcNode::Negate(t) => t.has_percent(),
            CalcNode::Product(a, b) | CalcNode::Quotient(a, b) => a.has_percent() || b.has_percent(),
            CalcNode::Clamp(abc) => abc.iter().any(CalcNode::has_percent),
        }
    }

    /// A copy with every length resolved to px by `length`, leaving only
    /// px, percentages and numbers (the computed value of a math function).
    #[must_use]
    pub fn absolutize(&self, length: &dyn Fn(&Length) -> f32) -> CalcNode {
        let a = |n: &CalcNode| n.absolutize(length);
        match self {
            CalcNode::Length(l) => CalcNode::Length(Length::Px(length(l))),
            CalcNode::Percent(_) | CalcNode::Number(_) => self.clone(),
            CalcNode::Sum(t) => CalcNode::Sum(t.iter().map(a).collect()),
            CalcNode::Negate(t) => CalcNode::Negate(Box::new(a(t))),
            CalcNode::Product(x, y) => CalcNode::Product(Box::new(a(x)), Box::new(a(y))),
            CalcNode::Quotient(x, y) => CalcNode::Quotient(Box::new(a(x)), Box::new(a(y))),
            CalcNode::Min(t) => CalcNode::Min(t.iter().map(a).collect()),
            CalcNode::Max(t) => CalcNode::Max(t.iter().map(a).collect()),
            CalcNode::Clamp(abc) => CalcNode::Clamp(Box::new([a(&abc[0]), a(&abc[1]), a(&abc[2])])),
        }
    }

    /// Evaluates a number-only expression without any context.
    #[must_use]
    pub fn eval_number(&self) -> f32 {
        self.eval(&|_| 0.0).px
    }
}

/// `min()`/`max()` of linear values. Exact when the operands agree on the
/// percentage part (in particular, when none has one); otherwise the
/// operands are compared at a basis of 0.
fn compare(mut items: impl Iterator<Item = Linear>, pick: fn(f32, f32) -> f32) -> Linear {
    let Some(first) = items.next() else { return Linear::default() };
    items.fold(first, |best, v| {
        if best.percent == v.percent {
            Linear { px: pick(best.px, v.px), percent: v.percent }
        } else if best.px == v.px {
            Linear { px: v.px, percent: pick(best.percent, v.percent) }
        } else if pick(best.px, v.px) == v.px {
            v
        } else {
            best
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::tokenize;

    fn eval(src: &str) -> Option<(Linear, CalcKind)> {
        let toks = tokenize(src);
        let Some(Token::Function(name)) = toks.first() else { return None };
        let mut p = Parser::new(&toks[1..]);
        let args = p.function_args();
        let (node, kind) = parse_math_function(name, args)?;
        let px = |l: &Length| match l {
            Length::Px(v) => *v,
            Length::Em(v) => v * 10.0,
            Length::Vh(v) => v * 6.0,
            _ => f32::NAN,
        };
        Some((node.eval(&px), kind))
    }

    fn lin(px: f32, percent: f32) -> Linear {
        Linear { px, percent }
    }

    #[test]
    fn arithmetic() {
        assert_eq!(eval("calc(100% - 20px)").unwrap(), (lin(-20.0, 100.0), CalcKind::Dimension { percent: true }));
        assert_eq!(eval("calc(2em + 3px * 2)").unwrap().0, lin(26.0, 0.0));
        assert_eq!(eval("calc((10px + 2em) / 2)").unwrap().0, lin(15.0, 0.0));
        assert_eq!(eval("calc(50% - 4px / 2)").unwrap().0, lin(-2.0, 50.0));
        assert_eq!(eval("calc(-1 * 8px)").unwrap().0, lin(-8.0, 0.0));
        assert_eq!(eval("calc(1 + 2 * 3)").unwrap(), (lin(7.0, 0.0), CalcKind::Number));
    }

    #[test]
    fn comparisons() {
        assert_eq!(eval("min(max(calc(100vh - 200px), 300px), 500px)").unwrap().0, lin(400.0, 0.0));
        assert_eq!(eval("max(10px, 2em)").unwrap().0, lin(20.0, 0.0));
        assert_eq!(eval("clamp(10px, 50vh, 100px)").unwrap().0, lin(100.0, 0.0));
        assert_eq!(eval("min(50%, 80%)").unwrap().0, lin(0.0, 50.0));
    }

    #[test]
    fn exact_resolution_with_a_basis() {
        let toks = tokenize("clamp(30px, 50% - 300px, 90px)");
        let Some(Token::Function(name)) = toks.first() else { panic!() };
        let mut p = Parser::new(&toks[1..]);
        let (node, _) = parse_math_function(name, p.function_args()).unwrap();
        assert!(!node.is_linear());
        let px = |l: &Length| if let Length::Px(v) = l { *v } else { f32::NAN };
        assert_eq!(node.resolve(784.0, &px), 90.0);
        assert_eq!(node.resolve(660.0, &px), 30.0);
        assert_eq!(node.resolve(700.0, &px), 50.0);
        assert!(parse_math_function("calc", &tokenize("100% - 2px")).unwrap().0.is_linear());
    }

    #[test]
    fn type_errors() {
        assert!(eval("calc(10px + 2)").is_none(), "length + number");
        assert!(eval("calc(10px * 2px)").is_none(), "length * length");
        assert!(eval("calc(10px / 2px)").is_none(), "division by a length");
        assert!(eval("calc(10deg)").is_none(), "angles are not supported");
        assert!(eval("calc(10px +)").is_none());
        assert!(eval("clamp(1px, 2px)").is_none());
    }
}
