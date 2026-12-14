//! `IntersectionObserver`'s `rootMargin` (IntersectionObserver §2.2),
//! against Chrome: parsing and serialization, and the root rectangle it
//! grows or shrinks. Facebook's feed loads its next posts when a marker
//! comes within a margin of the viewport.
//!
//! The expected string is headless Chrome's (`--window-size=800,600`:
//! a 513 px tall viewport) for the same page.

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::time::{Duration, Instant};

const CHROME: &str = "10px 10px 10px 10px|1px 2px 1px 2px|1px 2px 3px 2px|5% 0px 5% 0px|SyntaxError|SyntaxError|SyntaxError|0px 0px 0px 0px|7px 8px 7px 8px || none=false:513 below1000=true:1513 pct=true:1539 neg=false:313";

#[test]
fn root_margins_parse_and_grow_the_root_as_in_chrome() {
    let html = r#"<!doctype html><title></title><body style="margin:0"><div style="height:1500px"></div><div id=t style="height:10px;background:red"></div><div style="height:3000px"></div><script>
const t = document.getElementById('t'), r = [];
const ser = (m) => { try { return new IntersectionObserver(() => {}, { rootMargin: m }).rootMargin; } catch (e) { return e.name; } };
r.push(ser('10px'), ser('1px 2px'), ser('1px 2px 3px'), ser('5% 0px'), ser('0'), ser('1em'), ser('1px 2px 3px 4px 5px'), ser(''), ser('  7px   8px '));
const seen = {};
const watch = (name, opts) => new Promise((res) => { const o = new IntersectionObserver((es) => { seen[name] = es[0].isIntersecting + ':' + Math.round(es[0].rootBounds.height); o.disconnect(); res(); }, opts); o.observe(t); });
Promise.all([watch('none', {}), watch('below1000', { rootMargin: '0px 0px 1000px 0px' }), watch('pct', { rootMargin: '0px 0px 200% 0px' }), watch('neg', { rootMargin: '-100px' })]).then(() => {
  document.title = r.join('|') + ' || ' + ['none', 'below1000', 'pct', 'neg'].map((k) => k + '=' + seen[k]).join(' ');
});
</script>"#;
    let mut p = Page::from_html(html, Some(Url::parse("https://example.test/").unwrap()), Viewport::new(800, 513));
    let end = Instant::now() + Duration::from_secs(10);
    while p.title().is_empty() && Instant::now() < end {
        p.poll_scripts();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(p.title(), CHROME);
}
