//! Which of a document's `@font-face` faces scripts see as loaded (CSS
//! Font Loading 3 §2.1): a face loads when the page's text needs it, so
//! one that no text asks for stays "unloaded" though its file is
//! there, and one whose file fails is in "error", for faces of the page's
//! own sheets and of a sheet from another origin (laid out as claude.ai's
//! are). Answers recorded from Chrome on this page, with the CSSTest font `csstest-weights-400.ttf`
//! (SIL OFL) as every face's file.

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

const PAGE: &str = "<!doctype html><meta charset=utf-8><style>\
    @font-face { font-family: A; src: url(f.ttf) format('truetype'); }\
    @font-face { font-family: A; font-weight: 700; src: url(f.ttf?b) format('truetype'); }\
    @font-face { font-family: B; src: url(f.ttf?unused); }\
    @font-face { font-family: C; src: url(f.ttf?c); unicode-range: U+0400-04FF; }\
    @font-face { font-family: C; src: url(f.ttf?c2); unicode-range: U+0000-00FF; }\
    @font-face { font-family: D; src: url(missing.ttf); }\
    p { font-family: A, sans-serif } q { font-family: C } s { font-family: D } em { font-family: E }\
    </style><link rel=stylesheet href=http://localhost:PORT/fonts/e.css><p>Hello</p><q>Hi</q><s>x</s><em>e</em><b>s</b><script>\
    onload = () => setTimeout(() => { document.title = [...document.fonts].map(f => f.family + f.weight + ':' + f.status).join(' ') + ' | ' +\
      [document.fonts.check('16px A'), document.fonts.check('bold 16px A'), document.fonts.check('16px B'), document.fonts.check('16px C'),\
       document.fonts.check('16px C', '\\u0416'), document.fonts.check('16px D'), document.fonts.status, document.fonts.size].join(); }, 800);\
    </script>";

/// A stylesheet a script adds after load brings a face: the text in its
/// family is drawn with it once it arrives (Chrome loads the face when the
/// text needs it).
const LATE: &str = "<!doctype html><meta charset=utf-8><body><span id=w>Hello wide world</span> <span id=n>Hello wide world</span><script>\
    onload = () => setTimeout(() => {\
      const st = document.createElement('style');\
      st.textContent = '@font-face { font-family: Late; src: url(f.ttf?late) format(\"truetype\"); } #w { font-family: Late, monospace } #n { font-family: NoSuchFamily, monospace }';\
      document.head.append(st);\
      const start = Date.now();\
      const look = () => { const face = [...document.fonts].find((f) => f.family === 'Late');\
        const differ = document.getElementById('w').offsetWidth !== document.getElementById('n').offsetWidth;\
        if (face && face.status === 'loaded' && differ) document.title = 'loaded, drawn with it';\
        else if (Date.now() - start > 5000) document.title = 'timeout ' + (face && face.status) + ' ' + differ;\
        else setTimeout(look, 50); };\
      look();\
    }, 0);</script>";

fn serve(font: Vec<u8>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let font = std::sync::Arc::new(font);
    let page = std::sync::Arc::new(PAGE.replace("PORT", &port.to_string()));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let font = font.clone();
            let page = page.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                let mut request = String::new();
                let _ = reader.read_line(&mut request);
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).map_or(true, |n| n <= 2) {
                        break;
                    }
                }
                let mut out = &stream;
                let (status, kind, body): (&str, &str, &[u8]) = if request.contains(" /f.ttf") {
                    ("200 OK", "font/ttf", &font)
                } else if request.contains(" /fonts/e.css") {
                    ("200 OK", "text/css", b"@font-face { font-family: E; src: url(../f.ttf?e) format('woff2-variations'), url(../f.ttf?e2) format('truetype'); }\
@font-face{font-family:anthropic-sans;src:url(/f.ttf?s1);font-weight:300 800;font-style:normal;font-display:swap;font-feature-settings:\"dlig\" 0, \"pnum\" 1;unicode-range:U+0-3C8,U+3CA-DFFF,U+E140-10FFFF}\
@font-face{font-family:anthropic-sans;src:url(/f.ttf?s2)format(\"woff2\");font-weight:300 800;font-style:italic;font-display:swap}\
:root { --ui: anthropic-sans, system-ui } b { font-family: var(--ui); font-weight: 430 }")
                } else if request.contains(" /late") {
                    ("200 OK", "text/html; charset=utf-8", LATE.as_bytes())
                } else if request.contains(" /missing") {
                    ("404 Not Found", "text/plain", b"no")
                } else {
                    ("200 OK", "text/html; charset=utf-8", page.as_bytes())
                };
                let _ = write!(out, "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = out.write_all(body);
            });
        }
    });
    port
}

#[test]
fn faces_the_text_uses_are_loaded_and_the_rest_are_not() {
    // As in the window: scripts run on while fonts arrive.
    chrominos_engine::set_interactive_loads(true);
    let font = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/pages/assets/fonts/csstest-weights-400.ttf");
    let port = serve(std::fs::read(font).unwrap());
    let url = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    let mut page = Page::load(&url, Viewport::new(800, 600)).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while page.title().is_empty() && Instant::now() < end {
        page.poll_scripts();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        page.title(),
        "Anormal:loaded A700:unloaded Bnormal:unloaded Cnormal:unloaded Cnormal:loaded Dnormal:error Enormal:loaded anthropic-sans300 800:loaded anthropic-sans300 800:unloaded | true,false,false,true,false,false,loaded,9"
    );
}

#[test]
fn a_face_a_script_adds_is_loaded_and_drawn() {
    chrominos_engine::set_interactive_loads(true);
    let font = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/pages/assets/fonts/csstest-weights-400.ttf");
    let port = serve(std::fs::read(font).unwrap());
    let url = Url::parse(&format!("http://127.0.0.1:{port}/late")).unwrap();
    let mut page = Page::load(&url, Viewport::new(800, 600)).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while page.title().is_empty() && Instant::now() < end {
        page.poll_scripts();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(page.title(), "loaded, drawn with it");
}
