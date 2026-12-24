//! A page in the window is in use while the rest of it loads
//! (NFR-PERF-27): its scripts run and take clicks with a picture, a font,
//! an `async` script and a stylesheet still on their way, and `load`
//! waits for what delays it. In a test binary of its own: the window's
//! way of loading is set for the whole process.

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

const PAGE: &str = "<!doctype html><style>img{display:block}button{display:block;width:200px;height:40px}body{margin:0}</style>\
<script>const L=[];const say=m=>{L.push(m);document.title=L.join(' ')};\
for(const t of ['DOMContentLoaded','load'])addEventListener(t,()=>say(t+':'+document.readyState));</script>\
<script async src=/1200/async.js></script><script defer src=/300/defer1.js></script><script defer src=/0/defer2.js></script>\
<form action=/landed method=post><button id=b>Log in</button></form><img id=i src=/2000/a.svg>\
<img id=bad src=/100/missing.svg alt=x><img id=slow src=/1500/a.svg alt='Alternative text'>\
<script>document.forms[0].onsubmit=e=>{e.preventDefault();say('submit:'+document.readyState)};\
for(const [n,ms] of [['ord1',700],['ord2',0]]){const s=document.createElement('script');s.async=false;s.src='/'+ms+'/'+n+'.js';document.head.append(s)}\
const s=document.createElement('script');s.src='/100/free.js';document.head.append(s)</script>";

/// `/<ms>/<name>` is answered after that many milliseconds; a script says
/// its name.
fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                let mut header = String::new();
                while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
                    header.clear();
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let mut parts = path.trim_start_matches('/').split('/');
                let ms = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
                let name = parts.next().unwrap_or("").to_owned();
                std::thread::sleep(Duration::from_millis(ms));
                let (status, mime, body) = match name.rsplit_once('.') {
                    _ if path == "/" => ("200 OK", "text/html", PAGE.to_owned()),
                    Some((n, "js")) => ("200 OK", "text/javascript", format!("say('{n}')")),
                    Some(("a", _)) => ("200 OK", "image/svg+xml", "<svg xmlns='http://www.w3.org/2000/svg' width='70' height='30'/>".into()),
                    _ => ("404 Not Found", "text/plain", String::new()),
                };
                let mut out = &stream;
                let _ = write!(
                    out,
                    "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    port
}

#[test]
fn a_page_is_used_while_its_pictures_and_async_scripts_load() {
    chrominos_engine::set_interactive_loads(true);
    let url = Url::parse(&format!("http://127.0.0.1:{}/", serve())).unwrap();
    let mut page = Page::load(&url, Viewport::new(400, 300)).unwrap();
    let title = page.title();
    assert!(title.contains("defer1 defer2 DOMContentLoaded:interactive"), "in order: {title}");
    assert!(!title.contains(" load") && !title.contains("async"), "handed over before both: {title}");
    // A picture on its way takes no room and shows nothing, as in Chrome:
    // its alternative text is for one that failed (FR-LAYOUT-23).
    let root = page.layout().root.clone().unwrap();
    assert_eq!(image_width(&page, &root), Some(0.0), "no room yet");
    assert!(!root.text_content().contains("Alternative text"), "no alternative text while it loads");

    // The click is the script's, not a form post.
    let action = page.click(20.0, 20.0);
    assert!(!matches!(action, chrominos_engine::PageAction::Post { .. } | chrominos_engine::PageAction::Navigate(_)), "{action:?}");

    let end = Instant::now() + Duration::from_secs(20);
    while !page.title().contains("load:complete") && Instant::now() < end {
        let _ = page.poll_scripts();
        std::thread::sleep(Duration::from_millis(5));
    }
    let title = page.title();
    let log: Vec<&str> = title.split(' ').collect();
    let at = |what: &str| log.iter().position(|l| *l == what).unwrap_or_else(|| panic!("no {what}: {title}"));
    assert!(at("submit:interactive") < at("load:complete"), "{title}");
    assert!(at("ord1") < at("ord2"), "async = false keeps the order: {title}");
    assert!(at("free") < at("ord1"), "others run as they come: {title}");
    assert_eq!(at("load:complete"), log.len() - 1, "load waited for every script: {title}");
    let root = page.layout().root.clone().unwrap();
    assert_eq!(image_width(&page, &root), Some(70.0), "the picture was put in");
    let text = root.text_content();
    assert!(!text.contains("Alternative text") && text.contains('x'), "alternative text for the broken one only: {text:?}");
}

/// The width the picture `#i` has in the page's layout.
fn image_width(page: &Page, f: &chrominos_layout::BoxFragment) -> Option<f32> {
    let is_it = |n| page.document().node(n).as_element().is_some_and(|e| e.attr("id") == Some("i"));
    if f.node.is_some_and(is_it) {
        return f.replaced_content.map(|r| r.width);
    }
    f.children.iter().find_map(|c| match c {
        chrominos_layout::Fragment::Box(b) => image_width(page, b),
        _ => None,
    })
}
