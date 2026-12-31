//! A form whose `target` names an `<iframe>` (HTML §4.10.21.3, SRS
//! FR-FRAME-1) loads its submission into that frame, POST body and all,
//! sent from the submitting page (its `Origin`, `Sec-Fetch-Site`), and
//! the page that submitted it stays. Google's account menu posts into
//! its `<iframe name>` (one without a `src`) that way; the whole tab went
//! to the menu's page, which showed blank; then the menu's page never
//! heard from Gmail, which had kept the blank frame's window, and Gmail
//! showed "Something went wrong".

use chrominos_engine::{Page, PageAction, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

const PARENT: &str = "<!doctype html><iframe name=menu></iframe>\
    <form id=f method=post action=/menu target=menu><input name=q value='a b'></form>\
    <script>addEventListener('message', (e) => { document.title = e.data; });\
    onload = () => setTimeout(() => document.getElementById('f').submit(), 0);</script>";

/// Google's account menu: an `<iframe name>` added by script with a
/// blank `src`, then a form built by script with hidden fields set by
/// `.value`, submitted into it and removed at once.
/// It keeps the frame's `contentWindow` from before the post: that window
/// is the source of the loaded page's messages and reaches it.
const BUILT: &str = "<!doctype html><script>let w, got;\
    addEventListener('message', (e) => {\
      if (String(e.data).startsWith('POST')) { got = e.data + ' ' + (e.source === w); w.postMessage('ping', '*'); }\
      else if (e.data === 'pong') document.title = got + ' ' + (e.source === w) + ' pong';\
    });\
    onload = () => setTimeout(() => {\
      const i = document.createElement('iframe'); i.name = 'account'; i.src = 'about:blank'; document.body.appendChild(i); w = i.contentWindow;\
      const f = document.createElement('form'); f.method = 'POST'; f.target = 'account'; f.action = '/menu?x=1';\
      for (const [k, v] of Object.entries({ q: 'a b', r: '1' })) { const g = document.createElement('input'); g.type = 'hidden'; g.name = k; g.value = v; f.appendChild(g); }\
      document.body.appendChild(f); f.submit(); document.body.removeChild(f);\
    }, 0);</script>";

fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                let mut request = String::new();
                let _ = reader.read_line(&mut request);
                let mut length = 0;
                let (mut origin, mut site) = (String::from("-"), String::from("-"));
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).map_or(true, |n| n <= 2) {
                        break;
                    }
                    let lower = h.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap_or(0);
                    } else if let Some(v) = lower.strip_prefix("origin:") {
                        origin = v.trim().to_owned();
                    } else if let Some(v) = lower.strip_prefix("sec-fetch-site:") {
                        site = v.trim().to_owned();
                    }
                }
                let mut body = vec![0; length];
                let _ = reader.read_exact(&mut body);
                let method = request.split(' ').next().unwrap_or("").to_owned();
                let page = if request.contains(" /menu") {
                    format!("<script>addEventListener('message', (e) => {{ if (e.data === 'ping') parent.postMessage('pong', '*'); }});\
                        parent.postMessage('{method} {origin} {site} ' + {:?}, '*');</script>", String::from_utf8_lossy(&body))
                } else if request.contains(" /built") {
                    BUILT.to_owned()
                } else {
                    PARENT.to_owned()
                };
                let mut out = &stream;
                let _ = write!(out, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
            });
        }
    });
    port
}

#[test]
fn a_form_targeting_a_frame_loads_there() {
    let port = serve();
    let url = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    let mut page = Page::load(&url, Viewport::new(800, 600)).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while page.title().is_empty() && Instant::now() < end {
        let action = page.poll_scripts();
        assert!(!matches!(action, PageAction::Navigate(_) | PageAction::Post { .. }), "the page itself navigated: {action:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
    // As Chrome sends it: from the submitting page's origin.
    assert_eq!(page.title(), format!("POST http://127.0.0.1:{port} same-origin q=a+b"), "the frame got the POST, from the page, with its body");
}

#[test]
fn a_form_built_submitted_and_removed_by_script_posts_its_fields() {
    let port = serve();
    let url = Url::parse(&format!("http://127.0.0.1:{port}/built")).unwrap();
    let mut page = Page::load(&url, Viewport::new(800, 600)).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while page.title().is_empty() && Instant::now() < end {
        let action = page.poll_scripts();
        assert!(!matches!(action, PageAction::Navigate(_) | PageAction::Post { .. }), "the page itself navigated: {action:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        page.title(),
        format!("POST http://127.0.0.1:{port} same-origin q=a+b&r=1 true true pong"),
        "the fields as they were at submit(), and the frame's window from before the post reaches its page"
    );
}
