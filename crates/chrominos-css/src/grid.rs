//! CSS Grid Layout 1 values (§7–§8): track lists, template areas, line
//! placement and the auto-placement flow.
//!
//! The track types are generic over the length type `L`, so the cascade
//! can keep the specified form ([`LengthPercentage`]) and computed styles
//! the computed one, converting with `map`.

use crate::tokenizer::Token;
use crate::values::{LengthPercentage, Parser, parse_length_percentage};

/// A track breadth (§7.2.1): the min or max of a track sizing function.
#[derive(Clone, Debug, PartialEq)]
pub enum Breadth<L> {
    /// A length or percentage of the grid container's content box.
    Length(L),
    /// A flexible `fr` share (a max breadth only).
    Fr(f32),
    /// `auto`.
    Auto,
    /// `min-content`.
    MinContent,
    /// `max-content`.
    MaxContent,
}

/// One track sizing function: `minmax(min, max)`, with `fit-content(L)`
/// as `minmax(auto, max-content)` clamped to `L`.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackSize<L> {
    /// The minimum sizing function (never `fr`).
    pub min: Breadth<L>,
    /// The maximum sizing function.
    pub max: Breadth<L>,
    /// `fit-content(L)`'s limit.
    pub fit_content: Option<L>,
}

/// `repeat(auto-fill | auto-fit, …)`: repeated as often as fits, once the
/// container's size is known.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoRepeat<L> {
    /// The index in [`TrackList::tracks`] where the repetitions go.
    pub at: usize,
    /// `auto-fit`: empty repetitions collapse.
    pub fit: bool,
    /// The repeated tracks.
    pub tracks: Vec<TrackSize<L>>,
    /// Line names inside the repetition, `tracks.len() + 1` entries.
    pub line_names: Vec<Vec<String>>,
}

/// `grid-template-columns` / `grid-template-rows`: explicit tracks with
/// integer repetitions expanded, and the names of the lines between them.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackList<L> {
    /// The tracks; empty for `none`.
    pub tracks: Vec<TrackSize<L>>,
    /// Names for each line, `tracks.len() + 1` entries (empty for `none`).
    pub line_names: Vec<Vec<String>>,
    /// An auto repetition, if any.
    pub auto_repeat: Option<AutoRepeat<L>>,
}

impl<L> Default for TrackList<L> {
    fn default() -> Self {
        Self { tracks: Vec::new(), line_names: Vec::new(), auto_repeat: None }
    }
}

impl<L> Breadth<L> {
    /// Converts the length type.
    pub fn map<M>(&self, f: &impl Fn(&L) -> M) -> Breadth<M> {
        match self {
            Self::Length(l) => Breadth::Length(f(l)),
            Self::Fr(v) => Breadth::Fr(*v),
            Self::Auto => Breadth::Auto,
            Self::MinContent => Breadth::MinContent,
            Self::MaxContent => Breadth::MaxContent,
        }
    }
}

impl<L> TrackSize<L> {
    /// `auto`, the initial `grid-auto-rows`/`columns`.
    #[must_use]
    pub fn auto() -> Self {
        Self { min: Breadth::Auto, max: Breadth::Auto, fit_content: None }
    }

    /// Converts the length type.
    pub fn map<M>(&self, f: &impl Fn(&L) -> M) -> TrackSize<M> {
        TrackSize { min: self.min.map(f), max: self.max.map(f), fit_content: self.fit_content.as_ref().map(f) }
    }
}

impl<L> TrackList<L> {
    /// Converts the length type.
    pub fn map<M>(&self, f: &impl Fn(&L) -> M) -> TrackList<M> {
        TrackList {
            tracks: self.tracks.iter().map(|t| t.map(f)).collect(),
            line_names: self.line_names.clone(),
            auto_repeat: self.auto_repeat.as_ref().map(|r| AutoRepeat {
                at: r.at,
                fit: r.fit,
                tracks: r.tracks.iter().map(|t| t.map(f)).collect(),
                line_names: r.line_names.clone(),
            }),
        }
    }
}

/// `grid-template-areas` (§7.3): named rectangles of cells.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GridAreas {
    /// Rows in the template.
    pub rows: usize,
    /// Columns in the template.
    pub columns: usize,
    /// Each area with its lines `[row-start, row-end, column-start,
    /// column-end]` (1-based).
    pub areas: Vec<(String, [i32; 4])>,
}

/// A grid placement property (`grid-row-start` etc., §8.3).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum GridLine {
    /// `auto`.
    #[default]
    Auto,
    /// `<integer> [<ident>]`: the nth line (named so, if a name is given);
    /// negative counts from the end.
    Line(i32, Option<String>),
    /// `span [<integer>] [<ident>]`.
    Span(u32, Option<String>),
    /// A lone `<ident>`: an area's start or end line, or the first line so
    /// named.
    Ident(String),
}

/// `grid-auto-flow` (§8.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct AutoFlow {
    /// `column`: auto-placed items fill columns first.
    pub column: bool,
    /// `dense`: fill earlier holes.
    pub dense: bool,
}

fn fr(p: &mut Parser<'_>) -> Option<f32> {
    p.try_parse(|p| match p.next()? {
        Token::Dimension { value, unit } if unit == "fr" && *value >= 0.0 => Some(*value),
        _ => None,
    })
}

fn non_negative(l: LengthPercentage) -> Option<LengthPercentage> {
    let negative = match &l {
        LengthPercentage::Length(l) => l.is_negative(),
        LengthPercentage::Percent(v) => *v < 0.0,
        LengthPercentage::Calc(_) => false,
    };
    (!negative).then_some(l)
}

/// `<track-breadth>` (with `fr`) or `<inflexible-breadth>` (without).
fn breadth(p: &mut Parser<'_>, flexible: bool) -> Option<Breadth<LengthPercentage>> {
    if flexible && let Some(v) = fr(p) {
        return Some(Breadth::Fr(v));
    }
    if let Some(kw) = p.try_parse(|p| match p.ident()?.as_str() {
        "auto" => Some(Breadth::Auto),
        "min-content" => Some(Breadth::MinContent),
        "max-content" => Some(Breadth::MaxContent),
        _ => None,
    }) {
        return Some(kw);
    }
    p.try_parse(|p| non_negative(parse_length_percentage(p)?)).map(Breadth::Length)
}

/// `<track-size>`.
fn track_size(p: &mut Parser<'_>) -> Option<TrackSize<LengthPercentage>> {
    if let Some(Token::Function(name)) = p.peek() {
        let name = name.to_ascii_lowercase();
        if name == "minmax" || name == "fit-content" {
            return p.try_parse(|p| {
                p.next();
                let args = p.function_args();
                let mut a = Parser::new(args);
                let t = if name == "minmax" {
                    let min = breadth(&mut a, false)?;
                    if !matches!(a.next(), Some(Token::Comma)) {
                        return None;
                    }
                    let max = breadth(&mut a, true)?;
                    TrackSize { min, max, fit_content: None }
                } else {
                    let l = non_negative(parse_length_percentage(&mut a)?)?;
                    TrackSize { min: Breadth::Auto, max: Breadth::MaxContent, fit_content: Some(l) }
                };
                a.is_exhausted().then_some(t)
            });
        }
    }
    let b = breadth(p, true)?;
    Some(match b {
        // A lone flexible size is `minmax(auto, <flex>)` (§7.2.3).
        Breadth::Fr(_) => TrackSize { min: Breadth::Auto, max: b, fit_content: None },
        _ => TrackSize { min: b.clone(), max: b, fit_content: None },
    })
}

/// `[ <custom-ident>* ]`, if next.
fn line_names(p: &mut Parser<'_>) -> Option<Vec<String>> {
    p.try_parse(|p| {
        if !matches!(p.next()?, Token::LeftBracket) {
            return None;
        }
        let mut names = Vec::new();
        loop {
            match p.next()? {
                Token::RightBracket => return Some(names),
                Token::Ident(n) if !matches!(n.to_ascii_lowercase().as_str(), "span" | "auto") => names.push(n.clone()),
                _ => return None,
            }
        }
    })
}

/// Parses the tracks and names of a list (or of a `repeat()` body) into
/// `tracks`/`names`, where `names` already holds the names of the line
/// before the first track.
fn track_run(
    p: &mut Parser<'_>,
    tracks: &mut Vec<TrackSize<LengthPercentage>>,
    names: &mut Vec<Vec<String>>,
    allow_repeat: bool,
    auto: &mut Option<AutoRepeat<LengthPercentage>>,
) -> Option<()> {
    loop {
        if let Some(n) = line_names(p) {
            names.last_mut()?.extend(n);
            continue;
        }
        if allow_repeat
            && let Some(Token::Function(f)) = p.peek()
            && f.eq_ignore_ascii_case("repeat")
        {
            p.next();
            let mut a = Parser::new(p.function_args());
            // `Some(n)`, or `None` for auto-fill / auto-fit (with `fit`).
            let (count, fit) = match a.next()? {
                Token::Number { value, is_integer: true } if *value >= 1.0 => {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let n = *value as usize;
                    (Some(n), false)
                }
                Token::Ident(k) if k.eq_ignore_ascii_case("auto-fill") => (None, false),
                Token::Ident(k) if k.eq_ignore_ascii_case("auto-fit") => (None, true),
                _ => return None,
            };
            if !matches!(a.next(), Some(Token::Comma)) {
                return None;
            }
            let mut body = Vec::new();
            let mut body_names = vec![Vec::new()];
            track_run(&mut a, &mut body, &mut body_names, false, &mut None)?;
            if body.is_empty() || !a.is_exhausted() {
                return None;
            }
            match count {
                Some(n) => {
                    // Blink caps the grid at 1000 tracks.
                    for _ in 0..n.min(1000) {
                        names.last_mut()?.extend(body_names[0].iter().cloned());
                        tracks.extend(body.iter().cloned());
                        names.extend(body_names[1..].iter().cloned());
                    }
                }
                None => {
                    // One auto repetition per list, of fixed sizes
                    // (§7.2.3.2): a fixed min or a fixed max.
                    let fixed =
                        |t: &TrackSize<LengthPercentage>| matches!(t.min, Breadth::Length(_)) || matches!(t.max, Breadth::Length(_));
                    if auto.is_some() || !body.iter().all(fixed) {
                        return None;
                    }
                    *auto = Some(AutoRepeat { at: tracks.len(), fit, tracks: body, line_names: body_names });
                }
            }
            continue;
        }
        match track_size(p) {
            Some(t) => {
                tracks.push(t);
                names.push(Vec::new());
            }
            None => break,
        }
    }
    Some(())
}

/// Parses `none | <track-list> | <auto-track-list>`.
#[must_use]
pub fn parse_track_list(p: &mut Parser<'_>) -> Option<TrackList<LengthPercentage>> {
    if p.keyword("none") {
        return Some(TrackList::default());
    }
    let mut tracks = Vec::new();
    let mut names = vec![Vec::new()];
    let mut auto = None;
    track_run(p, &mut tracks, &mut names, true, &mut auto)?;
    if tracks.is_empty() && auto.is_none() {
        return None;
    }
    Some(TrackList { tracks, line_names: names, auto_repeat: auto })
}

/// Parses `<track-size>+` (`grid-auto-rows`/`columns`).
#[must_use]
pub fn parse_track_sizes(p: &mut Parser<'_>) -> Option<Vec<TrackSize<LengthPercentage>>> {
    let mut v = Vec::new();
    while let Some(t) = track_size(p) {
        v.push(t);
    }
    (!v.is_empty()).then_some(v)
}

/// Parses `grid-template-areas` strings (§7.3); `None` if a name does not
/// form a rectangle or rows differ in length.
#[must_use]
pub fn parse_areas(rows: &[String]) -> Option<GridAreas> {
    let mut grid: Vec<Vec<Option<String>>> = Vec::new();
    for row in rows {
        let mut cells = Vec::new();
        let mut chars = row.chars().peekable();
        while let Some(&c) = chars.peek() {
            if c.is_whitespace() {
                chars.next();
            } else if c == '.' {
                while chars.peek() == Some(&'.') {
                    chars.next();
                }
                cells.push(None);
            } else {
                let mut name = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || c == '.' {
                        break;
                    }
                    name.push(c);
                    chars.next();
                }
                cells.push(Some(name));
            }
        }
        grid.push(cells);
    }
    let columns = grid.first().map_or(0, Vec::len);
    if columns == 0 || grid.iter().any(|r| r.len() != columns) {
        return None;
    }
    let mut areas: Vec<(String, [i32; 4])> = Vec::new();
    for (r, row) in grid.iter().enumerate() {
        for (c, cell) in row.iter().enumerate() {
            let Some(name) = cell else { continue };
            #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
            let (r, c) = (r as i32 + 1, c as i32 + 1);
            match areas.iter_mut().find(|(n, _)| n == name) {
                Some((_, a)) => {
                    a[0] = a[0].min(r);
                    a[1] = a[1].max(r + 1);
                    a[2] = a[2].min(c);
                    a[3] = a[3].max(c + 1);
                }
                None => areas.push((name.clone(), [r, r + 1, c, c + 1])),
            }
        }
    }
    // Each area must be a filled rectangle.
    for (name, [r0, r1, c0, c1]) in &areas {
        for r in *r0..*r1 {
            for c in *c0..*c1 {
                #[allow(clippy::cast_sign_loss)]
                if grid[(r - 1) as usize][(c - 1) as usize].as_deref() != Some(name.as_str()) {
                    return None;
                }
            }
        }
    }
    Some(GridAreas { rows: grid.len(), columns, areas })
}

/// Parses a `<grid-line>` (§8.3).
#[must_use]
pub fn parse_grid_line(p: &mut Parser<'_>) -> Option<GridLine> {
    if p.keyword("auto") {
        return Some(GridLine::Auto);
    }
    let mut span = false;
    let mut n: Option<i32> = None;
    let mut name: Option<String> = None;
    loop {
        match p.peek() {
            Some(Token::Ident(k)) if k.eq_ignore_ascii_case("span") && !span => {
                p.next();
                span = true;
            }
            Some(Token::Number { value, is_integer: true }) if n.is_none() => {
                #[allow(clippy::cast_possible_truncation)]
                let v = *value as i32;
                p.next();
                n = Some(v);
            }
            Some(Token::Ident(k)) if name.is_none() && !matches!(k.to_ascii_lowercase().as_str(), "span" | "auto") => {
                name = Some(k.clone());
                p.next();
            }
            _ => break,
        }
    }
    match (span, n, name) {
        (true, Some(n), name) if n > 0 => Some(GridLine::Span(n.unsigned_abs(), name)),
        (true, None, Some(name)) => Some(GridLine::Span(1, Some(name))),
        (false, Some(n), name) if n != 0 => Some(GridLine::Line(n, name)),
        (false, None, Some(name)) => Some(GridLine::Ident(name)),
        _ => None,
    }
}

/// Parses `grid-auto-flow`.
#[must_use]
pub fn parse_auto_flow(p: &mut Parser<'_>) -> Option<AutoFlow> {
    let mut flow = AutoFlow::default();
    let (mut axis, mut dense) = (false, false);
    while let Some(k) = p.try_parse(|p| p.ident()) {
        match k.as_str() {
            "row" if !axis => axis = true,
            "column" if !axis => {
                axis = true;
                flow.column = true;
            }
            "dense" if !dense => {
                dense = true;
                flow.dense = true;
            }
            _ => return None,
        }
    }
    (axis || dense).then_some(flow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::tokenize;
    use crate::values::Length;

    fn list(s: &str) -> Option<TrackList<LengthPercentage>> {
        let t = tokenize(s);
        let mut p = Parser::new(&t);
        parse_track_list(&mut p).filter(|_| p.is_exhausted())
    }

    #[test]
    fn track_lists() {
        let l = list("minmax(84px,1fr) repeat(13,36px) [end] minmax(0,1fr)").unwrap();
        assert_eq!(l.tracks.len(), 15);
        assert_eq!(l.tracks[0].min, Breadth::Length(LengthPercentage::Length(Length::Px(84.0))));
        assert_eq!(l.tracks[0].max, Breadth::Fr(1.0));
        assert_eq!(l.line_names[14], vec!["end".to_owned()]);
        assert_eq!(l.line_names.len(), 16);
        let l = list("[a] 1fr [b c] auto").unwrap();
        assert_eq!(l.tracks[0].min, Breadth::Auto);
        assert_eq!(l.line_names, vec![vec!["a".to_owned()], vec!["b".to_owned(), "c".to_owned()], vec![]]);
        let l = list("100px repeat(auto-fill, minmax(50px, 1fr))").unwrap();
        assert_eq!(l.auto_repeat.as_ref().map(|r| (r.at, r.fit)), Some((1, false)));
        assert!(list("repeat(auto-fit, 1fr)").is_none(), "auto repetitions need a fixed size");
        assert!(list("minmax(1fr, 2fr)").is_none());
        assert!(list("none").unwrap().tracks.is_empty());
        assert_eq!(list("fit-content(40%)").unwrap().tracks[0].fit_content, Some(LengthPercentage::Percent(40.0)));
        assert_eq!(list("repeat(auto-fit, 100px)").unwrap().auto_repeat.map(|r| r.fit), Some(true));
    }

    #[test]
    fn areas_and_lines() {
        let a = parse_areas(&["head head".into(), "nav  main".into(), ". main".into()]).unwrap();
        assert_eq!(a.areas, vec![("head".into(), [1, 2, 1, 3]), ("nav".into(), [2, 3, 1, 2]), ("main".into(), [2, 4, 2, 3])]);
        assert!(parse_areas(&["a b a".into()]).is_none(), "not a rectangle");
        let line = |s: &str| parse_grid_line(&mut Parser::new(&tokenize(s)));
        assert_eq!(line("-2"), Some(GridLine::Line(-2, None)));
        assert_eq!(line("span 7"), Some(GridLine::Span(7, None)));
        assert_eq!(line("2 a"), Some(GridLine::Line(2, Some("a".into()))));
        assert_eq!(line("main"), Some(GridLine::Ident("main".into())));
        assert_eq!(line("0"), None);
        assert_eq!(parse_auto_flow(&mut Parser::new(&tokenize("dense column"))), Some(AutoFlow { column: true, dense: true }));
    }
}
