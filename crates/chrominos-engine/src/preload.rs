//! The preload scanner (SRS NFR-PERF-3): as soon as the HTML is parsed,
//! start fetching the subresources the document names (stylesheets with
//! their `@import`s and web fonts, images, scripts) so they download while
//! scripts run, instead of after them. Blink's `HTMLPreloadScanner` does
//! the same from the token stream.
//!
//! Requests go through [`chrominos_net::preload`]: the loaders that run
//! later (`collect_stylesheets`, `load_images`, the script runner, the font
//! loader) find each response ready, or join the download in flight.

use crate::fonts;
use chrominos_css::{CssRule, Stylesheet, media::{MediaEnvironment, MediaQueryList}};
use chrominos_dom::Document;
use chrominos_net::Priority;
use chrominos_net::observe::{Kind, with_kind, with_urgency};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use url::Url;

/// How urgent Blink finds a resource, as far as [`Head`] cares: `High` and
/// above never wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    High,
    Medium,
    Low,
}

/// One load the document names.
#[derive(Debug)]
struct Load {
    url: Url,
    /// Its rank in the connection limiter.
    priority: Priority,
    kind: Option<Kind>,
    /// Its `priority` request header (empty: none).
    urgency: &'static str,
    level: Level,
    /// A script in the head waits for it, and the body for that script.
    blocks_head: bool,
}

/// Blink's `ResourceLoadScheduler` while the body is not there yet: as long
/// as scripts hold up the head, at most two `Medium` loads run at once, and
/// a `Low` one starts only while fewer than two loads of any kind run.
/// Measured on Chrome: the pictures of a page whose head script takes 1.5 s
/// are asked for after it, and all at once.
#[derive(Default)]
struct Head {
    state: Mutex<HeadState>,
    changed: Condvar,
}

#[derive(Default)]
struct HeadState {
    /// Loads the head still waits for.
    blocking: usize,
    running: usize,
    medium: usize,
    /// Waiting loads, the next to start first.
    queue: BTreeSet<(Level, usize)>,
}

/// A load under way; over when dropped.
struct Turn {
    head: Arc<Head>,
    level: Level,
    blocks_head: bool,
}

impl Head {
    fn state(&self) -> MutexGuard<'_, HeadState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until the `order`th load, which is queued, may start.
    fn turn(self: Arc<Self>, level: Level, order: usize, blocks_head: bool) -> Turn {
        let mut st = self.state();
        loop {
            let room = st.blocking == 0
                || match level {
                    Level::High => true,
                    Level::Medium => st.medium < 2,
                    Level::Low => st.running < 2,
                };
            if level == Level::High || (room && st.queue.first() == Some(&(level, order))) {
                break;
            }
            st = self.changed.wait(st).unwrap_or_else(PoisonError::into_inner);
        }
        st.queue.remove(&(level, order));
        st.running += 1;
        st.medium += usize::from(level == Level::Medium);
        drop(st);
        self.changed.notify_all();
        Turn { head: self, level, blocks_head }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut st = self.head.state();
        st.running -= 1;
        st.medium -= usize::from(self.level == Level::Medium);
        st.blocking -= usize::from(self.blocks_head);
        drop(st);
        self.head.changed.notify_all();
    }
}

/// Starts background fetches for `doc`'s subresources.
pub(crate) fn scan(doc: &Document, base: Option<&Url>, env: MediaEnvironment) {
    let base = crate::doc_base(doc, base);
    let loads = loads(doc, base.as_ref(), env);
    let head = Arc::new(Head::default());
    {
        let mut st = head.state();
        st.blocking = loads.iter().filter(|l| l.blocks_head).count();
        st.queue = loads.iter().enumerate().map(|(i, l)| (l.level, i)).collect();
    }
    for (order, load) in loads.into_iter().enumerate() {
        let Load { url, priority, kind, urgency, level, blocks_head } = load;
        let sheet = kind == Some(Kind::Stylesheet);
        let head = Arc::clone(&head);
        let start = || {
            with_urgency(urgency, || {
                chrominos_net::preload_after(
                    &url,
                    priority,
                    move || head.turn(level, order, blocks_head),
                    move |res| {
                        if sheet {
                            preload_sheet_contents(res, env, 0);
                        }
                    },
                );
            });
        };
        match kind {
            Some(kind) => with_kind(kind, start),
            None => start(),
        }
    }
    for n in doc.descendants(doc.root()) {
        if doc.node(n).as_element().is_some_and(|el| el.local_name.as_str() == "style") {
            // Inline sheets name imports and fonts too.
            let mut sheet = Stylesheet::parse(&doc.text_content(n));
            fonts::absolutize_font_urls(&mut sheet, base.as_ref());
            preload_sheet_dependencies(&sheet, base.as_ref(), env, 0);
        }
    }
}

/// The loads `doc`'s elements name, in order, with the urgency Chrome gives
/// each (measured on Chrome, see the tests below).
fn loads(doc: &Document, base: Option<&Url>, env: MediaEnvironment) -> Vec<Load> {
    let resolve = |href: &str| match base {
        Some(b) => b.join(href.trim()).ok(),
        None => Url::parse(href.trim()).ok(),
    }
    // Nothing else is preloaded, so nothing may wait for it.
    .filter(|u| matches!(u.scheme(), "http" | "https"));
    let mut out: Vec<Load> = Vec::new();
    // Pictures seen, and how many of them were raised: Chrome raises the
    // first five that are not known to be small.
    let (mut image_seen, mut raised) = (false, 0);
    // The head's stylesheets so far, which a script after them waits for.
    let mut sheets: Vec<usize> = Vec::new();
    let mut in_head = true;
    for n in doc.descendants(doc.root()) {
        let Some(el) = doc.node(n).as_element() else { continue };
        let rel_has = |token: &str| el.attr("rel").is_some_and(|r| r.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case(token)));
        let wants = |p: &str| el.attr("fetchpriority").is_some_and(|v| v.trim().eq_ignore_ascii_case(p));
        let (low, high) = (wants("low"), wants("high"));
        let url = |name: &str| el.attr(name).filter(|s| !s.trim().is_empty()).and_then(resolve);
        let mut add = |url: Url, priority, kind, urgency, level| {
            out.push(Load { url, priority, kind, urgency, level, blocks_head: false });
            out.len() - 1
        };
        match el.local_name.as_str() {
            "body" => in_head = false,
            "link" if rel_has("stylesheet") => {
                let Some(url) = url("href") else { continue };
                let applies = el.attr("media").is_none_or(|m| MediaQueryList::parse(&chrominos_css::tokenizer::tokenize(m)).matches(&env));
                if !applies {
                    add(url, Priority::Low, Some(Kind::Stylesheet), "u=4", Level::Low);
                    continue;
                }
                let i = add(url, Priority::Highest, Some(Kind::Stylesheet), if low { "u=1" } else { "u=0" }, Level::High);
                if in_head {
                    sheets.push(i);
                }
            }
            "link" if rel_has("preload") => {
                let Some(url) = url("href") else { continue };
                let (priority, kind, urgency, level) = match el.attr("as") {
                    Some("style") => (Priority::Highest, Some(Kind::Stylesheet), if low { "u=1" } else { "u=0" }, Level::High),
                    Some("image") if high => (Priority::High, Some(Kind::Image), "u=1, i", Level::High),
                    Some("image") => (Priority::Low, Some(Kind::Image), "i", Level::Low),
                    Some("script") if low => (Priority::Low, Some(Kind::Script), "", Level::Low),
                    Some("script") => (Priority::Medium, Some(Kind::Script), "u=1", Level::High),
                    Some("font") if low => (Priority::Medium, Some(Kind::Font), "", Level::Low),
                    Some("font") => (Priority::Medium, Some(Kind::Font), "u=1", Level::High),
                    Some("fetch") => (Priority::Medium, Some(Kind::Fetch), "u=1, i", Level::High),
                    _ => (Priority::Medium, None, "", Level::Low),
                };
                add(url, priority, kind, urgency, level);
            }
            "img" => {
                let Some(url) = url("src") else { continue };
                let size = |name: &str| el.attr(name).and_then(|v| v.trim().parse::<u32>().ok());
                let small = match (size("width"), size("height")) {
                    (Some(0), _) | (_, Some(0)) => true,
                    (Some(w), Some(h)) => w.saturating_mul(h) <= SMALL_IMAGE,
                    _ => false,
                };
                let lazy = el.attr("loading").is_some_and(|l| l.trim().eq_ignore_ascii_case("lazy"));
                image_seen = true;
                if high {
                    add(url, Priority::High, Some(Kind::Image), "u=1, i", Level::High);
                } else if raised < 5 && !small && !lazy && !low {
                    raised += 1;
                    add(url, Priority::Low, Some(Kind::Image), "u=2, i", Level::Medium);
                } else {
                    add(url, Priority::Low, Some(Kind::Image), "i", Level::Low);
                }
            }
            "script" => {
                let module = el.attr("type").is_some_and(|t| t.trim().eq_ignore_ascii_case("module"));
                let classic = el.attr("type").is_none_or(|t| t.trim().is_empty() || t.to_ascii_lowercase().contains("javascript"));
                let external = url("src");
                let waits = !module && external.is_some() && (el.attr("async").is_some() || el.attr("defer").is_some());
                let i = external.map(|url| {
                    let (urgency, level) = match () {
                        () if module || high => ("u=1", Level::High),
                        () if waits || (low && image_seen) => ("", Level::Low),
                        () if image_seen => ("u=2", Level::Medium),
                        () => ("u=1", Level::High),
                    };
                    // What the parser does not stop for is as delayable as
                    // a picture, and holds none up.
                    let priority = if waits && level == Level::Low { Priority::Low } else { Priority::Medium };
                    add(url, priority, Some(Kind::Script), urgency, level)
                });
                // A script the parser stops for, and the stylesheets before
                // it, hold up the body.
                if in_head && classic && !waits {
                    for i in sheets.drain(..).chain(i) {
                        out[i].blocks_head = true;
                    }
                }
            }
            _ => {}
        }
    }
    merge_repeated(out)
}

/// One load per URL, as urgent as its most urgent mention: the others
/// would hold a place each while waiting for the first, which may itself
/// be waiting for a place.
fn merge_repeated(loads: Vec<Load>) -> Vec<Load> {
    let mut out: Vec<Load> = Vec::with_capacity(loads.len());
    let mut seen: HashMap<Url, usize> = HashMap::new();
    for load in loads {
        let Some(&i) = seen.get(&load.url) else {
            seen.insert(load.url.clone(), out.len());
            out.push(load);
            continue;
        };
        let first = &mut out[i];
        first.blocks_head |= load.blocks_head;
        first.priority = first.priority.min(load.priority);
        if load.level < first.level {
            (first.level, first.urgency) = (load.level, load.urgency);
        }
        // What a stylesheet names is preloaded too.
        if first.kind.is_none() || load.kind == Some(Kind::Stylesheet) {
            first.kind = load.kind;
        }
    }
    out
}

/// The area in CSS pixels up to which Chrome takes an image for small.
const SMALL_IMAGE: u32 = 10_000;

/// Fetches a stylesheet in the background, then preloads what it names.
fn preload_stylesheet(url: &Url, env: MediaEnvironment, depth: u8) {
    chrominos_net::preload_then(url, Priority::Highest, move |res| preload_sheet_contents(res, env, depth));
}

/// Preloads what the stylesheet in `res` names.
fn preload_sheet_contents(res: &chrominos_net::Resource, env: MediaEnvironment, depth: u8) {
    let mut sheet = Stylesheet::parse(&res.text());
    fonts::absolutize_font_urls(&mut sheet, Some(&res.url));
    preload_sheet_dependencies(&sheet, Some(&res.url), env, depth);
}

fn preload_sheet_dependencies(sheet: &Stylesheet, base: Option<&Url>, env: MediaEnvironment, depth: u8) {
    for font in fonts::font_urls(sheet, &env) {
        if let Ok(url) = Url::parse(&font) {
            with_urgency("u=0", || with_kind(Kind::Font, || chrominos_net::preload(&url, Priority::Medium)));
        }
    }
    // The same import depth limit as the real loader (`push_with_imports`).
    if depth < 4 {
        for rule in &sheet.rules {
            if let CssRule::Import { url, .. } = rule
                && let Some(u) = base.map_or_else(|| Url::parse(url).ok(), |b| b.join(url).ok())
            {
                with_urgency("u=0", || with_kind(Kind::Stylesheet, || preload_stylesheet(&u, env, depth + 1)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const ENV: MediaEnvironment = MediaEnvironment { width: 1200.0, height: 900.0, print: false };

    /// Each load's file name with its `priority` header, and `!` where the
    /// head waits for it.
    fn urgencies(html: &str) -> String {
        let doc = chrominos_html::parse_with_scripting(html, true);
        let base = Url::parse("https://priority.test/").unwrap();
        let of = |l: &Load| format!("{}{}[{}]", l.url.path().trim_start_matches('/'), if l.blocks_head { "!" } else { "" }, l.urgency);
        loads(&doc, Some(&base), ENV).iter().map(of).collect::<Vec<_>>().join(" ")
    }

    /// The header values headless Chrome sent for the same elements over
    /// HTTP/2 (a local server, 2026-12).
    #[test]
    fn loads_have_the_urgency_chrome_gives_them() {
        assert_eq!(
            urgencies(
                "<head><link rel=stylesheet href=a.css><link rel=stylesheet media=print href=print.css>\
                 <link rel=preload as=script href=pre.js><link rel=preload as=image href=pre.png><link rel=preload as=font href=pre.woff2>\
                 <link rel=preload as=fetch href=pre.txt><link rel=preload as=image fetchpriority=high href=pih.png>\
                 <link rel=preload as=script fetchpriority=low href=psl.js><link rel=stylesheet fetchpriority=low href=cl.css>\
                 <script src=head.js></script><script defer src=defer.js></script><script async src=async.js></script>\
                 <script type=module src=mod.js></script><script defer fetchpriority=high src=dh.js></script><link rel=stylesheet href=after.css></head>"
            ),
            "a.css![u=0] print.css[u=4] pre.js[u=1] pre.png[i] pre.woff2[u=1] pre.txt[u=1, i] pih.png[u=1, i] psl.js[] cl.css![u=1] \
             head.js![u=1] defer.js[] async.js[] mod.js[u=1] dh.js[u=1] after.css[u=0]"
        );
        // The first five pictures not known to be small are raised, and a
        // script after a picture is less urgent than one before.
        assert_eq!(
            urgencies(
                "<body><script src=s0.js></script><img src=a.png width=100 height=100><script src=s1.js></script>\
                 <img src=b.png width=101 height=100><img src=c.png width=0><img src=d.png width=50><img src=e.png style='width:50px;height:50px'>\
                 <img src=lazy.png loading=lazy><img src=g.png><img src=h.png><img src=i.png><img src=high.png fetchpriority=high>\
                 <img src=low.png fetchpriority=low><script fetchpriority=low src=slow.js></script><script type=module src=mb.js></script>"
            ),
            "s0.js[u=1] a.png[i] s1.js[u=2] b.png[u=2, i] c.png[i] d.png[u=2, i] e.png[u=2, i] lazy.png[i] g.png[u=2, i] h.png[u=2, i] \
             i.png[i] high.png[u=1, i] low.png[i] slow.js[] mb.js[u=1]"
        );
        // An inline script waits for the stylesheets before it; what is not
        // fetched over HTTP holds nothing up.
        assert_eq!(urgencies("<link rel=stylesheet href=a.css><script>1</script><script src='data:,1'></script>"), "a.css![u=0]");
    }

    /// A script named as a less urgent preload and again as a script the
    /// head waits for is one load, as urgent as the script: two such
    /// waited for each other for good once the stylesheets were there.
    #[test]
    fn a_load_named_twice_is_as_urgent_as_its_most_urgent_use() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let base = Url::parse(&format!("http://{}/", server.local_addr().unwrap())).unwrap();
        std::thread::spawn(move || {
            for mut s in server.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut buf = [0; 4096];
                    let n = s.read(&mut buf).unwrap_or(0);
                    if buf[..n].windows(4).any(|w| w == b".css") {
                        std::thread::sleep(Duration::from_millis(300));
                    }
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n//");
                });
            }
        });
        let html = "<head><link rel=stylesheet href=1.css><link rel=stylesheet href=2.css>\
             <link rel=preload as=script fetchpriority=low href=a.js><link rel=preload as=script fetchpriority=low href=b.js>\
             <script src=a.js></script><script src=b.js></script></head>";
        let doc = chrominos_html::parse_with_scripting(html, true);
        scan(&doc, Some(&base), ENV);
        let (tx, rx) = std::sync::mpsc::channel();
        for name in ["a.js", "b.js"] {
            let (url, tx) = (base.join(name).unwrap(), tx.clone());
            std::thread::spawn(move || tx.send(chrominos_net::fetch(&url).is_ok()));
        }
        for _ in 0..2 {
            assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(true), "both scripts arrive");
        }
    }

    #[test]
    fn a_blocked_head_holds_back_what_is_less_urgent() {
        use Level::{High, Low, Medium};
        let levels = [High, Medium, Medium, Medium, Low, Low];
        let head = Arc::new(Head::default());
        head.state().blocking = 1;
        head.state().queue = levels.iter().enumerate().map(|(i, &l)| (l, i)).collect();
        let script = Arc::clone(&head).turn(High, 0, true);
        let (tx, rx) = std::sync::mpsc::channel();
        for (i, &level) in levels.iter().enumerate().skip(1) {
            let (head, tx) = (Arc::clone(&head), tx.clone());
            std::thread::spawn(move || tx.send((i, head.turn(level, i, false))));
        }
        let next = || rx.recv_timeout(Duration::from_secs(5)).expect("a load starts");
        let mut first = [next(), next()];
        first.sort_by_key(|f| f.0);
        assert_eq!([first[0].0, first[1].0], [1, 2]);
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err(), "a third picture waits");
        drop(first);
        let third = rx.recv_timeout(Duration::from_secs(5)).expect("a place came free");
        assert_eq!(third.0, 3);
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err(), "the least urgent wait for both");
        drop(script);
        let rest = [rx.recv_timeout(Duration::from_secs(5)).unwrap(), rx.recv_timeout(Duration::from_secs(5)).unwrap()];
        assert_eq!(rest[0].0 + rest[1].0, 9, "all start once the head is through");
    }
}
