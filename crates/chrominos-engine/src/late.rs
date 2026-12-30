//! What a page in the window is still waiting for after it is shown and in
//! use (SRS NFR-PERF-27; the facebook branch's design, on main's load): its parsed images, its video posters and its web
//! fonts, each put in when it arrives. The window's `load` waits for the
//! images (HTML §8.4 "delay the load event"), not the page.

use crate::{Decoded, Images, Page, WebFonts, media, resolve};
use chrominos_css::{MediaEnvironment, Stylesheet};
use chrominos_dom::{Document, NodeId};
use chrominos_gfx::Bitmap;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};
use url::Url;

/// How long the first rendering waits for the fonts: those in the cache
/// are ready at once, and text then does not change its face.
const FONTS_AT_HAND: Duration = Duration::from_millis(50);

/// Arrivals within this time of the last ones are put in together: each
/// may lay the page out again.
const TOGETHER: Duration = Duration::from_millis(100);

enum Arrival {
    /// The image at a URL, `None` when it is broken.
    Image(String, Option<Decoded>),
    Posters(HashMap<NodeId, Arc<Bitmap>>),
    Fonts(WebFonts),
}

pub(crate) struct Late {
    arrivals: Receiver<Arrival>,
    /// The `<img>`s waiting for each URL, and whether `load` waits for
    /// them (one that is not `loading=lazy`).
    images: HashMap<String, (Vec<NodeId>, bool)>,
    /// Arrived, not yet put in.
    here: Vec<Arrival>,
    put_in: Instant,
}

/// The `<img>`s of `doc` with the URLs they show.
fn sources(doc: &Document, base: Option<&Url>) -> Vec<(NodeId, Url)> {
    let base = crate::doc_base(doc, base);
    let nodes = doc.shadow_including_descendants(doc.root()).into_iter();
    nodes.filter_map(|n| Some((n, source(doc, base.as_ref(), n)?))).collect()
}

fn source(doc: &Document, base: Option<&Url>, n: NodeId) -> Option<Url> {
    let el = doc.node(n).as_element().filter(|e| e.local_name == "img")?;
    resolve(base, el.attr("src").map(str::trim).filter(|s| !s.is_empty())?)
}

impl Late {
    /// Starts fetching what `doc` shows besides the `here` images.
    pub fn start(doc: &Document, base: Option<&Url>, here: &Images, sheets: &[Arc<Stylesheet>], env: MediaEnvironment) -> Self {
        let (tx, arrivals) = channel();
        let mut images: HashMap<String, (Vec<NodeId>, bool)> = HashMap::new();
        for (n, url) in sources(doc, base) {
            if here.bitmaps.contains_key(&n) {
                continue;
            }
            let lazy = doc.node(n).as_element().and_then(|e| e.attr("loading")).is_some_and(|v| v.trim().eq_ignore_ascii_case("lazy"));
            let entry = images.entry(url.to_string()).or_default();
            entry.0.push(n);
            entry.1 |= !lazy;
            if entry.0.len() == 1 {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let image = chrominos_net::fetch(&url).ok().and_then(|r| crate::decode_image(&r));
                    let _ = tx.send(Arrival::Image(url.to_string(), image));
                });
            }
        }
        let (doc, base, sheets) = (doc.clone(), base.cloned(), sheets.to_vec());
        std::thread::spawn(move || {
            let _ = tx.send(Arrival::Fonts(crate::fonts::load_web_fonts(&sheets, &env, &doc)));
            let posters = media::load_posters(&doc, base.as_ref());
            if !posters.is_empty() {
                let _ = tx.send(Arrival::Posters(posters));
            }
        });
        Self { arrivals, images, here: Vec::new(), put_in: Instant::now() }
    }

    /// The `<img>` elements whose image is on its way.
    pub fn pending(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.images.values().flat_map(|(nodes, _)| nodes.iter().copied())
    }

    /// Whether `load` has nothing to wait for here.
    pub fn settled(&self) -> bool {
        !self.images.values().any(|(_, holds)| *holds)
    }
}

impl Page {
    /// Takes the web fonts if they are as good as here.
    pub(crate) fn take_fonts_at_hand(&mut self) {
        let Some(late) = &mut self.late else { return };
        let until = Instant::now() + FONTS_AT_HAND;
        while let Ok(a) = late.arrivals.recv_timeout(until.saturating_duration_since(Instant::now())) {
            if let Arrival::Fonts(f) = a {
                if !self.fonts_reloaded {
                    self.web_fonts = Arc::new(f);
                }
                return;
            }
            late.here.push(a);
        }
    }

    /// Puts in what has arrived since the last call. Returns whether the
    /// page changed.
    pub(crate) fn take_late(&mut self) -> bool {
        let Some(late) = &mut self.late else { return false };
        let mut all = false;
        loop {
            match late.arrivals.try_recv() {
                Ok(a) => late.here.push(a),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    all = true;
                    break;
                }
            }
        }
        if late.here.is_empty() || (!all && late.put_in.elapsed() < TOGETHER) {
            if all {
                self.late = None;
            }
            return false;
        }
        late.put_in = Instant::now();
        let arrived = std::mem::take(&mut late.here);
        let base = crate::doc_base(&self.document, self.url.as_ref());
        let mut relayout = false;
        for a in arrived {
            match a {
                Arrival::Image(url, image) => {
                    for n in late.images.remove(&url).unwrap_or_default().0 {
                        // Script may have given it another image meanwhile.
                        // No longer on its way (see `PENDING_IMAGE`).
                        if !self.images.bitmaps.contains_key(&n) && self.images.sizes.get(&n) == Some(&crate::PENDING_IMAGE) {
                            self.images.sizes.remove(&n);
                            relayout = true;
                        }
                        if source(&self.document, base.as_ref(), n).is_none_or(|u| u.as_str() != url) {
                            continue;
                        }
                        // Also when broken: its alternative text shows.
                        relayout = true;
                        match &image {
                            Some((b, size)) => {
                                self.images.sizes.insert(n, *size);
                                self.images.bitmaps.insert(n, Arc::clone(b));
                            }
                            None => {
                                self.images.bitmaps.entry(n).or_insert_with(chrominos_paint::broken_image_icon);
                            }
                        }
                    }
                }
                Arrival::Posters(p) => {
                    self.images.posters.extend(p);
                    relayout = true;
                }
                // Fonts loaded since for the stylesheets scripts changed
                // are newer.
                Arrival::Fonts(f) if !self.fonts_reloaded => {
                    relayout |= !f.is_empty();
                    self.web_fonts = Arc::new(f);
                }
                Arrival::Fonts(_) => {}
            }
        }
        if all {
            self.late = None;
        }
        if relayout {
            self.update_rendering();
        }
        relayout
    }
}
