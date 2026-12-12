//! MP4 demuxing (ISO/IEC 14496-12 and -15): the first H.264 video track's
//! parameter sets and samples, through the `mp4` crate.

use std::io::Cursor;

/// One coded picture, in decoding order.
#[derive(Clone, Debug)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // Only VideoToolbox decodes.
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

/// An H.264 video track ready to decode.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // Only VideoToolbox decodes.
pub(crate) struct Track {
    reader: mp4::Mp4Reader<Cursor<Vec<u8>>>,
    id: u32,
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

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Track {
    /// Parses `bytes` as an MP4 file and picks its first H.264 video track
    /// (`None` without one).
    pub fn open(bytes: Vec<u8>) -> Result<Option<Self>, String> {
        let size = bytes.len() as u64;
        let mut reader = mp4::Mp4Reader::read_header(Cursor::new(bytes), size).map_err(|e| format!("not an MP4 file: {e}"))?;
        let Some((id, track)) = reader.tracks().iter().find(|(_, t)| t.media_type().ok() == Some(mp4::MediaType::H264)).map(|(id, t)| (*id, t)) else {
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
        let count = track.sample_count();
        let (width, height) = (u32::from(track.width()), u32::from(track.height()));
        let mut samples = Vec::with_capacity(count as usize);
        // The sample table without the sample data: read each sample's
        // header once, keeping only its timing.
        for n in 1..=count {
            let Some(s) = reader.read_sample(id, n).map_err(|e| format!("sample {n}: {e}"))? else { break };
            let dts = i64::try_from(s.start_time).unwrap_or(i64::MAX);
            samples.push(Sample { dts, pts: dts + i64::from(s.rendering_offset) - start, duration: i64::from(s.duration), sync: s.is_sync });
        }
        if samples.is_empty() {
            return Err("the video track has no samples".into());
        }
        let end = samples.iter().map(|s| s.pts + s.duration).max().unwrap_or(0);
        #[allow(clippy::cast_precision_loss)]
        let duration = end.max(0) as f64 / f64::from(timescale);
        Ok(Some(Self {
            reader,
            id,
            timescale,
            width,
            height,
            duration,
            sps,
            pps,
            nal_length_size,
            samples,
        }))
    }

    /// The coded bytes of sample `index` (0-based, decoding order): NAL
    /// units with length prefixes, as stored.
    pub fn data(&mut self, index: usize) -> Option<Vec<u8>> {
        let n = u32::try_from(index + 1).ok()?;
        self.reader.read_sample(self.id, n).ok().flatten().map(|s| s.bytes.to_vec())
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
