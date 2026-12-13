//! `localStorage` kept between runs (FR-JS-24): in its own test binary,
//! because the store is process-wide once enabled.

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;

fn page(origin: &str, script: &str) -> Page {
    let html = format!("<!doctype html><body><script>{script}</script>");
    Page::from_html(&html, Some(Url::parse(origin).unwrap()), Viewport::new(200, 100))
}

#[test]
fn an_origins_local_storage_is_shared_and_written_to_the_profile() {
    let dir = std::env::temp_dir().join(format!("chrominos-ls-{}", std::process::id()));
    let file = dir.join("Local Storage.json");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(&file, r#"{"https://a.test":[["kept","from before"]]}"#).unwrap();
    chrominos_engine::enable_local_storage(&file);

    let first = page(
        "https://a.test/one",
        "localStorage.setItem('n', '1'); localStorage.x = 'y'; delete localStorage.x; document.title = localStorage.getItem('kept');",
    );
    assert_eq!(first.title(), "from before", "what the profile held");
    let second = page("https://a.test/two", "document.title = [localStorage.n, localStorage.x, localStorage.length].join(',');");
    assert_eq!(second.title(), "1,,2", "another page of the origin sees it");
    let other = page("https://b.test/", "document.title = String(localStorage.length);");
    assert_eq!(other.title(), "0", "another origin does not");
    let local = page("file:///tmp/x.html", "localStorage.setItem('f', '1'); document.title = 'ok';");
    assert_eq!(local.title(), "ok");

    chrominos_engine::save_local_storage();
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(written.contains(r#""https://a.test":[["kept","from before"],["n","1"]]"#), "{written}");
    assert!(!written.contains("file:"), "only network origins are kept: {written}");
    let _ = std::fs::remove_dir_all(&dir);
}
