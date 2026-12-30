//! Editing in `contenteditable` (SRS FR-JS-28): keys pressed in editable
//! content change the DOM and fire `beforeinput`/`input` as in Chrome.
//!
//! `editing/cases.html` sets up each case (its markup, with `|` the caret
//! and `[` `]` a selection), records the events the editing host gets and
//! serialises its content with the selection after the last `keyup`, into
//! the title. `editing/expected.txt` is Chrome's answer, recorded by
//! pressing the same keys through DevTools' `Input.dispatchKeyEvent`.

use chrominos_engine::{EditKey, Page, Viewport};

const CASES: &str = include_str!("editing/cases.html");
const EXPECTED: &str = include_str!("editing/expected.txt");

fn press(page: &mut Page, key: &str) {
    let (shift, key) = key.strip_prefix("Shift+").map_or((false, key), |k| (true, k));
    page.set_key_modifiers(shift, false, false, false);
    let edit = match key {
        "Enter" => EditKey::Enter,
        "Backspace" => EditKey::Backspace,
        "Delete" => EditKey::Delete,
        "ArrowLeft" => EditKey::Left,
        "ArrowRight" => EditKey::Right,
        "ArrowUp" | "ArrowDown" => EditKey::Key(key.to_owned()),
        "Space" => EditKey::Text(" ".to_owned()),
        k => EditKey::Text(k.to_owned()),
    };
    page.edit(edit);
    page.set_key_modifiers(false, false, false, false);
}

#[test]
fn keys_in_editable_content_edit_as_in_chrome() {
    let mut failures = Vec::new();
    for line in EXPECTED.lines() {
        let (i, want) = line.split_once(' ').expect("index and title");
        let html = CASES.replace("Number(location.search.slice(1)) || 0", i);
        let mut page = Page::from_html(&html, Some(chrominos_net::Url::parse("https://example.test/").unwrap()), Viewport::new(800, 600));
        assert_eq!(page.title(), "ready", "case {i} set up");
        let keys = html.split("const CASES = [").nth(1).and_then(|c| c.lines().nth(i.parse::<usize>().unwrap() + 1)).expect("the case's line").to_owned();
        let keys = keys.rsplit_once("', '").map(|(_, k)| k.trim_end_matches("'],").to_owned()).expect("the case's keys");
        for k in keys.split(' ') {
            press(&mut page, k);
        }
        let got = page.title();
        if got != want {
            failures.push(format!("case {i} ({keys}):\n  chrome:    {want}\n  chrominos: {got}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
