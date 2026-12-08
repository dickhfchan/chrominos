//! Container size queries (CSS Conditional 5 §6, `@container`).
//!
//! A rule inside `@container [name] <condition>` applies to an element when
//! its nearest ancestor that is a query container (`container-type` other
//! than `normal`, and named `name` if a name is given) satisfies the
//! condition. Supported: the size features `width`, `height`,
//! `inline-size`, `block-size` (horizontal writing only), `aspect-ratio`
//! and `orientation`, in `name: value` form with `min-`/`max-` prefixes and
//! in range syntax (`width >= 600px`, `400px < width <= 800px`), combined
//! with `and`, `or` and `not`. Style queries (`style(…)`) and unknown
//! features are unknown, which makes the condition false, as the spec
//! requires.

use crate::tokenizer::Token;
use crate::values::{Length, Parser, parse_length};

/// One `@container` prelude: an optional container name and a condition.
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerCondition {
    /// The container name the query is limited to.
    pub name: Option<String>,
    query: Query,
}

#[derive(Clone, Debug, PartialEq)]
enum Query {
    And(Vec<Query>),
    Or(Vec<Query>),
    Not(Box<Query>),
    Feature(Feature),
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Axis {
    Width,
    Height,
    AspectRatio,
    Orientation(bool), // portrait?
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cmp {
    Ge,
    Le,
    Gt,
    Lt,
    Eq,
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Length(Length),
    Ratio(f32),
}

#[derive(Clone, Debug, PartialEq)]
struct Feature {
    axis: Axis,
    /// Each comparison as `size <cmp> value`.
    tests: Vec<(Cmp, Value)>,
}

/// The size a query container offers: its content box, on the axes its
/// `container-type` makes queryable.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ContainerSize {
    /// Content-box width, if queryable (`inline-size` or `size`).
    pub width: Option<f32>,
    /// Content-box height, if queryable (`size`).
    pub height: Option<f32>,
    /// The container's font size, for `em` in the query.
    pub font_size: f32,
    /// The root's font size, for `rem`.
    pub root_font_size: f32,
    /// The viewport, for `vw`/`vh`.
    pub viewport: (f32, f32),
}

impl ContainerCondition {
    /// Parses an `@container` prelude.
    #[must_use]
    pub fn parse(tokens: &[Token]) -> Option<Self> {
        let mut p = Parser::new(tokens);
        p.skip_ws();
        let mut name = None;
        if let Some(Token::Ident(id)) = p.peek()
            && !matches!(id.to_ascii_lowercase().as_str(), "not" | "and" | "or" | "none")
        {
            name = Some(id.clone());
            p.next();
        }
        let query = parse_condition(&mut p)?;
        p.skip_ws();
        p.is_exhausted().then_some(Self { name, query })
    }

    /// Whether the condition holds for a container of `size` (unknown,
    /// such as a height asked of an `inline-size` container, is false).
    #[must_use]
    pub fn matches(&self, size: &ContainerSize) -> bool {
        eval(&self.query, size) == Some(true)
    }

    /// Whether the condition asks for the container's height, so only a
    /// `size` container can answer it.
    #[must_use]
    pub fn needs_height(&self) -> bool {
        fn walk(q: &Query) -> bool {
            match q {
                Query::And(v) | Query::Or(v) => v.iter().any(walk),
                Query::Not(q) => walk(q),
                Query::Feature(f) => !matches!(f.axis, Axis::Width),
                Query::Unknown => false,
            }
        }
        walk(&self.query)
    }
}

/// `<container-condition>`: `not <query>`, or queries joined by all `and`
/// or all `or`.
fn parse_condition(p: &mut Parser<'_>) -> Option<Query> {
    p.skip_ws();
    if p.keyword("not") {
        return Some(Query::Not(Box::new(parse_in_parens(p)?)));
    }
    let first = parse_in_parens(p)?;
    let mut items = vec![first];
    let mut joiner: Option<&str> = None;
    loop {
        p.skip_ws();
        let j = if p.keyword("and") {
            "and"
        } else if p.keyword("or") {
            "or"
        } else {
            break;
        };
        if joiner.is_some_and(|k| k != j) {
            return None; // mixing `and` and `or` needs parentheses
        }
        joiner = Some(j);
        items.push(parse_in_parens(p)?);
    }
    Some(match (joiner, items.len()) {
        (_, 1) => items.pop()?,
        (Some("or"), _) => Query::Or(items),
        _ => Query::And(items),
    })
}

/// `( <condition> )`, `( <size-feature> )` or a function (`style(…)`,
/// unknown).
fn parse_in_parens(p: &mut Parser<'_>) -> Option<Query> {
    p.skip_ws();
    match p.next()? {
        Token::LeftParen => {
            let mut inner = Vec::new();
            let mut depth = 1;
            while let Some(t) = p.next() {
                match t {
                    Token::LeftParen | Token::Function(_) => depth += 1,
                    Token::RightParen => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                inner.push(t.clone());
            }
            let mut ip = Parser::new(&inner);
            ip.skip_ws();
            // A nested condition starts with `(` or `not`.
            if matches!(ip.peek(), Some(Token::LeftParen)) || matches!(ip.peek(), Some(Token::Ident(k)) if k.eq_ignore_ascii_case("not")) {
                let q = parse_condition(&mut ip)?;
                ip.skip_ws();
                return ip.is_exhausted().then_some(q);
            }
            Some(parse_feature(&inner).map_or(Query::Unknown, Query::Feature))
        }
        Token::Function(_) => {
            p.function_args();
            Some(Query::Unknown)
        }
        _ => None,
    }
}

fn axis(name: &str) -> Option<Axis> {
    Some(match name {
        "width" | "inline-size" => Axis::Width,
        "height" | "block-size" => Axis::Height,
        "aspect-ratio" => Axis::AspectRatio,
        _ => return None,
    })
}

fn parse_value(p: &mut Parser<'_>, ax: Axis) -> Option<Value> {
    p.skip_ws();
    if ax == Axis::AspectRatio {
        let num = |p: &mut Parser<'_>| match p.next()? {
            Token::Number { value, .. } => Some(*value),
            _ => None,
        };
        let a = num(p)?;
        p.skip_ws();
        let b = if matches!(p.peek(), Some(Token::Delim('/'))) {
            p.next();
            p.skip_ws();
            num(p)?
        } else {
            1.0
        };
        return (b > 0.0).then_some(Value::Ratio(a / b));
    }
    parse_length(p).map(Value::Length)
}

fn parse_op(p: &mut Parser<'_>) -> Option<Cmp> {
    p.skip_ws();
    let mut op = String::new();
    while let Some(Token::Delim(c)) = p.peek() {
        if !matches!(c, '<' | '>' | '=') {
            break;
        }
        op.push(*c);
        p.next();
    }
    Some(match op.as_str() {
        ">=" => Cmp::Ge,
        "<=" => Cmp::Le,
        ">" => Cmp::Gt,
        "<" => Cmp::Lt,
        "=" => Cmp::Eq,
        _ => return None,
    })
}

fn flip(c: Cmp) -> Cmp {
    match c {
        Cmp::Ge => Cmp::Le,
        Cmp::Le => Cmp::Ge,
        Cmp::Gt => Cmp::Lt,
        Cmp::Lt => Cmp::Gt,
        Cmp::Eq => Cmp::Eq,
    }
}

/// `name: value` (with `min-`/`max-`), `name <op> value`,
/// `value <op> name` or `value <op> name <op> value`.
fn parse_feature(tokens: &[Token]) -> Option<Feature> {
    let mut p = Parser::new(tokens);
    p.skip_ws();
    if let Some(Token::Ident(raw)) = p.peek() {
        let name = raw.to_ascii_lowercase();
        p.next();
        p.skip_ws();
        if matches!(p.peek(), Some(Token::Colon)) {
            p.next();
            if name == "orientation" {
                p.skip_ws();
                let v = p.ident()?;
                return Some(Feature { axis: Axis::Orientation(v.eq_ignore_ascii_case("portrait")), tests: Vec::new() });
            }
            let (cmp, base) = if let Some(b) = name.strip_prefix("min-") {
                (Cmp::Ge, b)
            } else if let Some(b) = name.strip_prefix("max-") {
                (Cmp::Le, b)
            } else {
                (Cmp::Eq, name.as_str())
            };
            let ax = axis(base)?;
            let v = parse_value(&mut p, ax)?;
            p.skip_ws();
            return p.is_exhausted().then(|| Feature { axis: ax, tests: vec![(cmp, v)] });
        }
        let ax = axis(&name)?;
        let cmp = parse_op(&mut p)?;
        let v = parse_value(&mut p, ax)?;
        p.skip_ws();
        return p.is_exhausted().then(|| Feature { axis: ax, tests: vec![(cmp, v)] });
    }
    // `value <op> name [<op> value]`: the value comes first.
    let probe = |p: &mut Parser<'_>| parse_value(p, Axis::Width).or_else(|| parse_value(p, Axis::AspectRatio));
    let first = probe(&mut p)?;
    let op1 = parse_op(&mut p)?;
    p.skip_ws();
    let ax = axis(&p.ident()?.to_ascii_lowercase())?;
    let mut tests = vec![(flip(op1), first)];
    p.skip_ws();
    if !p.is_exhausted() {
        let op2 = parse_op(&mut p)?;
        tests.push((op2, parse_value(&mut p, ax)?));
    }
    p.skip_ws();
    p.is_exhausted().then_some(Feature { axis: ax, tests })
}

fn px(l: &Length, s: &ContainerSize) -> f32 {
    match *l {
        Length::Calc(ref node) => node.eval(&|l| px(l, s)).px,
        Length::Px(v) => v,
        Length::Em(v) => v * s.font_size,
        Length::Rem(v) => v * s.root_font_size,
        Length::Ex(v) | Length::Ch(v) => v * s.font_size / 2.0,
        Length::Vw(v) => v * s.viewport.0 / 100.0,
        Length::Vh(v) => v * s.viewport.1 / 100.0,
        Length::Vmin(v) => v * s.viewport.0.min(s.viewport.1) / 100.0,
        Length::Vmax(v) => v * s.viewport.0.max(s.viewport.1) / 100.0,
    }
}

fn compare(actual: f32, cmp: Cmp, expected: f32) -> bool {
    match cmp {
        Cmp::Ge => actual >= expected,
        Cmp::Le => actual <= expected,
        Cmp::Gt => actual > expected,
        Cmp::Lt => actual < expected,
        Cmp::Eq => (actual - expected).abs() < 0.01,
    }
}

/// Three-valued evaluation (CSS Conditional 5 §6.2): `None` is unknown.
fn eval(q: &Query, s: &ContainerSize) -> Option<bool> {
    match q {
        Query::And(v) => v.iter().try_fold(true, |acc, q| Some(acc && eval(q, s)?)),
        Query::Or(v) => {
            let mut unknown = false;
            for q in v {
                match eval(q, s) {
                    Some(true) => return Some(true),
                    None => unknown = true,
                    Some(false) => {}
                }
            }
            if unknown { None } else { Some(false) }
        }
        Query::Not(q) => eval(q, s).map(|b| !b),
        Query::Unknown => None,
        Query::Feature(f) => {
            let actual = match f.axis {
                Axis::Width => s.width?,
                Axis::Height => s.height?,
                Axis::AspectRatio => s.width? / s.height?.max(f32::MIN_POSITIVE),
                Axis::Orientation(portrait) => return Some((s.height? >= s.width?) == portrait),
            };
            Some(f.tests.iter().all(|(cmp, v)| {
                let expected = match v {
                    Value::Length(l) => px(l, s),
                    Value::Ratio(r) => *r,
                };
                compare(actual, *cmp, expected)
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::tokenize;

    fn cond(s: &str) -> ContainerCondition {
        ContainerCondition::parse(&tokenize(s)).unwrap_or_else(|| panic!("{s}"))
    }

    fn size(w: f32, h: Option<f32>) -> ContainerSize {
        ContainerSize { width: Some(w), height: h, font_size: 16.0, root_font_size: 16.0, viewport: (800.0, 600.0) }
    }

    #[test]
    fn size_queries() {
        let c = cond("srp (min-width: 800px)");
        assert_eq!(c.name.as_deref(), Some("srp"));
        assert!(c.matches(&size(800.0, None)) && !c.matches(&size(799.0, None)));
        assert!(cond("(max-width: 799.98px)").matches(&size(799.0, None)));
        assert!(cond("(width >= 50em)").matches(&size(800.0, None)));
        assert!(cond("(400px < width <= 800px)").matches(&size(800.0, None)));
        assert!(!cond("(400px < width <= 800px)").matches(&size(400.0, None)));
        assert!(cond("(min-width: 100px) and (max-width: 900px)").matches(&size(500.0, None)));
        assert!(cond("(max-width: 100px) or (min-width: 400px)").matches(&size(500.0, None)));
        assert!(cond("not (max-width: 100px)").matches(&size(500.0, None)));
        // A height asked of an inline-size container is unknown: false,
        // and so is its negation.
        assert!(!cond("(min-height: 1px)").matches(&size(500.0, None)));
        assert!(!cond("not (min-height: 1px)").matches(&size(500.0, None)));
        assert!(cond("(min-height: 1px)").needs_height());
        assert!(cond("(orientation: landscape)").matches(&size(500.0, Some(100.0))));
        assert!(cond("(aspect-ratio > 2/1)").matches(&size(500.0, Some(100.0))));
        assert!(!cond("style(--x: 1)").matches(&size(500.0, None)));
        assert!(ContainerCondition::parse(&tokenize("(a: 1) and (b: 2) or (c: 3)")).is_none());
    }
}
