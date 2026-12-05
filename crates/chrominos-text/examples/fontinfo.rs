//! Prints how generic families resolve and their Blink-rounded metrics.
//! `cargo run -p chrominos-text --example fontinfo [family...]`
use chrominos_text::{FamilyName, Font, FontContext};

fn main() {
    let ctx = FontContext::global();
    let mut fams: Vec<FamilyName> = vec![FamilyName::Serif, FamilyName::SansSerif, FamilyName::Monospace, FamilyName::SystemUi];
    fams.extend(std::env::args().skip(1).map(FamilyName::Named));
    for f in fams {
        let face = ctx.select(std::slice::from_ref(&f), 400, false);
        for size in [13.0, 16.0] {
            let m = ctx.metrics(Font { face, size });
            println!(
                "{f:?} @{size}px -> {:?}: ascent {} descent {} gap {} line {}",
                ctx.family_name(face),
                m.ascent,
                m.descent,
                m.line_gap,
                m.line_spacing
            );
        }
    }
}
