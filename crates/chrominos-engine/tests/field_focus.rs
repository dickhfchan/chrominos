//! A text field takes the keyboard when it is pressed (FR-FORM-4): the
//! focus is `mousedown`'s default action (UI Events §3.5), so a page that
//! cancels the `click`, or a press that ends off the field, still types
//! into it, as in Chrome.

use chrominos_engine::{EditKey, Page, Viewport};

fn page(handlers: &str) -> Page {
    let html = format!(
        "<!DOCTYPE html><body style='margin:0'><textarea id=t style='position:absolute;left:10px;top:10px;width:300px;height:40px'></textarea>\
         <div id=d style='position:absolute;left:10px;top:100px;width:300px;height:40px'></div>\
         <script>t.addEventListener('input', () => document.title = 'value ' + t.value); {handlers}</script>"
    );
    Page::from_html(&html, Some(chrominos_net::Url::parse("https://focus.test/").unwrap()), Viewport::new(800, 600))
}

fn typed(p: &mut Page) -> String {
    for c in ["a", "b"] {
        p.edit(EditKey::Text(c.to_owned()));
    }
    p.title()
}

#[test]
fn a_pressed_field_types_when_its_click_is_cancelled() {
    let mut p = page("t.addEventListener('click', (e) => e.preventDefault());");
    p.pointer_down(50.0, 30.0);
    p.pointer_up(50.0, 30.0);
    assert!(p.focused_control().is_some(), "the field has the keyboard");
    assert_eq!(typed(&mut p), "value ab");
}

#[test]
fn a_pressed_field_types_when_the_press_ends_elsewhere() {
    let mut p = page("");
    p.pointer_down(50.0, 30.0);
    p.pointer_move(50.0, 120.0, 1);
    p.pointer_up(50.0, 120.0);
    assert_eq!(typed(&mut p), "value ab");
}

#[test]
fn a_cancelled_press_does_not_focus() {
    let mut p = page("t.addEventListener('mousedown', (e) => e.preventDefault());");
    p.pointer_down(50.0, 30.0);
    p.pointer_up(50.0, 30.0);
    assert_eq!(typed(&mut p), "", "mousedown's default action, the focus, was cancelled");
}
