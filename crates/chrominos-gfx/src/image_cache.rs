//! The decoded-image cache (ADR-0073, SRS NFR-MEM-1): Chrome's
//! `cc::SoftwareImageDecodeCache` / `GpuImageDecodeCache` in one
//! process-wide LRU with a byte budget.
//!
//! A web image keeps its encoded bytes ([`crate::Bitmap::decode_discardable`]);
//! its decoded pixels, and the copies scaled to the size images are drawn
//! at ([`crate::Bitmap::scaled_to`]), live here. Drawing an image touches its
//! entry; when the cache is over budget the entries drawn longest ago go,
//! and an image drawn again after that is decoded again. Images far off
//! screen are not drawn, so theirs are the entries that go. A hidden tab's
//! images are discarded at once ([`crate::Bitmap::discard`]).
//!
//! The budget is 256 MiB (Chrome's GPU decode cache budget on desktop;
//! its software cache takes 128 MiB of locked memory plus discardable
//! memory beyond); `CHROMINOS_IMAGE_CACHE_MB` overrides it.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

/// The default budget in bytes.
pub const DEFAULT_BUDGET: usize = 256 << 20;

/// What an entry holds for a bitmap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Kind {
    /// The decoded image at its own size.
    Decoded,
    /// A copy scaled to the size it is drawn at.
    Scaled,
}

type Key = (u64, Kind);

struct Entry {
    pixmap: Arc<tiny_skia::Pixmap>,
    bytes: usize,
    /// When it was last used ([`Cache::tick`]).
    used: u64,
}

struct Cache {
    entries: HashMap<Key, Entry>,
    /// The entries by last use, oldest first.
    order: BTreeMap<u64, Key>,
    bytes: usize,
    budget: usize,
    tick: u64,
    decodes: u64,
    evictions: u64,
}

/// How full the cache is, and what it did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Bytes of pixels held.
    pub bytes: usize,
    /// Entries held (decoded images and scaled copies).
    pub entries: usize,
    /// The byte budget.
    pub budget: usize,
    /// Images decoded into the cache since the process started (first
    /// decodes and decodes again after eviction).
    pub decodes: u64,
    /// Entries evicted to stay within the budget.
    pub evictions: u64,
}

fn cache() -> MutexGuard<'static, Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let budget = std::env::var("CHROMINOS_IMAGE_CACHE_MB")
                .ok()
                .and_then(|v| v.trim().parse::<usize>().ok())
                .map_or(DEFAULT_BUDGET, |mb| mb << 20);
            Mutex::new(Cache::new(budget))
        })
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Cache {
    fn new(budget: usize) -> Self {
        Self { entries: HashMap::new(), order: BTreeMap::new(), bytes: 0, budget, tick: 0, decodes: 0, evictions: 0 }
    }

    fn put(&mut self, key: Key, pixmap: Arc<tiny_skia::Pixmap>, decoded: bool) {
        self.remove(key);
        self.tick += 1;
        let (tick, bytes) = (self.tick, pixmap.data().len());
        self.entries.insert(key, Entry { pixmap, bytes, used: tick });
        self.order.insert(tick, key);
        self.bytes += bytes;
        if decoded {
            self.decodes += 1;
        }
        self.shrink(Some(key));
    }

    fn touch(&mut self, key: Key) -> Option<Arc<tiny_skia::Pixmap>> {
        self.tick += 1;
        let tick = self.tick;
        let e = self.entries.get_mut(&key)?;
        self.order.remove(&e.used);
        e.used = tick;
        self.order.insert(tick, key);
        Some(Arc::clone(&e.pixmap))
    }

    fn remove(&mut self, key: Key) {
        if let Some(e) = self.entries.remove(&key) {
            self.order.remove(&e.used);
            self.bytes -= e.bytes;
        }
    }

    /// Evicts the least recently used entries, never `keep`, until the
    /// cache is within its budget.
    fn shrink(&mut self, keep: Option<Key>) {
        while self.bytes > self.budget {
            let Some((&tick, &key)) = self.order.iter().find(|(_, k)| Some(**k) != keep) else { break };
            self.order.remove(&tick);
            if let Some(e) = self.entries.remove(&key) {
                self.bytes -= e.bytes;
                self.evictions += 1;
            }
        }
    }
}

/// The entry for `id`'s `kind`, marked as just used.
pub(crate) fn get(id: u64, kind: Kind) -> Option<Arc<tiny_skia::Pixmap>> {
    cache().touch((id, kind))
}

/// Puts `pixmap` in as `id`'s `kind` (replacing any), then evicts what
/// the budget needs, oldest first; `decoded` counts it as a decode.
pub(crate) fn put(id: u64, kind: Kind, pixmap: Arc<tiny_skia::Pixmap>, decoded: bool) {
    cache().put((id, kind), pixmap, decoded);
}

/// Drops every entry of `id`.
pub(crate) fn remove(id: u64) {
    let mut c = cache();
    c.remove((id, Kind::Decoded));
    c.remove((id, Kind::Scaled));
}

/// Drops `id`'s scaled copy only.
pub(crate) fn remove_kind(id: u64, kind: Kind) {
    cache().remove((id, kind));
}

/// How full the cache is.
#[must_use]
pub fn stats() -> Stats {
    let c = cache();
    Stats { bytes: c.bytes, entries: c.entries.len(), budget: c.budget, decodes: c.decodes, evictions: c.evictions }
}

/// Sets the byte budget (evicting what it no longer allows); returns the
/// old one. For tests and memory pressure.
pub fn set_budget(bytes: usize) -> usize {
    let mut c = cache();
    let old = std::mem::replace(&mut c.budget, bytes);
    c.shrink(None);
    old
}

/// Drops every entry (memory pressure): images are decoded again when
/// next drawn.
pub fn purge() {
    let mut c = cache();
    c.entries.clear();
    c.order.clear();
    c.bytes = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixmap(w: u32, h: u32) -> Arc<tiny_skia::Pixmap> {
        Arc::new(tiny_skia::Pixmap::new(w, h).unwrap())
    }

    fn held(c: &Cache) -> Vec<u64> {
        let mut ids: Vec<u64> = c.entries.keys().map(|(id, _)| *id).collect();
        ids.sort_unstable();
        ids
    }

    #[test]
    fn least_recently_used_entries_go_first() {
        // 40 KB entries in a budget of three.
        let mut c = Cache::new(3 * 100 * 100 * 4);
        let d = Kind::Decoded;
        for i in 0..3 {
            c.put((i, d), pixmap(100, 100), true);
        }
        assert_eq!(held(&c), [0, 1, 2]);
        // Using the oldest makes the second the oldest.
        assert!(c.touch((0, d)).is_some());
        c.put((3, d), pixmap(100, 100), true);
        assert_eq!(held(&c), [0, 2, 3]);
        assert!(c.bytes <= c.budget);
        assert_eq!((c.decodes, c.evictions), (4, 1));
        assert!(c.touch((1, d)).is_none(), "evicted");
        // A scaled copy is an entry like the others: the oldest (image
        // 2's decoded pixels) makes room for it.
        c.put((2, Kind::Scaled), pixmap(50, 50), false);
        assert_eq!(held(&c), [0, 2, 3]);
        assert!(c.entries.contains_key(&(2, Kind::Scaled)) && !c.entries.contains_key(&(2, d)));
        // One entry larger than the budget is kept until the next.
        c.put((4, d), pixmap(200, 200), true);
        assert_eq!(held(&c), [4]);
        c.put((5, d), pixmap(10, 10), true);
        assert_eq!(held(&c), [5]);
        c.remove((5, d));
        assert_eq!((c.bytes, c.entries.len(), c.order.len()), (0, 0, 0));
    }

    /// Bytes the global cache holds for bitmap `id`.
    fn bytes_of(id: u64) -> usize {
        let c = cache();
        [Kind::Decoded, Kind::Scaled].iter().filter_map(|k| c.entries.get(&(id, *k))).map(|e| e.bytes).sum()
    }

    /// A discardable bitmap keeps its bytes; dropped from the cache, its
    /// pixels come back the same; its scaled copy counts against the
    /// budget too; and a bitmap dropped takes its entries with it.
    #[test]
    fn discardable_bitmaps_decode_again_and_their_entries_go_with_them() {
        let rgba: Vec<u8> = (0..64 * 48).flat_map(|i: u32| [(i % 256) as u8, (i / 256) as u8, 7, 255]).collect();
        let png = crate::Bitmap::from_rgba(64, 48, rgba).unwrap().png().unwrap();
        let b = crate::Bitmap::decode_discardable(png.as_slice()).unwrap();
        assert!(b.is_discardable() && b.is_decoded());
        assert_eq!((b.width(), b.height()), (64, 48));
        let first = b.pixels().to_vec();
        assert_eq!(bytes_of(b.id), 64 * 48 * 4);
        let scaled = b.scaled_to(32, 24).unwrap();
        assert_eq!(bytes_of(b.id), 64 * 48 * 4 + 32 * 24 * 4);
        b.discard();
        assert!(!b.is_decoded());
        assert_eq!(bytes_of(b.id), 0);
        let decodes = stats().decodes;
        assert_eq!(b.pixels().to_vec(), first, "decoded again, the same");
        assert!(stats().decodes > decodes);
        // The scaled copy is made again from them.
        assert_eq!(b.scaled_to(32, 24).unwrap().data(), scaled.data());
        // A bitmap that owns its pixels only has its scaled copy cached.
        let owned = crate::Bitmap::decode(&png).unwrap();
        let _ = owned.scaled_to(16, 12).unwrap();
        assert_eq!(bytes_of(owned.id), 16 * 12 * 4);
        owned.discard();
        assert!(owned.is_decoded() && !owned.is_discardable());
        assert_eq!(bytes_of(owned.id), 0);
        let id = b.id;
        drop(b);
        assert_eq!(bytes_of(id), 0, "dropped with the bitmap");
    }
}
