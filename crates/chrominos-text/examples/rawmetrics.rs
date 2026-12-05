//! Dumps raw vertical metrics tables for a family:
//! `cargo run -p chrominos-text --example rawmetrics Courier`
fn main() {
    let fam = std::env::args().nth(1).unwrap_or_else(|| "Courier".into());
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    let q = fontdb::Query { families: &[fontdb::Family::Name(&fam)], ..Default::default() };
    let id = db.query(&q).expect("family not found");
    db.with_face_data(id, |data, index| {
        let f = ttf_parser::Face::parse(data, index).unwrap();
        let os2 = f.tables().os2;
        println!(
            "upem {} hhea asc {} desc {} gap {} | typo asc {:?} desc {:?} gap {:?} use_typo {:?} | win asc {:?} desc {:?}",
            f.units_per_em(),
            f.tables().hhea.ascender,
            f.tables().hhea.descender,
            f.tables().hhea.line_gap,
            os2.map(|o| o.typographic_ascender()),
            os2.map(|o| o.typographic_descender()),
            os2.map(|o| o.typographic_line_gap()),
            os2.map(|o| o.use_typographic_metrics()),
            os2.map(|o| o.windows_ascender()),
            os2.map(|o| o.windows_descender()),
        );
    });
}
