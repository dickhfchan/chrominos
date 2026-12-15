//! Decoded images stay within the decoded-image cache's budget however
//! many a page has (ADR-0073, SRS NFR-MEM-1): a page of 300 large images,
//! scrolled from top to bottom and back, holds no more decoded pixels
//! than the budget, and each image still paints its own pixels when it
//! comes back into view (decoded again). A tab sent to the background
//! drops its decoded images (NFR-MEM-2).

use chrominos_engine::{Page, Viewport};
use chrominos_gfx::{Bitmap, image_cache};
use chrominos_net::Url;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

const IMAGES: usize = 300;
/// Each image's pixel size: 3 MB decoded, 900 MB for all of them.
const W: u32 = 1000;
const H: u32 = 750;
/// The budget the test gives the cache: ten images' worth.
const BUDGET: usize = 32 << 20;

fn color(i: usize) -> [u8; 3] {
    let i = u8::try_from(i % 256).unwrap();
    [i, 255 - i, u8::try_from((usize::from(i) * 7) % 256).unwrap()]
}

/// A solid image of `color(i)`, as a PNG.
fn png(i: usize) -> Vec<u8> {
    let [r, g, b] = color(i);
    let rgba: Vec<u8> = std::iter::repeat_n([r, g, b, 255], (W * H) as usize).flatten().collect();
    Bitmap::from_rgba(W, H, rgba).unwrap().png().unwrap()
}

fn page_html() -> String {
    let mut html = String::from("<!doctype html><style>body { margin: 0 } img { display: block; width: 400px; height: 300px }</style>");
    for i in 0..IMAGES {
        html.push_str(&format!("<img src=/img/{i}.png>"));
    }
    html
}

/// Serves the page and its images on a free port of 127.0.0.1.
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
                let (mime, body) = match path.strip_prefix("/img/").and_then(|p| p.strip_suffix(".png")).and_then(|n| n.parse().ok()) {
                    Some(i) => ("image/png", png(i)),
                    None => ("text/html", page_html().into_bytes()),
                };
                let mut out = &stream;
                let _ = write!(
                    out,
                    "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = out.write_all(&body);
            });
        }
    });
    port
}

/// The colour in the middle of the image at the top of the viewport.
fn shown(page: &Page, scroll_y: f32) -> [u8; 3] {
    let c = page.render_viewport(scroll_y).unwrap();
    let rgba = c.to_rgba();
    let at = ((150 * c.width() + 200) * 4) as usize;
    [rgba[at], rgba[at + 1], rgba[at + 2]]
}

#[test]
fn scrolling_hundreds_of_large_images_stays_within_the_budget() {
    image_cache::set_budget(BUDGET);
    let port = serve();
    let url = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    let start = Instant::now();
    let mut page = Page::load(&url, Viewport::new(800, 600)).unwrap();
    assert!(start.elapsed() < Duration::from_secs(120));
    assert!(page.document_height() >= 300.0 * IMAGES as f32);
    let after_load = image_cache::stats();
    assert!(after_load.bytes <= BUDGET, "{after_load:?}");
    assert!(after_load.decodes >= IMAGES as u64, "each image was decoded at load: {after_load:?}");
    // Down the page, an image at a time.
    for i in 0..IMAGES {
        #[allow(clippy::cast_precision_loss)]
        let y = 300.0 * i as f32;
        page.set_viewport_scroll(0.0, y);
        assert_eq!(shown(&page, y), color(i), "image {i}");
        let s = image_cache::stats();
        assert!(s.bytes <= BUDGET, "at image {i}: {s:?}");
    }
    // Back at the top: the first images were evicted long ago, and are
    // decoded again.
    let before = image_cache::stats();
    for i in (0..20).rev() {
        #[allow(clippy::cast_precision_loss)]
        let y = 300.0 * i as f32;
        page.set_viewport_scroll(0.0, y);
        assert_eq!(shown(&page, y), color(i), "image {i}, scrolled back to");
    }
    let back = image_cache::stats();
    assert!(back.decodes > before.decodes, "decoded again: {before:?} → {back:?}");
    assert!(back.bytes <= BUDGET, "{back:?}");
    assert!(back.evictions > 0);

    // A tab sent to the background drops what it decoded; shown again,
    // it paints the same.
    page.set_viewport_scroll(0.0, 0.0);
    assert_eq!(shown(&page, 0.0), color(0));
    let shown_bytes = image_cache::stats().bytes;
    assert!(shown_bytes > 0);
    page.discard_decoded_images();
    let hidden = image_cache::stats();
    assert_eq!(hidden.bytes, 0, "nothing decoded is kept for a hidden tab: {hidden:?}");
    assert_eq!(shown(&page, 0.0), color(0));
    assert!(image_cache::stats().decodes > hidden.decodes);
}
