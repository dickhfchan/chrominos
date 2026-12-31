//! Mask images are fetched with a CORS check (CSS Masking 1 §7.1, as
//! Chrome does): an image from another origin masks only when its
//! response allows the page's origin, and one that does not is not drawn,
//! so the box shows nothing. The same image as a background needs no
//! permission.

use chrominos_engine::{Page, Viewport};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

/// A 10×10 SVG filled black: as a mask it shows the whole box.
const SVG: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><rect width='10' height='10'/></svg>";

/// Serves `page` at `/` and [`SVG`] at `/m.svg`, which allows any origin
/// only when asked for as `/m.svg?acao`. Returns the port.
fn serve(page: impl Fn(u16) -> String + Send + 'static) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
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
            let (kind, body, acao) = if request.contains(" /m.svg") {
                ("image/svg+xml", SVG.to_owned(), request.contains("?acao"))
            } else {
                ("text/html; charset=utf-8", page(port), false)
            };
            let allow = if acao { "Access-Control-Allow-Origin: *\r\n" } else { "" };
            let _ = write!(out, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\n{allow}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = out.write_all(body.as_bytes());
        }
    });
    port
}

#[test]
fn cross_origin_mask_images_need_permission() {
    let other = serve(|_| String::new());
    let port = serve(move |_| {
        format!(
            "<!doctype html><style>body {{ margin: 0 }} div {{ width: 40px; height: 40px; margin-bottom: 10px; background-color: rgb(255, 0, 0) }}</style>\
             <div style='mask: url(/m.svg) 0 0 / 100% 100%'></div>\
             <div style='mask: url(http://127.0.0.1:{other}/m.svg) 0 0 / 100% 100%'></div>\
             <div style='mask: url(http://127.0.0.1:{other}/m.svg?acao) 0 0 / 100% 100%'></div>\
             <div style='background: url(http://127.0.0.1:{other}/m.svg) 0 0 / 100% 100%'></div>"
        )
    });
    let url = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    let page = Page::load(&url, Viewport::new(200, 300)).unwrap();
    let canvas = page.render_viewport(0.0).unwrap();
    let at = |row: u32| {
        let i = (((row * 50 + 20) * canvas.width() + 20) * 4) as usize;
        let p = &canvas.data()[i..i + 4];
        match (p[0], p[1], p[2]) {
            (255, 0, 0) => "red",
            (255, 255, 255) => "white",
            (0, 0, 0) => "black",
            _ => "other",
        }
    };
    assert_eq!(at(0), "red", "a same-origin mask shows the box");
    assert_eq!(at(1), "white", "a cross-origin mask without Access-Control-Allow-Origin hides it");
    assert_eq!(at(2), "red", "a cross-origin mask the response allows shows it");
    assert_eq!(at(3), "black", "the same cross-origin image as a background needs no permission");
}
