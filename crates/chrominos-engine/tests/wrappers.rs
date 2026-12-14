//! Node wrappers live as long as script can reach their nodes, as in
//! Chrome: a detached node nobody holds is let go with what script stored
//! on it, while connected nodes, and detached subtrees whose root script
//! holds, keep theirs. Facebook's feed otherwise grew the heap past V8's
//! limit (every discarded node kept its React fibers). In its own binary:
//! V8's flags (`--expose-gc`) are process-wide.

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::time::{Duration, Instant};

#[test]
fn unreachable_detached_wrappers_are_collected_and_reachable_ones_kept() {
    chrominos_js::set_v8_flags("--expose-gc");
    let script = r#"
      const churn = (n) => { for (let i = 0; i < n; i++) document.createElement('span'); };
      // Thrown away: each with a payload we can watch.
      const watch = [];
      for (let i = 0; i < 3000; i++) { const d = document.createElement('div'); d.payload = { i }; if (i % 100 === 0) watch.push(new WeakRef(d.payload)); }
      // Held: a detached root whose children carry data.
      let held = document.createElement('section');
      for (let i = 0; i < 50; i++) { const c = document.createElement('p'); c.mark = 'kept' + i; held.appendChild(c); }
      // Connected: found again by id.
      const live = document.createElement('div'); live.id = 'live'; live.mark = 'connected'; document.body.appendChild(live);
      const steps = [];
      const step = (f) => new Promise((r) => setTimeout(() => { f(); r(); }, 0));
      (async () => {
        for (let round = 0; round < 3; round++) {
          await step(() => churn(20000)); // a sweep
          await step(() => gc());
        }
        const alive = watch.filter((w) => w.deref() !== undefined).length;
        const kids = [...held.children].filter((c, i) => c.mark === 'kept' + i).length;
        document.title = [alive, kids, document.getElementById('live').mark].join(',');
      })();
    "#;
    let html = format!("<!doctype html><body><script>{script}</script>");
    let mut p = Page::from_html(&html, Some(Url::parse("https://example.test/").unwrap()), Viewport::new(200, 100));
    let end = Instant::now() + Duration::from_secs(30);
    while p.title().is_empty() && Instant::now() < end {
        p.poll_scripts();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(p.title(), "0,50,connected", "unheld payloads gone, held subtree and connected node keep their data");
}

/// Observers hold what they observe weakly, and are held by it, as in
/// Chrome: nodes dropped while still observed (React unmounting a feed
/// item without `unobserve`) are collected with what they carry, while an
/// observer nobody holds keeps working as long as its connected node lives.
#[test]
fn observed_nodes_do_not_outlive_script_and_observers_live_through_them() {
    chrominos_js::set_v8_flags("--expose-gc");
    let script = r#"
      const churn = (n) => { for (let i = 0; i < n; i++) document.createElement('span'); };
      const io = new IntersectionObserver(() => {}), ro = new ResizeObserver(() => {}), mo = new MutationObserver(() => {});
      const watch = [];
      for (let i = 0; i < 300; i++) {
        const d = document.createElement('div'); d.payload = { i };
        document.body.appendChild(d);
        io.observe(d); ro.observe(d); mo.observe(d, { attributes: true });
        d.remove();
        if (i % 10 === 0) watch.push(new WeakRef(d.payload));
      }
      // Held only by the node it observes.
      let fired = 0;
      new MutationObserver(() => { fired++; }).observe(document.body, { childList: true });
      const step = (f) => new Promise((r) => setTimeout(() => { f(); r(); }, 0));
      (async () => {
        for (let round = 0; round < 3; round++) {
          await step(() => churn(20000));
          await step(() => gc());
        }
        document.body.appendChild(document.createElement('i'));
        await step(() => {});
        const alive = watch.filter((w) => w.deref() !== undefined).length;
        document.title = [alive, fired].join(',');
      })();
    "#;
    let html = format!("<!doctype html><body><script>{script}</script>");
    let mut p = Page::from_html(&html, Some(Url::parse("https://example.test/").unwrap()), Viewport::new(200, 100));
    let end = Instant::now() + Duration::from_secs(30);
    while p.title().is_empty() && Instant::now() < end {
        p.poll_scripts();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(p.title(), "0,1", "observed-then-dropped nodes collected; an unheld observer of body still fires");
}
