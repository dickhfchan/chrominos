//! Select options, tables, fieldsets, datalists and image maps
//! against Chrome (SRS FR-JS-27, ADR-0065): select.options and the select
//! and option members, tables' sections, rows and cells, fieldset.elements,
//! datalist.options and map.areas.
//!
//! Compares with `tests/formtables/expected.json`, recorded from Chrome
//! by `scripts/js-oracle.py formtables`.

mod common;

#[test]
fn form_and_table_collections_match_chrome() {
    common::check_async("formtables", include_str!("formtables/cases.js"), include_str!("formtables/expected.json"), "https://example.test/");
}
