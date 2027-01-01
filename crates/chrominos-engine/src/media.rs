//! `<video>` elements (SRS FR-MEDIA-2): resource selection, the box's
//! natural size, and painting the current frame (or the poster) into the
//! content box.

use crate::{Page, resolve};
use chrominos_dom::{Document, NodeId};
use chrominos_gfx::{Bitmap, Canvas, DisplayItem, DisplayList, RectF};
use std::collections::HashSet;
use std::sync::Arc;
use url::Url;

/// The URL a media element plays (HTML §4.8.11.5 resource selection): its
/// `src` attribute, else the first `<source>` child with a `src` whose
/// `type`, if any, is MP4.
pub(crate) fn source(doc: &Document, node: NodeId, base: Option<&Url>) -> Option<Url> {
    let base = crate::doc_base(doc, base);
    let base = base.as_ref();
    let el = doc.node(node).as_element()?;
    if let Some(src) = el.attr("src") {
        return resolve(base, src.trim()).filter(|_| !src.trim().is_empty());
    }
    doc.children(node).find_map(|c| {
        let s = doc.node(c).as_element().filter(|e| e.local_name == "source")?;
        let ty = s.attr("type").unwrap_or("").trim().to_ascii_lowercase();
        let playable = ty.is_empty() || ["video/mp4", "audio/mp4", "audio/x-m4a"].iter().any(|t| ty.starts_with(t));
        let src = s.attr("src")?.trim();
        if playable && !src.is_empty() { resolve(base, src) } else { None }
    })
}

#[derive(PartialEq, Eq)]
enum Preload {
    None,
    Some,
}

/// Whether the `preload` attribute (HTML §4.8.11.4) is "none": nothing is
/// fetched until playback. Metadata (Chrome's default) and auto both load
/// the first frame.
fn preload(v: Option<&str>) -> Preload {
    if v.is_some_and(|v| v.trim().eq_ignore_ascii_case("none")) { Preload::None } else { Preload::Some }
}

/// Every `<video>` element, shadow trees included.
fn videos(doc: &Document) -> Vec<NodeId> {
    elements(doc, &["video"])
}

/// Every element with one of these names, shadow trees included.
fn elements(doc: &Document, names: &[&str]) -> Vec<NodeId> {
    doc.shadow_including_descendants(doc.root())
        .into_iter()
        .filter(|&n| doc.node(n).as_element().is_some_and(|e| names.contains(&e.local_name.as_ref())))
        .collect()
}

impl Page {
    /// Opens a player for each video element with a source and drops those
    /// of removed elements; gives each video box its natural size (the
    /// video's, else the poster's).
    pub(crate) fn sync_media(&mut self) {
        let mut keep = HashSet::new();
        for node in elements(&self.document, &["video", "audio"]) {
            let key = node.index();
            let el = self.document.node(node).as_element();
            let is_video = el.is_some_and(|e| e.local_name == "video");
            let has = |a: &str| el.is_some_and(|e| e.attr(a).is_some());
            // Autoplay needs `muted` (Chrome's autoplay policy: sound needs
            // a user gesture first).
            let autoplay = has("autoplay") && has("muted");
            let preload = preload(el.and_then(|e| e.attr("preload")));
            if self.media.has(key) {
                keep.insert(key);
            }
            // `preload="none"` waits for play() (from script, which opens
            // the player itself).
            if let Some(url) = source(&self.document, node, self.url.as_ref()).filter(|_| autoplay || preload != Preload::None) {
                self.media.open(key, &url, autoplay, has("loop"));
                keep.insert(key);
            }
            if !is_video {
                continue;
            }
            #[allow(clippy::cast_precision_loss)]
            let size = self
                .media
                .size(key)
                .filter(|&(w, h)| w > 0 && h > 0)
                .map(|(w, h)| (w as f32, h as f32))
                .or_else(|| self.images.posters.get(&node).map(|b| (b.width() as f32, b.height() as f32)));
            match size {
                Some(s) => self.images.sizes.insert(node, s),
                None => self.images.sizes.remove(&node),
            };
        }
        self.media.retain(&keep);
    }

    /// Applies what the players did since the last poll: a new size lays
    /// the page out again, a new frame paints it. Returns whether the
    /// page changed.
    pub(crate) fn poll_media(&mut self) -> bool {
        let c = self.media.take_changes();
        if c.relayout {
            self.update_rendering();
        }
        self.video_frames_changed |= c.frames;
        c.relayout || c.repaint
    }

    /// The frame a video shows now and its presentation time (µs), for
    /// the window to show through a layer.
    #[must_use]
    pub fn video_frame(&self, id: usize) -> Option<(i64, Arc<chrominos_media::Frame>)> {
        self.media.video_frame(id)
    }

    /// The page's players, for the window to take frames from as they come
    /// due, whatever the page's thread is doing (ADR-0081).
    #[must_use]
    pub fn players(&self) -> chrominos_media::Media {
        self.media.clone()
    }

    /// Tells the players which videos the window shows through layers:
    /// their new frames then need no repaint (ADR-0034).
    pub fn set_video_layers(&self, ids: &[usize]) {
        self.media.set_layered(ids);
    }

    /// Whether a video shown through a layer has a new frame since the
    /// last poll (the window updates the layer without a repaint).
    pub fn take_video_frames(&mut self) -> bool {
        std::mem::take(&mut self.video_frames_changed)
    }

    /// When the players next need [`Page::poll_scripts`].
    pub(crate) fn media_wake(&self) -> Option<std::time::Instant> {
        self.media.next_wake()
    }
}

/// Fetches each `<video poster>` image.
pub(crate) fn load_posters(doc: &Document, base: Option<&Url>) -> std::collections::HashMap<NodeId, Arc<Bitmap>> {
    let base = crate::doc_base(doc, base);
    let base = base.as_ref();
    let requests: Vec<(NodeId, Url)> = videos(doc)
        .into_iter()
        .filter_map(|n| {
            let p = doc.node(n).as_element()?.attr("poster")?.trim();
            if p.is_empty() { None } else { Some((n, resolve(base, p)?)) }
        })
        .collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = requests
            .iter()
            .map(|(n, u)| scope.spawn(move || Some((*n, Arc::new(Bitmap::decode(&chrominos_net::fetch(u).ok()?.body).ok()?)))))
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok().flatten()).collect()
    })
}

/// A video's frame and poster as they were, for painting it apart from
/// the page ([`crate::EmbedSnapshot`]).
#[derive(Clone)]
pub(crate) struct VideoSnapshot {
    /// The frame shown then.
    pub playing: Option<Arc<chrominos_media::Frame>>,
    pub poster: Option<Arc<Bitmap>>,
    /// Whether the element had a player.
    pub known: bool,
}

/// Paints the video element with node index `id` into `area` (its
/// content box on the canvas): the current frame, else the poster,
/// scaled to fit and centred (`object-fit: contain`, the video
/// default). Returns false when `id` is not a video with either.
pub(crate) fn paint_video(
    media: &chrominos_media::Media,
    posters: &std::collections::HashMap<NodeId, Arc<Bitmap>>,
    canvas: &mut Canvas,
    id: usize,
    area: RectF,
) -> bool {
    let poster = posters.iter().find(|(n, _)| n.index() == id).map(|(_, b)| Arc::clone(b));
    paint_video_snapshot(&VideoSnapshot { playing: media.video_frame(id).map(|(_, f)| f), poster, known: media.has(id) }, canvas, id, area)
}

/// [`paint_video`] from what a video showed when `video` was taken.
pub(crate) fn paint_video_snapshot(video: &VideoSnapshot, canvas: &mut Canvas, id: usize, area: RectF) -> bool {
    // Scaled to fit and centred (`object-fit: contain`).
    let fit = |bw: f32, bh: f32| {
        let k = (area.w / bw).min(area.h / bh);
        let (w, h) = (bw * k, bh * k);
        RectF::new(area.x + (area.w - w) / 2.0, area.y + (area.h - h) / 2.0, w, h)
    };
    // The window shows a playing frame through a layer of its own,
    // behind the page: the page leaves a hole there (ADR-0034).
    if let Some(frame) = &video.playing {
        #[allow(clippy::cast_precision_loss)]
        let (bw, bh) = (frame.size().0 as f32, frame.size().1 as f32);
        if bw > 0.0 && bh > 0.0 && area.w > 0.0 && area.h > 0.0 {
            canvas.push_clip(area);
            let punched = canvas.punch_video_hole(id, fit(bw, bh));
            canvas.pop_clip();
            if punched {
                return true;
            }
        }
    }
    let Some(bitmap) = video.playing.as_ref().and_then(|f| f.bitmap()).or_else(|| video.poster.clone()) else { return video.known };
    #[allow(clippy::cast_precision_loss)]
    let (bw, bh) = (bitmap.width() as f32, bitmap.height() as f32);
    if bw <= 0.0 || bh <= 0.0 || area.w <= 0.0 || area.h <= 0.0 {
        return true;
    }
    let rect = fit(bw, bh);
    canvas.push_clip(area);
    let mut list = DisplayList::default();
    list.push(DisplayItem::Image { rect, bitmap });
    canvas.draw_display_list(&list, chrominos_text::FontContext::global(), 0.0, 0.0);
    canvas.pop_clip();
    true
}
