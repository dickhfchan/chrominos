//! MP4 demuxing (ISO/IEC 14496-12 and -15): the first H.264 video track's
//! parameter sets and samples, through the `mp4` crate.

use crate::file::{File, Reader};

/// One coded picture, in decoding order.
#[derive(Clone, Debug)]
pub(crate) struct Sample {
    /// Decoding time, in track timescale units.
    pub dts: i64,
    /// Presentation time (decoding time plus the composition offset,
    /// minus the edit list's start), in track timescale units.
    pub pts: i64,
    /// Duration, in track timescale units.
    pub duration: i64,
    /// Whether decoding can start here (a sync sample: an IDR picture).
    pub sync: bool,
}

/// A row of a track's sample table (ISO/IEC 14496-12 §8.6, §8.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    /// Where the sample's data is in the file.
    pub offset: u64,
    pub size: u32,
    /// Decoding time.
    pub dts: i64,
    pub duration: i64,
    /// Composition offset.
    pub shift: i64,
    pub sync: bool,
}

/// The most samples a track may have: a day of 46 a second. Runs in the
/// tables name billions in a few bytes, so a damaged file could otherwise
/// take all memory.
const MAX_SAMPLES: usize = 4_000_000;

/// The track's samples from its `moov` tables, without reading their data.
fn entries(track: &mp4::Mp4Track) -> Vec<Entry> {
    let t = &track.trak.mdia.minf.stbl;
    let chunks: Vec<u64> = match (&t.stco, &t.co64) {
        (Some(b), _) => b.entries.iter().map(|&o| u64::from(o)).collect(),
        (None, Some(b)) => b.entries.clone(),
        (None, None) => Vec::new(),
    };
    let size = |i: usize| if t.stsz.sample_size > 0 { Some(t.stsz.sample_size) } else { t.stsz.sample_sizes.get(i).copied() };
    let count = (t.stsz.sample_count as usize).min(MAX_SAMPLES);
    let mut times = t.stts.entries.iter().flat_map(|e| std::iter::repeat_n(i64::from(e.sample_delta), e.sample_count as usize));
    let mut shifts = t.ctts.iter().flat_map(|c| &c.entries).flat_map(|e| std::iter::repeat_n(i64::from(e.sample_offset), e.sample_count as usize));
    let (mut out, mut dts, mut run) = (Vec::new(), 0i64, 0usize);
    'chunks: for (c, &chunk) in chunks.iter().enumerate() {
        // `stsc` runs: each holds from its first chunk (1-based) to the next run's.
        while t.stsc.entries.get(run + 1).is_some_and(|e| e.first_chunk as usize <= c + 1) {
            run += 1;
        }
        let Some(per_chunk) = t.stsc.entries.get(run).map(|e| e.samples_per_chunk) else { break };
        let mut offset = chunk;
        for _ in 0..per_chunk {
            let i = out.len();
            let (true, Some(size), Some(duration)) = (i < count, size(i), times.next()) else { break 'chunks };
            let sync = t.stss.as_ref().is_none_or(|s| u32::try_from(i + 1).is_ok_and(|n| s.entries.binary_search(&n).is_ok()));
            out.push(Entry { offset, size, dts, duration, shift: shifts.next().unwrap_or(0), sync });
            offset = offset.saturating_add(u64::from(size));
            dts = dts.saturating_add(duration);
        }
    }
    out
}

/// A sample's place in the file and in time (seconds).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Span {
    pub offset: u64,
    pub end: u64,
    pub from: f64,
    pub to: f64,
}

/// `HTMLMediaElement.buffered` of a file of which `parts` are here, from
/// the spans of one of its tracks.
pub(crate) fn buffered(spans: &[Span], parts: &[(u64, u64)], duration: f64) -> Vec<(f64, f64)> {
    let here = |s: &Span| {
        let i = parts.partition_point(|p| p.0 <= s.offset);
        i > 0 && parts[i - 1].1 >= s.end
    };
    // Runs of samples in decoding order; B-frames overlap within one.
    let mut runs: Vec<(f64, f64)> = Vec::new();
    let (mut open, mut all) = (false, true);
    for s in spans {
        let held = here(s);
        all &= held;
        match runs.last_mut().filter(|_| open && held) {
            Some(r) => *r = (r.0.min(s.from), r.1.max(s.to)),
            None if held => runs.push((s.from, s.to)),
            None => {}
        }
        open = held;
    }
    if all {
        return vec![(0.0, duration)];
    }
    runs.iter().map(|r| (r.0.max(0.0), r.1.min(duration))).filter(|r| r.1 > r.0).collect()
}

/// A track's samples and how to read them.
pub(crate) struct Samples {
    file: File,
    pub entries: Vec<Entry>,
    /// A fragmented file's data goes through the `mp4` crate.
    fragmented: Option<(mp4::Mp4Reader<Reader>, u32)>,
}

impl Samples {
    /// Track `id`'s samples. A fragmented file has no table of them: each
    /// is read once for its times.
    pub fn new(file: &File, mut reader: mp4::Mp4Reader<Reader>, id: u32) -> Result<Self, String> {
        let track = &reader.tracks()[&id];
        if !reader.is_fragmented() {
            return Ok(Self { file: file.clone(), entries: entries(track), fragmented: None });
        }
        let mut entries = Vec::new();
        for n in 1..=track.sample_count() {
            let Some(s) = reader.read_sample(id, n).map_err(|e| format!("sample {n}: {e}"))? else { break };
            entries.push(Entry {
                offset: 0,
                size: 0,
                dts: i64::try_from(s.start_time).unwrap_or(i64::MAX),
                duration: i64::from(s.duration),
                shift: i64::from(s.rendering_offset),
                sync: s.is_sync,
            });
        }
        Ok(Self { file: file.clone(), entries, fragmented: Some((reader, id)) })
    }

    /// The coded bytes of sample `index`, waiting for them.
    pub fn data(&mut self, index: usize) -> Option<Vec<u8>> {
        if let Some((reader, id)) = &mut self.fragmented {
            return reader.read_sample(*id, u32::try_from(index + 1).ok()?).ok().flatten().map(|s| s.bytes.to_vec());
        }
        let e = self.entries.get(index)?;
        self.file.bytes(e.offset, e.size).ok()
    }

    /// Asks for sample `index` without waiting; whether it is here.
    pub fn request(&self, index: usize) -> bool {
        self.fragmented.is_some() || self.entries.get(index).is_none_or(|e| self.file.request(e.offset, e.size))
    }
}

/// An H.264 video track ready to decode.
pub(crate) struct Track {
    data: Samples,
    /// Units per second of the sample times.
    pub timescale: u32,
    /// Display size in pixels.
    pub width: u32,
    /// Display size in pixels.
    pub height: u32,
    /// Presentation duration, in seconds.
    pub duration: f64,
    /// The sequence and picture parameter sets (without start codes).
    pub sps: Vec<u8>,
    /// See `sps`.
    pub pps: Vec<u8>,
    /// Bytes in each NAL unit's length prefix (`avcC`'s
    /// `lengthSizeMinusOne + 1`).
    pub nal_length_size: usize,
    /// The samples, in decoding order.
    pub samples: Vec<Sample>,
}

impl Track {
    /// Parses `file` as an MP4 file and picks its first H.264 video track
    /// (`None` without one).
    pub fn open(file: &File) -> Result<Option<Self>, String> {
        let size = file.size()?;
        let reader = mp4::Mp4Reader::read_header(file.reader(), size).map_err(|e| format!("not an MP4 file: {e}"))?;
        let Some((id, track)) =
            reader.tracks().iter().find(|(_, t)| t.media_type().ok() == Some(mp4::MediaType::H264)).map(|(id, t)| (*id, t))
        else {
            // A picture track in a codec not decoded from files: say so
            // once, as the page shows no picture and nothing else tells why.
            for t in reader.tracks().values() {
                if t.trak.mdia.hdlr.handler_type.to_string() == "vide" {
                    let codec = t.box_type().map_or_else(|_| "not avc1, hev1 or vp09".to_owned(), |b| b.to_string());
                    eprintln!("[media] no picture: the video track's codec is {codec}, and only H.264 (avc1) plays from a file");
                }
            }
            return Ok(None);
        };
        let sps = track.sequence_parameter_set().map_err(|e| format!("no SPS: {e}"))?.to_vec();
        let pps = track.picture_parameter_set().map_err(|e| format!("no PPS: {e}"))?.to_vec();
        let nal_length_size = track.trak.mdia.minf.stbl.stsd.avc1.as_ref().map_or(4, |a| usize::from(a.avcc.length_size_minus_one & 3) + 1);
        let timescale = track.timescale().max(1);
        // The edit list's first non-empty edit says which media time is
        // shown at time zero (encoders shift B-frame streams this way).
        let start = track
            .trak
            .edts
            .as_ref()
            .and_then(|e| e.elst.as_ref())
            .and_then(|l| l.entries.iter().find(|e| e.media_time != u64::from(u32::MAX) && e.media_time != u64::MAX))
            .map_or(0, |e| i64::try_from(e.media_time).unwrap_or(0));
        let (width, height) = (u32::from(track.width()), u32::from(track.height()));
        let data = Samples::new(file, reader, id)?;
        let samples: Vec<Sample> =
            data.entries.iter().map(|e| Sample { dts: e.dts, pts: e.dts + e.shift - start, duration: e.duration, sync: e.sync }).collect();
        if samples.is_empty() {
            return Err("the video track has no samples".into());
        }
        let end = samples.iter().map(|s| s.pts + s.duration).max().unwrap_or(0);
        #[allow(clippy::cast_precision_loss)]
        let duration = end.max(0) as f64 / f64::from(timescale);
        Ok(Some(Self { data, timescale, width, height, duration, sps, pps, nal_length_size, samples }))
    }

    /// The coded bytes of sample `index` (0-based, decoding order): NAL
    /// units with length prefixes, as stored.
    pub fn data(&mut self, index: usize) -> Option<Vec<u8>> {
        self.data.data(index)
    }

    /// Where each sample's data is and when it shows, for `buffered`.
    pub fn spans(&self) -> Vec<Span> {
        let fragmented = self.data.fragmented.is_some();
        let spans = self.data.entries.iter().zip(&self.samples).filter(|_| !fragmented);
        spans.map(|(e, s)| Span { offset: e.offset, end: e.offset.saturating_add(u64::from(e.size)), from: self.seconds(s.pts), to: self.seconds(s.pts + s.duration) }).collect()
    }

    /// Seconds for a time in track units.
    pub fn seconds(&self, t: i64) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let s = t as f64 / f64::from(self.timescale);
        s
    }

    /// The sync sample to start decoding from to show time `t` (seconds):
    /// the last one presented at or before `t`.
    pub fn sync_before(&self, t: f64) -> usize {
        let mut best = 0;
        for (i, s) in self.samples.iter().enumerate() {
            if s.sync && self.seconds(s.pts) <= t + 1e-6 {
                best = i;
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table read from `moov` is what reading every sample gives.
    #[test]
    fn the_sample_table_matches_the_samples() {
        let mut checked = 0;
        for name in ["frames-320x240-high.mp4", "frames-320x240-high-aac.mp4", "tone-aac.m4a"] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets").join(name);
            let bytes = std::fs::read(path).unwrap();
            let file = File::whole(bytes.clone());
            let mut r = mp4::Mp4Reader::read_header(file.reader(), bytes.len() as u64).unwrap();
            let ids: Vec<u32> = r.tracks().keys().copied().collect();
            for id in ids {
                let table = entries(&r.tracks()[&id]);
                assert_eq!(table.len(), r.sample_count(id).unwrap() as usize, "{name}");
                for (e, n) in table.iter().zip(1..) {
                    let s = r.read_sample(id, n).unwrap().unwrap();
                    let got = (e.dts, e.duration, e.shift, e.sync);
                    assert_eq!(got, (s.start_time as i64, i64::from(s.duration), i64::from(s.rendering_offset), s.is_sync), "{name} {n}");
                    assert_eq!(file.bytes(e.offset, e.size).unwrap(), s.bytes, "{name} {n}");
                    checked += 1;
                }
            }
        }
        assert!(checked > 100);
    }

    /// Tables that claim billions of samples in a few bytes are cut off.
    #[test]
    fn a_damaged_table_does_not_take_all_memory() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets/tone-aac.m4a");
        let bytes = std::fs::read(path).unwrap();
        let size = bytes.len() as u64;
        let r = mp4::Mp4Reader::read_header(File::whole(bytes).reader(), size).unwrap();
        let mut trak = r.tracks().values().next().unwrap().trak.clone();
        let t = &mut trak.mdia.minf.stbl;
        (t.stsz.sample_size, t.stsz.sample_count) = (1, u32::MAX);
        t.stts.entries.truncate(1);
        t.stts.entries[0].sample_count = u32::MAX;
        t.stsc.entries.truncate(1);
        t.stsc.entries[0].samples_per_chunk = u32::MAX;
        let track = mp4::Mp4Track { trak, trafs: Vec::new(), default_sample_duration: 0 };
        assert_eq!(entries(&track).len(), MAX_SAMPLES);
    }

    #[test]
    fn buffered_is_what_the_parts_hold() {
        let span = |i: u32| Span { offset: u64::from(i) * 10, end: u64::from(i) * 10 + 10, from: f64::from(i), to: f64::from(i + 1) };
        let spans: Vec<Span> = (0..10).map(span).collect();
        assert_eq!(buffered(&spans, &[(0, 100)], 10.5), [(0.0, 10.5)]);
        assert_eq!(buffered(&spans, &[(0, 35), (60, 80)], 10.5), [(0.0, 3.0), (6.0, 8.0)]);
        assert_eq!(buffered(&spans, &[], 10.5), []);
    }
}
