//! Media Source Extensions (SRS FR-MEDIA-4, W3C MSE): the coded frames
//! script appends to a `SourceBuffer`, kept by presentation time, and the
//! loops that decode them for a player.
//!
//! The byte stream format is ISO BMFF (MSE byte stream format registry,
//! "ISO BMFF"): an initialization segment (`ftyp`, `moov`) describing one
//! H.264 or AAC track, then media segments (`moof`, `mdat`). Boxes are
//! parsed here: the `mp4` crate reads whole files, and a source buffer
//! receives a stream in pieces.

use crate::{State, micros};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// A video track's codec and what its decoder is set up with.
#[derive(Debug, PartialEq)]
pub(crate) enum VideoCodec {
    /// H.264: the parameter sets of `avcC`.
    H264 { sps: Vec<u8>, pps: Vec<u8>, nal_length_size: usize },
    /// AV1: the body of `av1C` (AV1 in ISO BMFF §2.3).
    Av1 { av1c: Vec<u8> },
}

/// What decodes a track, from its initialization segment.
#[derive(Debug, PartialEq)]
pub(crate) enum Config {
    /// A video track of this size.
    Video { codec: VideoCodec, width: u32, height: u32 },
    /// AAC: the `AudioSpecificConfig` of `esds`.
    Audio { asc: Vec<u8>, rate: u32, channels: usize },
}

/// The track an initialization segment describes.
struct Init {
    config: Arc<Config>,
    track_id: u32,
    timescale: u32,
    /// `trex` defaults for samples that give none.
    default_duration: u32,
    default_size: u32,
    default_flags: u32,
}

/// One coded frame. Times are in microseconds, with the buffer's
/// `timestampOffset` applied.
#[derive(Clone)]
pub(crate) struct Sample {
    pub dts: i64,
    pub pts: i64,
    pub dur: i64,
    /// Decoding can start here.
    pub sync: bool,
    pub data: Arc<[u8]>,
    pub config: Arc<Config>,
}

/// One `SourceBuffer`.
#[derive(Default)]
pub(crate) struct Buffer {
    /// Whether the buffer was added for a video type.
    pub video: bool,
    /// Appended bytes not yet a whole box (or a `moof` awaiting its `mdat`).
    pending: Vec<u8>,
    init: Option<Init>,
    /// The coded frames, in decoding order.
    pub samples: Vec<Sample>,
    /// Bytes of coded frames held.
    bytes: usize,
}

/// A `MediaSource`'s buffers.
#[derive(Default)]
pub(crate) struct Store {
    pub buffers: Vec<Buffer>,
    /// `endOfStream()` was called: no more frames are coming.
    pub ended: bool,
    /// `MediaSource.duration`, once script set it.
    pub duration: Option<f64>,
}

/// Frames further apart than this are not played across: playback waits
/// at the gap, as Chrome does for all but the smallest gaps.
const GAP: i64 = 500_000;

/// The most coded bytes a video buffer holds, and an audio buffer:
/// Chrome's `kDefaultVideoMemoryLimit` and `kDefaultAudioMemoryLimit`.
/// Past them an append evicts frames first (MSE §3.5.13).
pub(crate) const VIDEO_LIMIT: usize = 150 << 20;
pub(crate) const AUDIO_LIMIT: usize = 12 << 20;

fn be32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

fn be64(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(d.get(at..at + 8)?.try_into().ok()?))
}

fn be16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(d.get(at..at + 2)?.try_into().ok()?))
}

/// The box at the start of `d`: its type, its body's range and its whole
/// size. `None` while the box is incomplete.
fn next_box(d: &[u8]) -> Option<([u8; 4], std::ops::Range<usize>, usize)> {
    let size32 = be32(d, 0)?;
    let kind: [u8; 4] = d.get(4..8)?.try_into().ok()?;
    let (header, size) = match size32 {
        1 => (16, usize::try_from(be64(d, 8)?).ok()?),
        0 => return None, // to the end of a stream that has none
        n => (8, n as usize),
    };
    (size >= header && d.len() >= size).then_some((kind, header..size, size))
}

/// The child boxes of a container's body.
fn children(body: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some((kind, range, size)) = next_box(&body[at..]) {
        out.push((kind, &body[at + range.start..at + range.end]));
        at += size;
    }
    out
}

fn child<'a>(body: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    children(body).into_iter().find(|(k, _)| k == kind).map(|(_, b)| b)
}

/// Reads a descriptor header (ISO/IEC 14496-1 §8.3.3): its tag and the
/// range of its payload.
fn descriptor(d: &[u8], mut at: usize) -> Option<(u8, std::ops::Range<usize>)> {
    let tag = *d.get(at)?;
    at += 1;
    let mut len = 0usize;
    for _ in 0..4 {
        let b = *d.get(at)?;
        at += 1;
        len = (len << 7) | usize::from(b & 0x7f);
        if b & 0x80 == 0 {
            break;
        }
    }
    (at + len <= d.len()).then_some((tag, at..at + len))
}

/// The `AudioSpecificConfig` inside an `esds` box.
fn audio_specific_config(esds: &[u8]) -> Option<Vec<u8>> {
    let (tag, es) = descriptor(esds, 4)?;
    if tag != 0x03 {
        return None;
    }
    let flags = *esds.get(es.start + 2)?;
    let mut at = es.start + 3;
    if flags & 0x80 != 0 {
        at += 2;
    }
    if flags & 0x40 != 0 {
        at += 1 + usize::from(*esds.get(at)?);
    }
    if flags & 0x20 != 0 {
        at += 2;
    }
    let (tag, dec) = descriptor(esds, at)?;
    if tag != 0x04 {
        return None;
    }
    let (tag, info) = descriptor(esds, dec.start + 13)?;
    (tag == 0x05).then(|| esds[info].to_vec())
}

/// The first of `count` length-prefixed parameter sets at `at` in an
/// `avcC` box, and where the list ends.
fn parameter_sets(avcc: &[u8], mut at: usize, count: usize) -> Option<(Vec<u8>, usize)> {
    let mut first = None;
    for _ in 0..count {
        let len = usize::from(be16(avcc, at)?);
        let set = avcc.get(at + 2..at + 2 + len)?;
        first.get_or_insert_with(|| set.to_vec());
        at += 2 + len;
    }
    Some((first?, at))
}

const AAC_RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];

/// Parses a `moov` box's first track.
fn parse_init(moov: &[u8]) -> Result<Init, String> {
    let trak = child(moov, b"trak").ok_or("no track")?;
    let tkhd = child(trak, b"tkhd").ok_or("no tkhd")?;
    let track_id = be32(tkhd, if tkhd.first() == Some(&1) { 20 } else { 12 }).ok_or("short tkhd")?;
    let mdia = child(trak, b"mdia").ok_or("no mdia")?;
    let mdhd = child(mdia, b"mdhd").ok_or("no mdhd")?;
    let timescale = be32(mdhd, if mdhd.first() == Some(&1) { 20 } else { 12 }).ok_or("short mdhd")?.max(1);
    let stsd = child(mdia, b"minf").and_then(|m| child(m, b"stbl")).and_then(|s| child(s, b"stsd")).ok_or("no sample description")?;
    let (kind, entry) = children(stsd.get(8..).ok_or("short stsd")?).into_iter().next().ok_or("no sample entry")?;
    let config = match &kind {
        b"avc1" | b"avc3" => {
            let (width, height) = (be16(entry, 24).ok_or("short avc1")?, be16(entry, 26).ok_or("short avc1")?);
            let avcc = child(entry.get(78..).ok_or("short avc1")?, b"avcC").ok_or("no avcC")?;
            let nal_length_size = usize::from(*avcc.get(4).ok_or("short avcC")? & 3) + 1;
            let (sps, at) = parameter_sets(avcc, 6, usize::from(avcc.get(5).ok_or("short avcC")? & 0x1f)).ok_or("no SPS")?;
            let (pps, _) = parameter_sets(avcc, at + 1, usize::from(*avcc.get(at).ok_or("short avcC")?)).ok_or("no PPS")?;
            Config::Video { codec: VideoCodec::H264 { sps, pps, nal_length_size }, width: u32::from(width), height: u32::from(height) }
        }
        b"av01" => {
            let (width, height) = (be16(entry, 24).ok_or("short av01")?, be16(entry, 26).ok_or("short av01")?);
            let av1c = child(entry.get(78..).ok_or("short av01")?, b"av1C").ok_or("no av1C")?;
            // marker 1, version 1; then profile, level, tier and depth.
            if av1c.len() < 4 || av1c[0] != 0x81 {
                return Err("bad av1C".into());
            }
            Config::Video { codec: VideoCodec::Av1 { av1c: av1c.to_vec() }, width: u32::from(width), height: u32::from(height) }
        }
        b"mp4a" => {
            let esds = child(entry.get(28..).ok_or("short mp4a")?, b"esds").ok_or("no esds")?;
            let asc = audio_specific_config(esds).filter(|a| a.len() >= 2).ok_or("no AAC configuration")?;
            let object = asc[0] >> 3;
            if object != 2 {
                return Err(format!("unsupported AAC object type {object}"));
            }
            let freq = usize::from(((asc[0] & 7) << 1) | (asc[1] >> 7));
            let rate = *AAC_RATES.get(freq).ok_or("AAC sample rate")?;
            let channels = usize::from((asc[1] >> 3) & 0xf).clamp(1, 2);
            Config::Audio { asc: asc[..2].to_vec(), rate, channels }
        }
        other => return Err(format!("unsupported sample entry {}", String::from_utf8_lossy(other))),
    };
    let trex = child(moov, b"mvex")
        .and_then(|m| children(m).into_iter().find(|(k, b)| k == b"trex" && be32(b, 4) == Some(track_id)).map(|(_, b)| b));
    let default = |at: usize| trex.and_then(|t| be32(t, at)).unwrap_or(0);
    Ok(Init {
        config: Arc::new(config),
        track_id,
        timescale,
        default_duration: default(12),
        default_size: default(16),
        default_flags: default(20),
    })
}

/// The frames of one media segment: `segment` is a `moof` box followed by
/// its `mdat`, `moof` the former's body.
fn parse_fragment(init: &Init, segment: &[u8], moof: &[u8], offset: i64) -> Vec<Sample> {
    let mut out = Vec::new();
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let micro = |t: i64| (t as f64 * 1e6 / f64::from(init.timescale)).round() as i64;
    for (kind, traf) in children(moof) {
        if &kind != b"traf" {
            continue;
        }
        let Some(tfhd) = child(traf, b"tfhd") else { continue };
        let flags = be32(tfhd, 0).unwrap_or(0) & 0x00ff_ffff;
        if be32(tfhd, 4) != Some(init.track_id) {
            continue;
        }
        let mut at = 8;
        let mut field = |bit: u32, len: usize| {
            let v = (flags & bit != 0).then(|| if len == 8 { be64(tfhd, at) } else { be32(tfhd, at).map(u64::from) }).flatten();
            if flags & bit != 0 {
                at += len;
            }
            v
        };
        let base = field(0x1, 8);
        let _description = field(0x2, 4);
        #[allow(clippy::cast_possible_truncation)]
        let default_duration = field(0x8, 4).map_or(init.default_duration, |v| v as u32);
        #[allow(clippy::cast_possible_truncation)]
        let default_size = field(0x10, 4).map_or(init.default_size, |v| v as u32);
        #[allow(clippy::cast_possible_truncation)]
        let default_flags = field(0x20, 4).map_or(init.default_flags, |v| v as u32);
        let mut dts = child(traf, b"tfdt")
            .and_then(|t| if t.first() == Some(&1) { be64(t, 4) } else { be32(t, 4).map(u64::from) })
            .and_then(|v| i64::try_from(v).ok())
            .unwrap_or(0);
        // Data offsets count from the `moof` box (`default-base-is-moof`,
        // and what a stream without file offsets can mean by any other).
        let _ = base;
        let mut data_at = 0usize;
        for (kind, trun) in children(traf) {
            if &kind != b"trun" {
                continue;
            }
            let version = trun.first().copied().unwrap_or(0);
            let tf = be32(trun, 0).unwrap_or(0) & 0x00ff_ffff;
            let count = be32(trun, 4).unwrap_or(0) as usize;
            let mut at = 8;
            if tf & 0x1 != 0 {
                #[allow(clippy::cast_possible_wrap)]
                let off = be32(trun, at).unwrap_or(0) as i32;
                data_at = usize::try_from(off).unwrap_or(0);
                at += 4;
            }
            let first_flags = (tf & 0x4 != 0).then(|| be32(trun, at)).flatten();
            if tf & 0x4 != 0 {
                at += 4;
            }
            for i in 0..count {
                let mut next = |bit: u32| {
                    let v = (tf & bit != 0).then(|| be32(trun, at)).flatten();
                    if tf & bit != 0 {
                        at += 4;
                    }
                    v
                };
                let duration = next(0x100).unwrap_or(default_duration);
                let size = next(0x200).unwrap_or(default_size) as usize;
                let sample_flags = next(0x400).or(if i == 0 { first_flags } else { None }).unwrap_or(default_flags);
                #[allow(clippy::cast_possible_wrap)]
                let cto = next(0x800).map_or(0, |v| if version == 0 { i64::from(v) } else { i64::from(v as i32) });
                let Some(data) = segment.get(data_at..data_at + size) else { return out };
                data_at += size;
                let video = matches!(*init.config, Config::Video { .. });
                out.push(Sample {
                    dts: micro(dts) + offset,
                    pts: micro(dts + cto) + offset,
                    dur: micro(i64::from(duration)).max(1),
                    // `sample_is_non_sync_sample`.
                    sync: !video || sample_flags & 0x0001_0000 == 0,
                    data: Arc::from(data),
                    config: Arc::clone(&init.config),
                });
                dts += i64::from(duration);
            }
        }
    }
    out
}

impl Buffer {
    /// Whether an initialization segment has arrived.
    pub fn config(&self) -> Option<&Arc<Config>> {
        self.init.as_ref().map(|i| &i.config)
    }

    /// The most coded bytes the buffer holds.
    pub fn limit(&self) -> usize {
        if self.video { VIDEO_LIMIT } else { AUDIO_LIMIT }
    }

    /// Bytes of coded frames held.
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// The coded frame eviction algorithm (MSE §3.5.13), as Chrome's
    /// `SourceBufferStream::GarbageCollectIfNeeded` runs it: makes room for
    /// `incoming` more bytes within [`Buffer::limit`], dropping first the
    /// groups of pictures (a sync frame up to the next) played before the
    /// one at `now` (µs), oldest first, then those after it, latest first.
    /// `false`: the buffer is still full (`QuotaExceededError`).
    pub fn evict(&mut self, incoming: usize, now: i64) -> bool {
        let limit = self.limit();
        // Before the playing group: whole groups that end by `now`.
        while self.bytes + incoming > limit {
            let cut = self.samples.iter().skip(1).position(|s| s.sync).map_or(self.samples.len(), |i| i + 1);
            if cut == 0 || self.samples[..cut].iter().any(|s| s.pts + s.dur > now) {
                break;
            }
            self.bytes -= self.samples.drain(..cut).map(|s| s.data.len()).sum::<usize>();
        }
        // After it: the last group, while it starts after `now`.
        while self.bytes + incoming > limit {
            let Some(last) = self.samples.iter().rposition(|s| s.sync) else { break };
            if self.samples[last..].iter().any(|s| s.pts <= now) {
                break;
            }
            self.bytes -= self.samples.drain(last..).map(|s| s.data.len()).sum::<usize>();
        }
        self.bytes + incoming <= limit
    }

    /// The coded frame processing of an append (MSE §3.5.1, §3.5.8):
    /// parses the whole boxes now here. `offset` is `timestampOffset` in
    /// microseconds; `now` the playback position, before which frames are
    /// evicted first if the buffer is over its limit.
    pub fn append(&mut self, bytes: &[u8], offset: i64, now: i64) -> Result<(), String> {
        self.pending.extend_from_slice(bytes);
        let mut at = 0;
        while let Some((kind, body, size)) = next_box(&self.pending[at..]) {
            match &kind {
                b"moov" => {
                    let init = parse_init(&self.pending[at + body.start..at + body.end])?;
                    if matches!(*init.config, Config::Video { .. }) != self.video {
                        return Err("the track is not of the buffer's type".into());
                    }
                    // The same configuration keeps its decoder.
                    let config = match &self.init {
                        Some(old) if *old.config == *init.config => Arc::clone(&old.config),
                        _ => Arc::clone(&init.config),
                    };
                    self.init = Some(Init { config, ..init });
                }
                b"moof" => {
                    // With its `mdat`, which follows it.
                    let Some((next, _, next_size)) = next_box(&self.pending[at + size..]) else { break };
                    if &next == b"mdat" {
                        let init = self.init.as_ref().ok_or("a media segment before the initialization segment")?;
                        let segment = &self.pending[at..at + size + next_size];
                        let samples = parse_fragment(init, segment, &segment[body], offset);
                        self.insert(samples);
                        at += next_size;
                    }
                }
                _ => {} // ftyp, styp, sidx, free, a stray mdat…
            }
            at += size;
        }
        self.pending.drain(..at);
        if self.pending.len() > 64 << 20 {
            return Err("not an ISO BMFF stream".into());
        }
        // Over the limit still (an append larger than the room the
        // eviction before it made): played frames go first, as there.
        self.evict(0, now);
        Ok(())
    }

    /// Puts a segment's frames (decoding order) among those held,
    /// replacing what they overlap (§3.5.8 steps 13–14, by decoding time).
    fn insert(&mut self, new: Vec<Sample>) {
        let (Some(first), Some(last)) = (new.first(), new.last()) else { return };
        let (from, to) = (first.dts, last.dts + last.dur);
        let start = self.samples.partition_point(|s| s.dts < from);
        let end = self.samples.partition_point(|s| s.dts < to);
        self.bytes += new.iter().map(|s| s.data.len()).sum::<usize>();
        self.bytes -= self.samples.splice(start..end, new).map(|s| s.data.len()).sum::<usize>();
    }

    /// `remove(start, end)` (§3.5.9), in microseconds: the frames
    /// presented in the range, and for video those that needed them, up
    /// to the next sync frame.
    pub fn remove(&mut self, start: i64, end: i64) {
        let mut dropping = false;
        let video = self.video;
        let mut freed = 0;
        self.samples.retain(|s| {
            let inside = s.pts >= start && s.pts < end;
            if inside {
                dropping = true;
            } else if s.sync || !video {
                dropping = false;
            }
            if inside || dropping {
                freed += s.data.len();
            }
            !(inside || dropping)
        });
        self.bytes -= freed;
    }

    /// `buffered` (§3.1): the presentation ranges held, in seconds;
    /// frames less than two frame durations apart are one range.
    pub fn ranges(&self) -> Vec<(f64, f64)> {
        let mut spans: Vec<(i64, i64, i64)> = self.samples.iter().map(|s| (s.pts, s.pts + s.dur, s.dur)).collect();
        spans.sort_unstable();
        let mut out: Vec<(i64, i64)> = Vec::new();
        for (a, b, dur) in spans {
            match out.last_mut() {
                Some(last) if a <= last.1 + 2 * dur => last.1 = last.1.max(b),
                _ => out.push((a, b)),
            }
        }
        #[allow(clippy::cast_precision_loss)]
        out.into_iter().map(|(a, b)| (a.max(0) as f64 / 1e6, b.max(0) as f64 / 1e6)).collect()
    }
}

impl Store {
    /// `HTMLMediaElement.buffered` (§10): where every buffer has frames;
    /// once the stream has ended, each buffer reaches the longest's end.
    pub fn ranges(&self) -> Vec<(f64, f64)> {
        let mut all = self.buffers.iter().map(Buffer::ranges);
        let Some(mut acc) = all.next() else { return Vec::new() };
        let highest = self.buffers.iter().filter_map(|b| b.ranges().last().map(|r| r.1)).fold(0.0, f64::max);
        let stretch = |mut r: Vec<(f64, f64)>| {
            if self.ended
                && let Some(last) = r.last_mut()
            {
                last.1 = highest;
            }
            r
        };
        acc = stretch(acc);
        for r in all {
            let r = stretch(r);
            acc = acc.iter().flat_map(|&(a, b)| r.iter().map(move |&(c, d)| (a.max(c), b.min(d)))).filter(|(a, b)| a < b).collect();
        }
        acc
    }

    fn track(&self, video: bool) -> Option<&Buffer> {
        self.buffers.iter().find(|b| b.video == video && b.init.is_some())
    }
}

type Shared = Arc<(Mutex<State>, Condvar)>;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Tells the player's state what the buffers' initialization segments
/// say: the element has its metadata once every buffer has one.
fn sync_metadata(s: &mut State, store: &Store) {
    s.has_video = store.buffers.iter().any(|b| b.video);
    if store.buffers.is_empty() || store.buffers.iter().any(|b| b.init.is_none()) {
        return;
    }
    if let Some(Config::Video { width, height, .. }) = store.track(true).and_then(Buffer::config).map(|c| &**c) {
        (s.width, s.height) = (*width, *height);
    }
    s.duration = Some(store.duration.unwrap_or(f64::INFINITY));
}

/// Decodes the video buffer's frames a few ahead of the clock, until the
/// player is dropped: [`crate::decode_loop`] over a store that grows,
/// shrinks and has gaps.
pub(crate) fn video_loop(shared: &Shared, store: &Arc<Mutex<Store>>) {
    let (state, cvar) = &**shared;
    let mut decoder: Option<(Arc<Config>, crate::h264::Decoder)> = None;
    let mut generation = u64::MAX;
    // The decoding time of the last frame decoded, and where it ended.
    let mut cursor: Option<(i64, i64)> = None;
    // The latest presentation end decoded since the last restart.
    let mut decoded_until = i64::MIN;
    loop {
        let (sample, now) = {
            let mut s = lock(state);
            loop {
                if s.stop {
                    return;
                }
                let st = lock(store);
                sync_metadata(&mut s, &st);
                s.check_end();
                if s.seek_gen != generation {
                    generation = s.seek_gen;
                    cursor = None;
                    // A software decoder holds pictures back for
                    // reordering: start a fresh one at the new position.
                    #[cfg(not(target_os = "macos"))]
                    {
                        decoder = None;
                    }
                    decoded_until = i64::MIN;
                    s.frames.clear();
                    s.eof = false;
                    s.complete_until = i64::MIN;
                }
                let now = micros(s.time());
                if let Some(shown) = s.frames.range(..=now).next_back().map(|(k, _)| *k) {
                    s.frames.retain(|k, _| *k >= shown);
                }
                let mut pick = None;
                if let Some(b) = st.track(true) {
                    match cursor {
                        // Start at the sync frame before the position,
                        // once the position itself is buffered.
                        None => {
                            let slack = 50_000;
                            let here = b.samples.iter().any(|x| x.pts <= now + slack && x.pts + x.dur > now - slack);
                            if here && let Some(x) = b.samples.iter().rev().find(|x| x.sync && x.pts <= now + slack) {
                                pick = Some(x.clone());
                            }
                        }
                        Some((dts, end)) => {
                            let i = b.samples.partition_point(|x| x.dts <= dts);
                            match b.samples.get(i) {
                                Some(x) if x.dts - end <= GAP => {
                                    if s.frames.range(now..).count() < crate::AHEAD {
                                        pick = Some(x.clone());
                                    }
                                }
                                Some(_) => {}
                                None if st.ended && !s.eof => {
                                    // The pictures held for reordering.
                                    #[cfg(not(target_os = "macos"))]
                                    for p in decoder.as_mut().map(|(_, d)| d.flush()).unwrap_or_default() {
                                        s.frames.insert(p.pts, Arc::new(crate::Frame::new(p.buffer)));
                                        s.decoded += 1;
                                    }
                                    s.eof = true;
                                    s.complete_until = i64::MAX;
                                    s.run_clock();
                                }
                                None => {}
                            }
                        }
                    }
                }
                drop(st);
                if let Some(x) = pick {
                    break (x, now);
                }
                s = cvar.wait_timeout(s, Duration::from_millis(15)).unwrap_or_else(std::sync::PoisonError::into_inner).0;
            }
        };
        if decoder.as_ref().is_none_or(|(c, _)| !Arc::ptr_eq(c, &sample.config)) {
            let Config::Video { codec, width, height } = &*sample.config else { continue };
            if std::env::var_os("CHROMINOS_VIDEO_LOG").is_some() {
                let name = if matches!(codec, VideoCodec::Av1 { .. }) { "AV1" } else { "H.264" };
                eprintln!("[media] {name} decoder for {width}x{height}");
            }
            let made = match codec {
                VideoCodec::H264 { sps, pps, nal_length_size } => crate::h264::Decoder::new(sps, pps, *nal_length_size, 1_000_000),
                VideoCodec::Av1 { av1c } => crate::h264::Decoder::av1(av1c, *width, *height, 1_000_000),
            };
            match made {
                Ok(d) => decoder = Some((Arc::clone(&sample.config), d)),
                Err(e) => {
                    lock(state).error = Some(e);
                    cvar.notify_all();
                    return;
                }
            }
        }
        let picture = decoder
            .as_mut()
            .and_then(|(_, d)| d.decode(&sample.data, sample.dts, sample.pts, sample.dur, sample.pts + sample.dur > now).ok().flatten());
        let mut s = lock(state);
        if s.seek_gen != generation {
            continue;
        }
        if let Some(p) = picture {
            s.frames.insert(p.pts, Arc::new(crate::Frame::new(p.buffer)));
            s.decoded += 1;
        }
        cursor = Some((sample.dts, sample.dts + sample.dur));
        decoded_until = decoded_until.max(sample.pts + sample.dur);
        // B-frames reorder within a few pictures: the earliest of the
        // frames that follow without a gap bounds what is still to come.
        let st = lock(store);
        let upcoming = st.track(true).and_then(|b| {
            let i = b.samples.partition_point(|x| x.dts <= sample.dts);
            b.samples[i..].iter().take(32).take_while(|x| x.dts - (sample.dts + sample.dur) <= GAP * 4).map(|x| x.pts).min()
        });
        s.complete_until = upcoming.unwrap_or(decoded_until);
        // Nor is a picture the decoder still holds.
        #[cfg(not(target_os = "macos"))]
        if let Some(held) = decoder.as_ref().and_then(|(_, d)| d.earliest_held()) {
            s.complete_until = s.complete_until.min(held);
        }
        drop(st);
        s.run_clock();
        cvar.notify_all();
    }
}

/// Decodes the audio buffer's frames into the sound output's queue, as
/// [`crate::sound_loop`] does for a file's track.
pub(crate) fn sound_loop(shared: &Shared, store: &Arc<Mutex<Store>>, open: impl Fn() -> Result<crate::output::Output, String>) {
    use symphonia_core::audio::{Channels, SampleBuffer};
    use symphonia_core::codecs::{CODEC_TYPE_AAC, CodecParameters, Decoder as _, DecoderOptions};
    use symphonia_core::formats::Packet;
    let (state, cvar) = &**shared;
    let mut out: Option<(crate::output::Output, crate::audio::Resampler, (u32, usize))> = None;
    let mut decoder: Option<(Arc<Config>, symphonia_codec_aac::AacDecoder)> = None;
    let mut failed = false;
    let mut generation = u64::MAX;
    let mut cursor: Option<(i64, i64)> = None;
    loop {
        let (clock, gain, seek_gen, now) = {
            let mut s = lock(state);
            if s.stop {
                return;
            }
            s.check_end();
            (s.started.map(|t| (s.base, t)), if s.muted { 0.0 } else { s.volume }, s.seek_gen, s.time())
        };
        let format = lock(store).track(false).and_then(Buffer::config).and_then(|c| match &**c {
            Config::Audio { rate, channels, .. } => Some((*rate, *channels)),
            Config::Video { .. } => None,
        });
        if let Some(format) = format {
            if out.is_none() && !failed && clock.is_some() && gain > 0.0 {
                match open() {
                    Ok(o) => {
                        let r = crate::audio::Resampler::new(format.0, format.1, o.rate, o.channels);
                        out = Some((o, r, format));
                        generation = u64::MAX;
                    }
                    Err(e) => {
                        eprintln!("[media] {e}");
                        failed = true;
                    }
                }
            }
            if let Some((o, resampler, had)) = &mut out {
                if *had != format {
                    *resampler = crate::audio::Resampler::new(format.0, format.1, o.rate, o.channels);
                    *had = format;
                }
                let restart = seek_gen != generation;
                {
                    let mut q = lock(&o.queue);
                    (q.clock, q.gain) = (clock, gain);
                    if restart {
                        q.clear();
                    }
                }
                if restart {
                    generation = seek_gen;
                    cursor = None;
                    resampler.reset();
                    if let Some((_, d)) = &mut decoder {
                        d.reset();
                    }
                }
                loop {
                    let (empty, end) = {
                        let q = lock(&o.queue);
                        (q.samples.is_empty(), q.end())
                    };
                    if !empty && end >= now + crate::SOUND_AHEAD {
                        break;
                    }
                    let sample = {
                        let st = lock(store);
                        let Some(b) = st.track(false) else { break };
                        match cursor {
                            // One frame before the one holding the
                            // position: AAC overlaps its predecessor.
                            None => {
                                let i = b.samples.partition_point(|x| x.dts <= micros(now));
                                if i == 0 { None } else { b.samples.get(i.saturating_sub(2)).cloned() }
                            }
                            Some((dts, last_end)) => {
                                let i = b.samples.partition_point(|x| x.dts <= dts);
                                // Across a gap only once what is queued
                                // has played: the queue is one stretch.
                                b.samples.get(i).filter(|x| empty || x.dts - last_end <= 50_000).cloned()
                            }
                        }
                    };
                    let Some(sample) = sample else { break };
                    cursor = Some((sample.dts, sample.dts + sample.dur));
                    if decoder.as_ref().is_none_or(|(c, _)| !Arc::ptr_eq(c, &sample.config)) {
                        let Config::Audio { asc, rate, channels } = &*sample.config else { continue };
                        let mut params = CodecParameters::new();
                        params
                            .for_codec(CODEC_TYPE_AAC)
                            .with_sample_rate(*rate)
                            .with_channels(if *channels == 1 { Channels::FRONT_LEFT } else { Channels::FRONT_LEFT | Channels::FRONT_RIGHT })
                            .with_extra_data(asc.clone().into_boxed_slice());
                        match symphonia_codec_aac::AacDecoder::try_new(&params, &DecoderOptions::default()) {
                            Ok(d) => decoder = Some((Arc::clone(&sample.config), d)),
                            Err(e) => {
                                eprintln!("[media] AAC decoder: {e}");
                                failed = true;
                                break;
                            }
                        }
                    }
                    let Some((_, d)) = &mut decoder else { break };
                    let packet = Packet::new_from_slice(
                        0,
                        u64::try_from(sample.dts).unwrap_or(0),
                        u64::try_from(sample.dur).unwrap_or(0),
                        &sample.data,
                    );
                    let Ok(decoded) = d.decode(&packet) else { continue };
                    let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec());
                    buf.copy_interleaved_ref(decoded);
                    let mut q = lock(&o.queue);
                    if q.samples.is_empty() {
                        #[allow(clippy::cast_precision_loss)]
                        let start = sample.pts as f64 / 1e6;
                        q.start = start;
                        resampler.reset();
                    }
                    resampler.push(buf.samples(), &mut q.samples);
                }
            }
        }
        let s = lock(state);
        drop(cvar.wait_timeout(s, Duration::from_millis(20)));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = u32::try_from(body.len() + 8).unwrap().to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }

    fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
        let mut b = ((u32::from(version) << 24) | flags).to_be_bytes().to_vec();
        b.extend_from_slice(body);
        boxed(kind, &b)
    }

    /// An initialization segment for one AAC-LC 44.1 kHz stereo track.
    fn audio_init() -> Vec<u8> {
        let tkhd = full(b"tkhd", 0, 0, &[&[0u8; 8][..], &1u32.to_be_bytes(), &[0u8; 68]].concat());
        let mdhd = full(b"mdhd", 0, 0, &[&[0u8; 8][..], &44100u32.to_be_bytes(), &[0u8; 8]].concat());
        // ES_Descr { DecoderConfigDescr { DecSpecificInfo: 0x12 0x10 } }.
        let esds = full(b"esds", 0, 0, &[0x03, 22, 0, 1, 0, 0x04, 17, 0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x05, 2, 0x12, 0x10]);
        let mp4a = boxed(b"mp4a", &[&[0u8; 28][..], &esds].concat());
        let stsd = full(b"stsd", 0, 0, &[&1u32.to_be_bytes()[..], &mp4a].concat());
        let mdia = boxed(b"mdia", &[mdhd, boxed(b"minf", &boxed(b"stbl", &stsd))].concat());
        let trex = full(
            b"trex",
            0,
            0,
            &[1u32.to_be_bytes(), 1u32.to_be_bytes(), 1024u32.to_be_bytes(), 0u32.to_be_bytes(), 0u32.to_be_bytes()].concat(),
        );
        [boxed(b"ftyp", b"iso5\0\0\0\0"), boxed(b"moov", &[boxed(b"trak", &[tkhd, mdia].concat()), boxed(b"mvex", &trex)].concat())]
            .concat()
    }

    /// A media segment of `sizes.len()` frames starting at `time` (track
    /// units), each frame's bytes its index.
    fn segment(time: u64, sizes: &[u32]) -> Vec<u8> {
        let build = |data_offset: u32| {
            let tfhd = full(b"tfhd", 0, 0x02_0000, &1u32.to_be_bytes());
            let tfdt = full(b"tfdt", 1, 0, &time.to_be_bytes());
            let mut trun = u32::try_from(sizes.len()).unwrap().to_be_bytes().to_vec();
            trun.extend_from_slice(&data_offset.to_be_bytes());
            for s in sizes {
                trun.extend_from_slice(&s.to_be_bytes());
            }
            boxed(b"moof", &boxed(b"traf", &[tfhd, tfdt, full(b"trun", 0, 0x201, &trun)].concat()))
        };
        let moof = build(u32::try_from(build(0).len() + 8).unwrap());
        let data: Vec<u8> = sizes.iter().enumerate().flat_map(|(i, s)| vec![u8::try_from(i).unwrap(); *s as usize]).collect();
        [moof, boxed(b"mdat", &data)].concat()
    }

    /// The test clip's track of `kind` as an ISO BMFF stream: its
    /// initialization segment, then a media segment per `per` frames.
    pub(crate) fn fragmented(file: &str, kind: mp4::MediaType, per: usize) -> Vec<Vec<u8>> {
        let bytes = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets").join(file)).unwrap();
        let size = bytes.len() as u64;
        let mut reader = mp4::Mp4Reader::read_header(std::io::Cursor::new(bytes), size).unwrap();
        let (id, track) = reader.tracks().iter().find(|(_, t)| t.media_type().ok() == Some(kind)).map(|(id, t)| (*id, t)).unwrap();
        let timescale = track.timescale();
        // Presentation starts at the edit list's media time: a stream has
        // no edit list, so composition offsets take it (as packagers do).
        let edit = track
            .trak
            .edts
            .as_ref()
            .and_then(|e| e.elst.as_ref())
            .and_then(|l| l.entries.first())
            .map_or(0, |e| i32::try_from(e.media_time).unwrap_or(0));
        let edit = if kind == mp4::MediaType::H264 { edit } else { 0 };
        let entry = if kind == mp4::MediaType::H264 {
            let (sps, pps) = (track.sequence_parameter_set().unwrap().to_vec(), track.picture_parameter_set().unwrap().to_vec());
            let mut avcc = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe1];
            avcc.extend_from_slice(&u16::try_from(sps.len()).unwrap().to_be_bytes());
            avcc.extend_from_slice(&sps);
            avcc.push(1);
            avcc.extend_from_slice(&u16::try_from(pps.len()).unwrap().to_be_bytes());
            avcc.extend_from_slice(&pps);
            let mut e = vec![0u8; 78];
            e[7] = 1;
            e[24..26].copy_from_slice(&track.width().to_be_bytes());
            e[26..28].copy_from_slice(&track.height().to_be_bytes());
            e[75] = 24;
            e[76..78].copy_from_slice(&0xffffu16.to_be_bytes());
            boxed(b"avc1", &[e, boxed(b"avcC", &avcc)].concat())
        } else {
            let esds =
                full(b"esds", 0, 0, &[0x03, 22, 0, 1, 0, 0x04, 17, 0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x05, 2, 0x12, 0x10]);
            let mut e = vec![0u8; 28];
            e[7] = 1;
            e[17] = 2;
            e[19] = 16;
            e[24..26].copy_from_slice(&44100u16.to_be_bytes());
            boxed(b"mp4a", &[e, esds].concat())
        };
        let mut tk = vec![0u8; 80];
        tk[8..12].copy_from_slice(&1u32.to_be_bytes());
        tk[36] = 1; // the unity matrix
        tk[52] = 1;
        tk[68] = 0x40;
        if kind == mp4::MediaType::H264 {
            tk[72..74].copy_from_slice(&track.width().to_be_bytes());
            tk[76..78].copy_from_slice(&track.height().to_be_bytes());
        }
        let tkhd = full(b"tkhd", 0, 3, &tk);
        let mdhd = full(b"mdhd", 0, 0, &[&[0u8; 8][..], &timescale.to_be_bytes(), &[0u8, 0, 0, 0, 0x55, 0xc4, 0, 0]].concat());
        let hdlr = full(b"hdlr", 0, 0, &[&[0u8; 4][..], if kind == mp4::MediaType::H264 { b"vide" } else { b"soun" }, &[0u8; 13]].concat());
        let media_header = if kind == mp4::MediaType::H264 { full(b"vmhd", 0, 1, &[0u8; 8]) } else { full(b"smhd", 0, 0, &[0u8; 4]) };
        let dinf = boxed(b"dinf", &full(b"dref", 0, 0, &[&1u32.to_be_bytes()[..], &full(b"url ", 0, 1, &[])].concat()));
        let empty = |k: &[u8; 4], n: usize| full(k, 0, 0, &vec![0u8; n]);
        let stbl = boxed(
            b"stbl",
            &[
                full(b"stsd", 0, 0, &[&1u32.to_be_bytes()[..], &entry].concat()),
                empty(b"stts", 4),
                empty(b"stsc", 4),
                empty(b"stsz", 8),
                empty(b"stco", 4),
            ]
            .concat(),
        );
        let mdia = boxed(b"mdia", &[mdhd, hdlr, boxed(b"minf", &[media_header, dinf, stbl].concat())].concat());
        let mut mv = vec![0u8; 96];
        mv[8..12].copy_from_slice(&1000u32.to_be_bytes());
        mv[17] = 1; // rate 1.0
        mv[20] = 1; // volume 1.0
        mv[32] = 1;
        mv[48] = 1;
        mv[64] = 0x40;
        mv[92..96].copy_from_slice(&2u32.to_be_bytes());
        let trex = full(
            b"trex",
            0,
            0,
            &[1u32.to_be_bytes(), 1u32.to_be_bytes(), 0u32.to_be_bytes(), 0u32.to_be_bytes(), 0u32.to_be_bytes()].concat(),
        );
        let moov = boxed(b"moov", &[full(b"mvhd", 0, 0, &mv), boxed(b"trak", &[tkhd, mdia].concat()), boxed(b"mvex", &trex)].concat());
        let mut out = vec![[boxed(b"ftyp", b"iso5\0\0\0\x01iso5dash"), moov].concat()];
        let count = track.sample_count();
        let samples: Vec<mp4::Mp4Sample> = (1..=count).filter_map(|n| reader.read_sample(id, n).unwrap()).collect();
        for (n, group) in samples.chunks(per).enumerate() {
            let build = |data_offset: u32| {
                let mfhd = full(b"mfhd", 0, 0, &u32::try_from(n + 1).unwrap().to_be_bytes());
                let tfhd = full(b"tfhd", 0, 0x02_0000, &1u32.to_be_bytes());
                let tfdt = full(b"tfdt", 1, 0, &group[0].start_time.to_be_bytes());
                let mut trun = u32::try_from(group.len()).unwrap().to_be_bytes().to_vec();
                trun.extend_from_slice(&data_offset.to_be_bytes());
                for s in group {
                    trun.extend_from_slice(&s.duration.to_be_bytes());
                    trun.extend_from_slice(&u32::try_from(s.bytes.len()).unwrap().to_be_bytes());
                    trun.extend_from_slice(&(if s.is_sync { 0x0200_0000u32 } else { 0x0101_0000 }).to_be_bytes());
                    trun.extend_from_slice(&(s.rendering_offset - edit).to_be_bytes());
                }
                boxed(b"moof", &[mfhd, boxed(b"traf", &[tfhd, tfdt, full(b"trun", 1, 0xf01, &trun)].concat())].concat())
            };
            let moof = build(u32::try_from(build(0).len() + 8).unwrap());
            let data: Vec<u8> = group.iter().flat_map(|s| s.bytes.to_vec()).collect();
            out.push([moof, boxed(b"mdat", &data)].concat());
        }
        out
    }

    /// Writes the fragmented test clips the page tests append
    /// (`cargo test -p chrominos-media write_fragmented -- --ignored`).
    #[test]
    #[ignore = "regenerates test assets"]
    fn write_fragmented_assets() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets");
        std::fs::write(
            dir.join("frames-320x240-high.video.frag.mp4"),
            fragmented("frames-320x240-high-aac.mp4", mp4::MediaType::H264, 15).concat(),
        )
        .unwrap();
        std::fs::write(
            dir.join("frames-320x240-high.audio.frag.mp4"),
            fragmented("frames-320x240-high-aac.mp4", mp4::MediaType::AAC, 20).concat(),
        )
        .unwrap();
    }

    #[test]
    fn appended_segments_become_frames_and_ranges() {
        let mut b = Buffer::default();
        // In pieces, as a stream arrives.
        let init = audio_init();
        b.append(&init[..20], 0, 0).unwrap();
        assert!(b.config().is_none());
        b.append(&init[20..], 0, 0).unwrap();
        assert_eq!(**b.config().unwrap(), Config::Audio { asc: vec![0x12, 0x10], rate: 44100, channels: 2 });
        let seg = segment(0, &[3, 5, 4]);
        b.append(&seg[..seg.len() - 2], 0, 0).unwrap();
        assert!(b.samples.is_empty(), "the mdat is not all here");
        b.append(&seg[seg.len() - 2..], 0, 0).unwrap();
        assert_eq!(
            b.samples.iter().map(|s| (s.dts, s.data.to_vec())).collect::<Vec<_>>(),
            [(0, vec![0; 3]), (23220, vec![1; 5]), (46440, vec![2; 4])]
        );
        assert!(b.samples.iter().all(|s| s.sync && s.dur == 23220));
        // A later segment leaves a gap; `timestampOffset` shifts times.
        b.append(&segment(44100 * 2, &[1, 1]), 500_000, 0).unwrap();
        let r = b.ranges();
        assert_eq!(r.len(), 2);
        assert!((r[0].0, (r[0].1 - 0.06966).abs() < 1e-5) == (0.0, true), "{r:?}");
        assert!((r[1].0 - 2.5).abs() < 1e-6 && (r[1].1 - 2.54644).abs() < 1e-5, "{r:?}");
        // The same times again replace the frames there.
        b.append(&segment(0, &[7, 7, 7]), 0, 0).unwrap();
        assert_eq!(b.samples.len(), 5);
        assert_eq!(b.samples[0].data.len(), 7);
        b.remove(0, 1_000_000);
        assert_eq!(b.ranges().len(), 1);
        assert_eq!(b.bytes, 2);
        assert!(b.append(&boxed(b"moof", &[]), 0, 0).is_ok());
    }

    /// Coded frame eviction (MSE §3.5.13) under Chrome's audio limit:
    /// frames played go first, then those furthest ahead; a buffer that
    /// cannot make room refuses the append (`QuotaExceededError`).
    #[test]
    fn appends_past_the_limit_evict_played_frames_then_the_furthest_ahead() {
        let mut b = Buffer::default();
        b.append(&audio_init(), 0, 0).unwrap();
        // 1 MiB a second of sound: a second is 43 frames of 1024 samples.
        let frame = 1 << 20 >> 5;
        let second = |s: u64| segment(44100 * s, &[frame; 43]);
        let mut now = 0;
        for s in 0..30 {
            let seg = second(s);
            assert!(b.evict(seg.len(), now), "second {s}");
            b.append(&seg, 0, now).unwrap();
            assert!(b.bytes() <= AUDIO_LIMIT, "second {s}: {}", b.bytes());
            // Playback keeps up: four seconds behind the appends.
            now = i64::try_from(s.saturating_sub(4)).unwrap() * 1_000_000;
        }
        let r = b.ranges();
        assert_eq!(r.len(), 1, "{r:?}");
        assert!(r[0].0 > 10.0 && r[0].0 < 26.0 && (r[0].1 - 30.0).abs() < 0.1, "what was played went: {r:?}");
        // Paused at the start of what is held: what lies furthest ahead
        // goes, never what plays now.
        let start = (r[0].0 * 1e6) as i64;
        let seg = second(100);
        assert!(b.evict(seg.len() * 4, start + 10));
        let r2 = b.ranges();
        assert!((r2[0].0 - r[0].0).abs() < 1e-6 && r2[0].1 < r[0].1, "{r:?} → {r2:?}");
        // More than the limit can never fit.
        assert!(!b.evict(AUDIO_LIMIT + 1, start + 10));
        assert!(b.samples.iter().any(|x| x.pts <= start + 10 && x.pts + x.dur > start + 10), "the playing frame stays");
    }
}
