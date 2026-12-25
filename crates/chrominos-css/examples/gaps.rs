//! Which CSS that Chrome accepts this parser drops: reads lines of
//! `D<TAB>count<TAB>property: value` (a declaration Chrome kept) and
//! `S<TAB>count<TAB>selector` (a selector Chrome kept) on standard input,
//! and prints those that parse to nothing here, as
//! `D|S<TAB>count<TAB>text`. Fed by `scripts/css-gaps.py`.

use chrominos_css::{CssRule, Stylesheet, parse_declaration_list};
use std::io::BufRead;

fn main() {
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let mut parts = line.splitn(3, '\t');
        let (Some(kind), Some(count), Some(text)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let kept = match kind {
            "D" => !parse_declaration_list(text).is_empty(),
            "S" => Stylesheet::parse(&format!("{text}{{color:red}}")).rules.iter().any(|r| matches!(r, CssRule::Style(s) if !s.selectors.is_empty())),
            _ => true,
        };
        if !kept {
            println!("{kind}\t{count}\t{text}");
        }
    }
}
