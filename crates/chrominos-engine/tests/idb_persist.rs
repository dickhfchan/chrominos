//! IndexedDB kept in the profile (ADR-0071): with the store on, a page's
//! databases are shared with the origin's other pages in the process and
//! written to the origin's file.
//! In its own binary: the store's directory is process-wide.

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::time::{Duration, Instant};

fn run(script: &str) -> String {
    let html = format!("<!doctype html><title></title><script>{script}</script>");
    let mut p = Page::from_html(&html, Some(Url::parse("https://persist.test/a").unwrap()), Viewport::new(200, 100));
    let end = Instant::now() + Duration::from_secs(20);
    while p.title().is_empty() && Instant::now() < end {
        p.poll_scripts();
        std::thread::sleep(Duration::from_millis(5));
    }
    p.title()
}

#[test]
fn databases_are_shared_by_an_origin_and_written_to_its_file() {
    let dir = std::env::temp_dir().join(format!("chrominos-idb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    chrominos_engine::enable_indexed_db(&dir);
    let wrote = run(r"
      const r = indexedDB.open('kept', 3);
      r.onupgradeneeded = () => r.result.createObjectStore('s', { keyPath: 'id' }).createIndex('n', 'n');
      r.onsuccess = () => {
        const t = r.result.transaction('s', 'readwrite');
        t.objectStore('s').put({ id: 1, n: 'one', d: new Date(3) });
        t.oncomplete = () => { r.result.close(); document.title = 'wrote'; };
      };");
    assert_eq!(wrote, "wrote");
    let read = run(r"
      indexedDB.databases().then((l) => {
        const r = indexedDB.open('kept');
        r.onsuccess = () => {
          const q = r.result.transaction('s').objectStore('s').index('n').get('one');
          q.onsuccess = () => { document.title = [l.map((d) => d.name + '@' + d.version).join(), r.result.version, q.result.d.getTime()].join(' '); };
        };
      });");
    assert_eq!(read, "kept@3 3 3");
    chrominos_engine::save_indexed_db();
    let file = dir.join("https___persist.test.json");
    let text = std::fs::read_to_string(&file).expect("the origin's file");
    assert!(text.contains("\"origin\":\"https://persist.test\"") && text.contains("kept"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}
