//! H.264 decoding in software (Cisco's OpenH264, built from source) where
//! there is no platform decoder: Linux and Windows.
//!
//! OpenH264 returns pictures in presentation order but does not carry
//! times through, so each picture takes the earliest presentation time of
//! the samples given and not yet returned.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use openh264::OpenH264API;
use openh264::decoder::{DecodedYUV, Decoder as H264, DecoderConfig, Flush};
use openh264::formats::YUVSource;

/// A decoded picture: opaque RGBA rows.
pub(crate) struct Rgba {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// A picture and its presentation time, in track units.
pub(crate) struct Picture {
    pub pts: i64,
    pub buffer: Rgba,
}

pub(crate) struct Decoder {
    h264: H264,
    nal_length_size: usize,
    /// The parameter sets, in Annex B form, to start again from.
    headers: Vec<u8>,
    /// Presentation times of the samples given whose pictures are still due.
    pending: BinaryHeap<Reverse<i64>>,
}

impl Decoder {
    /// A decoder for the stream with these parameter sets and this length
    /// prefix size (from the MP4's `avcC`).
    pub fn new(sps: &[u8], pps: &[u8], nal_length_size: usize, _timescale: u32) -> Result<Self, String> {
        let mut headers = Vec::new();
        for nal in [sps, pps] {
            headers.extend_from_slice(&[0, 0, 0, 1]);
            headers.extend_from_slice(nal);
        }
        let mut d = Self { h264: open()?, nal_length_size, headers, pending: BinaryHeap::new() };
        d.reset()?;
        Ok(d)
    }

    /// AV1 has no software decoder here ([`crate::av1_supported`] is
    /// false, so sites do not offer it).
    pub fn av1(_av1c: &[u8], _width: u32, _height: u32, _timescale: u32) -> Result<Self, String> {
        Err("no AV1 decoder on this platform".into())
    }

    /// Forgets the pictures in flight (a seek starts again at a sync
    /// sample).
    pub fn reset(&mut self) -> Result<(), String> {
        self.h264 = open()?;
        self.pending.clear();
        self.h264.decode(&self.headers).map_err(|e| format!("H.264 parameter sets: {e}"))?;
        Ok(())
    }

    /// Decodes one sample (length-prefixed NAL units) shown at `pts`.
    /// Returns the picture it completes, if any (pictures come out in
    /// presentation order, a few samples late where there are B-frames).
    pub fn decode(&mut self, data: &[u8], _dts: i64, pts: i64, _duration: i64, _show: bool) -> Result<Option<Picture>, String> {
        let annex_b = to_annex_b(data, self.nal_length_size).ok_or("damaged H.264 sample")?;
        self.pending.push(Reverse(pts));
        let yuv = self.h264.decode(&annex_b).map_err(|e| format!("H.264: {e}"))?;
        Ok(yuv.map(|y| rgba(&y)).and_then(|buffer| Some(Picture { pts: self.pending.pop()?.0, buffer })))
    }

    /// The presentation time of the earliest picture given and not yet
    /// returned: no picture before it is complete.
    pub fn earliest_held(&self) -> Option<i64> {
        self.pending.peek().map(|r| r.0)
    }

    /// The pictures still held for reordering, at the end of the stream.
    pub fn flush(&mut self) -> Vec<Picture> {
        let frames: Vec<Rgba> = self.h264.flush_remaining().map(|f| f.iter().map(rgba).collect()).unwrap_or_default();
        frames.into_iter().filter_map(|buffer| Some(Picture { pts: self.pending.pop()?.0, buffer })).collect()
    }
}

fn open() -> Result<H264, String> {
    // Pictures are returned as they are completed, in presentation order;
    // flushing after every sample would give them out of order.
    let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
    H264::with_api_config(OpenH264API::from_source(), config).map_err(|e| format!("no H.264 decoder: {e}"))
}

/// Replaces each NAL unit's length prefix with a start code.
fn to_annex_b(data: &[u8], nal_length_size: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len() + 16);
    let mut rest = data;
    while !rest.is_empty() {
        let (len, tail) = (rest.get(..nal_length_size)?, rest.get(nal_length_size..)?);
        let n = len.iter().fold(0usize, |n, b| n << 8 | usize::from(*b));
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(tail.get(..n)?);
        rest = &tail[n..];
    }
    Some(out)
}

fn rgba(yuv: &DecodedYUV<'_>) -> Rgba {
    let (w, h) = yuv.dimensions();
    let mut data = vec![0; w * h * 4];
    yuv.write_rgba8(&mut data);
    Rgba { width: u32::try_from(w).unwrap_or(0), height: u32::try_from(h).unwrap_or(0), data }
}

#[cfg(test)]
mod tests {
    use super::to_annex_b;

    #[test]
    fn length_prefixes_become_start_codes() {
        assert_eq!(to_annex_b(&[0, 0, 0, 2, 9, 8, 0, 0, 0, 1, 7], 4), Some(vec![0, 0, 0, 1, 9, 8, 0, 0, 0, 1, 7]));
        assert_eq!(to_annex_b(&[0, 3, 1, 2], 2), None, "a NAL unit past the sample's end");
    }
}
