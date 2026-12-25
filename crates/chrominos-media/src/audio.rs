//! Sound (SRS FR-MEDIA-3): an MP4 file's AAC track, demuxed with the
//! `mp4` crate (which gives the edit list that trims the encoder's
//! priming), decoded by symphonia's pure-Rust AAC decoder, resampled to
//! the output device's rate and played through cpal.
//!
//! The picture's clock is the master: the output queue holds decoded
//! sound stamped with its media time, and the device callback plays what
//! belongs at the clock's time, dropping or padding with silence when the
//! two drift more than [`DRIFT`] apart (after a seek, a stall or a pause).

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::source::{Buffer, Reader};
use std::time::Instant;
use symphonia_core::audio::{Channels, SampleBuffer};
use symphonia_core::codecs::{CODEC_TYPE_AAC, CodecParameters, Decoder as _, DecoderOptions};
use symphonia_core::formats::Packet;

/// How far the sound may run from the clock before it is moved back in
/// line (seconds).
pub(crate) const DRIFT: f64 = 0.03;

/// An AAC track ready to decode.
pub(crate) struct AudioTrack {
    reader: mp4::Mp4Reader<Reader>,
    buffer: Arc<Buffer>,
    id: u32,
    decoder: symphonia_codec_aac::AacDecoder,
    /// Samples per second, as decoded.
    pub rate: u32,
    /// Channels, as decoded.
    pub channels: usize,
    timescale: u32,
    /// The media time shown at time zero (the encoder's priming), in
    /// track units.
    start: i64,
    /// Each packet's decoding time and duration, in track units.
    packets: Vec<(i64, i64)>,
    /// Presentation duration, in seconds.
    pub duration: f64,
}

impl AudioTrack {
    /// The file's first AAC track, or `None` without one.
    #[cfg(test)]
    pub fn open(bytes: Vec<u8>) -> Result<Option<Self>, String> {
        Self::open_in(&Buffer::whole(bytes))
    }

    /// [`AudioTrack::open`] for a file that may still be arriving: it
    /// opens once its header (`moov`) is here.
    pub fn open_in(buffer: &Arc<Buffer>) -> Result<Option<Self>, String> {
        let strict = Arc::new(AtomicBool::new(true));
        let reader =
            mp4::Mp4Reader::read_header(Reader::new(buffer, &strict), buffer.len()).map_err(|e| format!("not an MP4 file: {e}"))?;
        // As for the video track: the walk keeps the packets' times only.
        strict.store(false, Ordering::Relaxed);
        let track = Self::read(reader, buffer);
        strict.store(true, Ordering::Relaxed);
        track
    }

    /// Whether a packet [`AudioTrack::decode`] could not read may be one
    /// that has not arrived yet.
    pub fn pending(&self) -> bool {
        !self.buffer.complete()
    }

    fn read(mut reader: mp4::Mp4Reader<Reader>, buffer: &Arc<Buffer>) -> Result<Option<Self>, String> {
        let movie_timescale = reader.timescale().max(1);
        let Some((id, track)) =
            reader.tracks().iter().find(|(_, t)| t.media_type().ok() == Some(mp4::MediaType::AAC)).map(|(id, t)| (*id, t))
        else {
            return Ok(None);
        };
        let esds = track.trak.mdia.minf.stbl.stsd.mp4a.as_ref().and_then(|a| a.esds.as_ref()).ok_or("no AAC configuration")?;
        let d = &esds.es_desc.dec_config.dec_specific;
        let (profile, freq_index, chan_conf) = (d.profile, d.freq_index, d.chan_conf);
        // HE-AAC (object types 5, SBR, and 29, SBR with parametric
        // stereo; ISO/IEC 14496-3 §1.6.5) is AAC-LC at half the sample
        // rate plus data that rebuilds the upper half of the spectrum, put
        // where an AAC-LC decoder skips it. The AAC-LC part is decoded:
        // the sound plays, without its highest frequencies (and in mono
        // for parametric stereo). The sample rate and channels read above
        // are those of the AAC-LC part.
        if !matches!(profile, 2 | 5 | 29) {
            return Err(format!("unsupported AAC profile {profile}"));
        }
        let profile = 2;
        let rate = mp4::SampleFreqIndex::try_from(freq_index).map_err(|e| format!("AAC sample rate: {e}"))?.freq();
        let channels = usize::from(chan_conf.clamp(1, 2));
        // The AudioSpecificConfig (ISO/IEC 14496-3 §1.6.2.1), rebuilt from
        // the fields the `mp4` crate parsed.
        let asc = [(profile << 3) | (freq_index >> 1), ((freq_index & 1) << 7) | (chan_conf << 3)];
        let mut params = CodecParameters::new();
        params
            .for_codec(CODEC_TYPE_AAC)
            .with_sample_rate(rate)
            .with_channels(if channels == 1 { Channels::FRONT_LEFT } else { Channels::FRONT_LEFT | Channels::FRONT_RIGHT })
            .with_extra_data(Box::new(asc));
        let decoder =
            symphonia_codec_aac::AacDecoder::try_new(&params, &DecoderOptions::default()).map_err(|e| format!("AAC decoder: {e}"))?;
        let timescale = track.timescale().max(1);
        let edit = track
            .trak
            .edts
            .as_ref()
            .and_then(|e| e.elst.as_ref())
            .and_then(|l| l.entries.iter().find(|e| e.media_time != u64::from(u32::MAX) && e.media_time != u64::MAX))
            .map(|e| (e.media_time, e.segment_duration));
        let start = edit.map_or(0, |(t, _)| i64::try_from(t).unwrap_or(0));
        let mut packets = Vec::new();
        for n in 1..=track.sample_count() {
            let Some(s) = reader.read_sample(id, n).map_err(|e| format!("audio sample {n}: {e}"))? else { break };
            packets.push((i64::try_from(s.start_time).unwrap_or(i64::MAX), i64::from(s.duration)));
        }
        let end = packets.last().map_or(0, |(t, d)| t + d);
        #[allow(clippy::cast_precision_loss)]
        let duration = match edit {
            // The edit's length (in movie units) leaves out the encoder's
            // padding after the last sample.
            Some((_, length)) if length > 0 => length as f64 / f64::from(movie_timescale),
            _ => (end - start).max(0) as f64 / f64::from(timescale),
        };
        Ok(Some(Self { reader, buffer: Arc::clone(buffer), id, decoder, rate, channels, timescale, start, packets, duration }))
    }

    /// Seconds for a time in track units, relative to the edit's start.
    fn seconds(&self, t: i64) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let s = (t - self.start) as f64 / f64::from(self.timescale);
        s
    }

    /// The packet to start decoding from to play time `t`: one before the
    /// packet holding `t`, as an AAC frame needs its predecessor's overlap
    /// to decode cleanly.
    pub fn packet_before(&self, t: f64) -> usize {
        let holding = self.packets.iter().rposition(|&(dts, _)| self.seconds(dts) <= t + 1e-9).unwrap_or(0);
        holding.saturating_sub(1)
    }

    /// Number of packets.
    pub fn len(&self) -> usize {
        self.packets.len()
    }

    /// Forgets the decoder's state, before decoding from a new position.
    pub fn reset(&mut self) {
        self.decoder.reset();
    }

    /// Decodes packet `index`: its presentation time (seconds) and its
    /// samples, interleaved. `None` when the packet is damaged.
    pub fn decode(&mut self, index: usize) -> Option<(f64, Vec<f32>)> {
        let (dts, duration) = *self.packets.get(index)?;
        let n = u32::try_from(index + 1).ok()?;
        let sample = self.reader.read_sample(self.id, n).ok().flatten()?;
        let packet = Packet::new_from_slice(self.id, u64::try_from(dts).unwrap_or(0), u64::try_from(duration).unwrap_or(0), &sample.bytes);
        let decoded = self.decoder.decode(&packet).ok()?;
        let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec());
        buf.copy_interleaved_ref(decoded);
        Some((self.seconds(dts), buf.samples().to_vec()))
    }
}

/// Converts interleaved sound from one rate and channel count to another,
/// by linear interpolation, keeping its position across packets.
pub(crate) struct Resampler {
    from_rate: u32,
    from_channels: usize,
    to_rate: u32,
    to_channels: usize,
    /// Position of the next output frame, in input frames, from the start
    /// of `last` (the final input frame of the previous packet).
    pos: f64,
    last: Option<Vec<f32>>,
}

impl Resampler {
    pub fn new(from_rate: u32, from_channels: usize, to_rate: u32, to_channels: usize) -> Self {
        Self { from_rate, from_channels: from_channels.max(1), to_rate, to_channels: to_channels.max(1), pos: 0.0, last: None }
    }

    /// Starts over (after a seek).
    pub fn reset(&mut self) {
        self.pos = 0.0;
        self.last = None;
    }

    /// One input frame mapped to the output's channels: mono to every
    /// channel, stereo to the first two, more channels' first two kept.
    fn map(&self, frame: &[f32]) -> Vec<f32> {
        (0..self.to_channels)
            .map(|c| {
                if c >= 2 {
                    0.0
                } else if self.from_channels == 1 {
                    frame[0]
                } else {
                    frame[c]
                }
            })
            .collect()
    }

    /// Converts one packet, appending to `out`.
    pub fn push(&mut self, input: &[f32], out: &mut VecDeque<f32>) {
        let frames: Vec<Vec<f32>> = input.chunks_exact(self.from_channels).map(|f| self.map(f)).collect();
        if frames.is_empty() {
            return;
        }
        // Input frame k of this packet is frame k + 1 of `all` when the
        // previous packet's last frame leads it.
        let lead = usize::from(self.last.is_some());
        let at = |k: usize| -> &[f32] { if k < lead { self.last.as_deref().unwrap_or(&[]) } else { &frames[k - lead] } };
        let count = frames.len() + lead;
        let step = f64::from(self.from_rate) / f64::from(self.to_rate);
        let mut pos = if lead == 0 { 0.0 } else { self.pos };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
        while pos + 1.0 < count as f64 {
            let i = pos as usize;
            let frac = (pos - i as f64) as f32;
            let (a, b) = (at(i), at((i + 1).min(count - 1)));
            for c in 0..self.to_channels {
                out.push_back(a[c] + (b[c] - a[c]) * frac);
            }
            pos += step;
        }
        // Carry the position over to the next packet, counted from this
        // packet's last frame.
        #[allow(clippy::cast_precision_loss)]
        let carried = pos - (count - 1) as f64;
        self.pos = carried.max(0.0);
        self.last = frames.last().cloned();
    }
}

/// Decoded sound waiting for the device, and what it needs to know of the
/// clock. Shared between the player's audio thread and the device's
/// callback.
pub(crate) struct Queue {
    /// Interleaved frames in the device's format.
    pub samples: VecDeque<f32>,
    /// Media time of the first frame in `samples`.
    pub start: f64,
    pub rate: u32,
    pub channels: usize,
    /// The running clock: the media time `base` at `started`. `None` while
    /// paused or stalled: silence, and the sound waits.
    pub clock: Option<(f64, Instant)>,
    /// Volume, 0 when muted.
    pub gain: f32,
}

impl Queue {
    pub fn new(rate: u32, channels: usize) -> Self {
        Self { samples: VecDeque::new(), start: 0.0, rate, channels: channels.max(1), clock: None, gain: 0.0 }
    }

    /// Media time just after the last queued frame.
    pub fn end(&self) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let frames = (self.samples.len() / self.channels) as f64;
        self.start + frames / f64::from(self.rate)
    }

    /// Drops everything (a seek).
    pub fn clear(&mut self) {
        self.samples.clear();
    }

    /// Fills `out` (interleaved, the device's format) with the sound for
    /// the clock's time at `at`, when the first frame of `out` will be
    /// heard.
    pub fn fill(&mut self, out: &mut [f32], at: Instant) {
        out.fill(0.0);
        let Some((base, started)) = self.clock else { return };
        let ch = self.channels;
        let rate = f64::from(self.rate);
        let target = base + at.saturating_duration_since(started).as_secs_f64() - started.saturating_duration_since(at).as_secs_f64();
        let ahead = target - self.start;
        let mut written = 0;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
        if ahead > DRIFT {
            // Behind the clock: skip to it.
            let skip = ((ahead * rate).round() as usize).min(self.samples.len() / ch);
            self.samples.drain(..skip * ch);
            self.start += skip as f64 / rate;
        } else if ahead < -DRIFT {
            // Ahead of the clock: silence until it arrives.
            written = (((-ahead) * rate).round() as usize).min(out.len() / ch);
        }
        let frames = (out.len() / ch - written).min(self.samples.len() / ch);
        for (o, s) in out[written * ch..(written + frames) * ch].iter_mut().zip(self.samples.drain(..frames * ch)) {
            *o = s * self.gain;
        }
        #[allow(clippy::cast_precision_loss)]
        {
            self.start += frames as f64 / rate;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn tone() -> Vec<u8> {
        std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets/tone-aac.m4a")).unwrap()
    }

    /// The frequency of a stretch of a sine, from its zero crossings.
    fn frequency(samples: &[f32], rate: u32) -> f64 {
        let crossings = samples.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        #[allow(clippy::cast_precision_loss)]
        let f = crossings as f64 * f64::from(rate) / samples.len() as f64;
        f
    }

    /// The test tone (`scripts/make-test-clip.swift`): 440 Hz for a
    /// second, then 880 Hz, at 0.5 on the left and 0.25 on the right.
    #[test]
    fn decodes_aac_with_the_priming_trimmed() {
        let mut t = AudioTrack::open(tone()).unwrap().unwrap();
        assert_eq!((t.rate, t.channels), (44100, 2));
        assert!((t.duration - 2.0).abs() < 1e-3, "{}", t.duration);
        let mut left = Vec::new();
        let mut right = Vec::new();
        let mut first = None;
        for i in 0..t.len() {
            let (time, s) = t.decode(i).unwrap();
            first.get_or_insert(time);
            left.extend(s.iter().step_by(2));
            right.extend(s.iter().skip(1).step_by(2));
        }
        // The first packet starts before zero by the encoder's priming.
        let first = first.unwrap();
        assert!((first + 2112.0 / 44100.0).abs() < 1e-9, "{first}");
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let zero = (-first * 44100.0).round() as usize;
        let (left, right) = (&left[zero..], &right[zero..]);
        let peak = |s: &[f32]| s.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let (a, b) = (&left[4410..39690], &left[48510..83790]);
        assert!((frequency(a, 44100) - 440.0).abs() < 3.0, "{}", frequency(a, 44100));
        assert!((frequency(b, 44100) - 880.0).abs() < 3.0, "{}", frequency(b, 44100));
        assert!(
            (peak(a) - 0.5).abs() < 0.02 && (peak(&right[4410..39690]) - 0.25).abs() < 0.02,
            "{} {}",
            peak(a),
            peak(&right[4410..39690])
        );
        // The tone starts at time zero: silence would mean the priming
        // was not trimmed.
        assert!(peak(&left[..441]) > 0.1, "sound in the first 10 ms");
    }

    /// HE-AAC (`tone-he-aac.m4a`: the test tone through `afconvert -d
    /// aach`, its configuration rewritten to name object type 5 first, as
    /// Facebook's videos do): the AAC-LC part plays, at half the rate.
    #[test]
    fn decodes_the_aac_lc_part_of_he_aac() {
        let bytes = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets/tone-he-aac.m4a")).unwrap();
        let mut t = AudioTrack::open(bytes).unwrap().unwrap();
        assert_eq!((t.rate, t.channels), (22050, 2));
        // `afconvert` writes no edit list: the length includes the encoder's
        // priming and padding.
        assert!((t.duration - 2.0).abs() < 0.2, "{}", t.duration);
        let mut left = Vec::new();
        let mut first = None;
        for i in 0..t.len() {
            let (time, s) = t.decode(i).unwrap();
            first.get_or_insert(time);
            left.extend(s.iter().step_by(2));
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let zero = (-first.unwrap() * 22050.0).round().max(0.0) as usize;
        let left = &left[zero..];
        let peak = |s: &[f32]| s.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let (a, b) = (&left[2205..19845], &left[24255..41895]);
        assert!((frequency(a, 22050) - 440.0).abs() < 3.0, "{}", frequency(a, 22050));
        assert!((frequency(b, 22050) - 880.0).abs() < 3.0, "{}", frequency(b, 22050));
        assert!((peak(a) - 0.5).abs() < 0.1, "{}", peak(a));
    }

    #[test]
    fn seeking_decodes_cleanly_from_the_packet_before() {
        let mut t = AudioTrack::open(tone()).unwrap().unwrap();
        let i = t.packet_before(1.5);
        t.reset();
        let (time, s) = t.decode(i).unwrap();
        assert!(time < 1.5 - 1024.0 / 44100.0 + 1e-9, "{time}");
        let (_, s2) = t.decode(i + 1).unwrap();
        let left: Vec<f32> = s.iter().chain(&s2).step_by(2).copied().collect();
        assert!((frequency(&left[1024..], 44100) - 880.0).abs() < 25.0);
    }

    #[test]
    fn resampling_keeps_frequency_and_length() {
        // One second of 440 Hz at 44.1 kHz mono, in packets of 1024,
        // becomes 48 kHz stereo.
        let input: Vec<f32> = (0..44100).map(|i| (f64::from(i) * 2.0 * std::f64::consts::PI * 440.0 / 44100.0).sin() as f32).collect();
        let mut r = Resampler::new(44100, 1, 48000, 2);
        let mut out = VecDeque::new();
        for chunk in input.chunks(1024) {
            r.push(chunk, &mut out);
        }
        let left: Vec<f32> = out.iter().step_by(2).copied().collect();
        assert!((left.len() as i64 - 48000).abs() <= 2, "{}", left.len());
        assert!((frequency(&left, 48000) - 440.0).abs() < 2.0);
        assert!(out.iter().zip(out.iter().skip(1)).step_by(2).all(|(l, r)| l == r), "mono goes to both channels");
        // No jumps at packet joins: neighbouring samples of a 440 Hz sine
        // at 48 kHz differ by at most 2π·440/48000 ≈ 0.058.
        assert!(left.windows(2).all(|w| (w[1] - w[0]).abs() < 0.06));
    }

    #[test]
    fn the_queue_follows_the_clock() {
        let mut q = Queue::new(1000, 1);
        q.gain = 1.0;
        q.samples.extend((0..1000).map(|i| i as f32));
        q.start = 0.0;
        let now = Instant::now();
        let mut out = [0.0f32; 10];
        // Paused: silence, nothing consumed.
        q.fill(&mut out, now);
        assert_eq!((out, q.samples.len()), ([0.0; 10], 1000));
        // Running from 0: frames 0..10.
        q.clock = Some((0.0, now));
        q.fill(&mut out, now);
        assert_eq!(out[0], 0.0);
        assert_eq!(out[9], 9.0);
        // Small drift is left alone: the next call continues at 10.
        q.fill(&mut out, now + Duration::from_millis(20));
        assert_eq!(out[0], 10.0);
        // The clock jumps 500 ms ahead (a stall): skip to it.
        q.fill(&mut out, now + Duration::from_millis(520));
        assert_eq!(out[0], 520.0);
        // The clock is far behind the sound (a seek back that has not been
        // flushed yet): silence first.
        let mut q2 = Queue::new(1000, 1);
        q2.gain = 0.5;
        q2.samples.extend([1.0; 100]);
        q2.start = 1.0;
        q2.clock = Some((0.995, now));
        q2.fill(&mut out, now);
        assert_eq!(out[0], 0.5, "5 ms early is within the drift");
        q2.clock = Some((0.9, now));
        q2.samples.extend([1.0; 100]);
        q2.fill(&mut out, now);
        assert_eq!(out, [0.0; 10], "100 ms early: silence");
    }

    /// The oracle: macOS's own AAC decoder (`afconvert`, Core Audio) gives
    /// the same samples, trimmed and aligned the same way.
    #[test]
    #[cfg(target_os = "macos")]
    fn matches_the_platform_decoder() {
        let wav = std::env::temp_dir().join(format!("chrominos-tone-{}.wav", std::process::id()));
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets/tone-aac.m4a");
        let ok = std::process::Command::new("afconvert")
            .args(["-f", "WAVE", "-d", "LEF32"])
            .arg(&src)
            .arg(&wav)
            .status()
            .is_ok_and(|s| s.success());
        assert!(ok, "afconvert failed");
        let bytes = std::fs::read(&wav).unwrap();
        let _ = std::fs::remove_file(&wav);
        // The WAVE file's data chunk.
        let mut i = 12;
        let data = loop {
            let size = u32::from_le_bytes(bytes[i + 4..i + 8].try_into().unwrap()) as usize;
            if &bytes[i..i + 4] == b"data" {
                break &bytes[i + 8..i + 8 + size];
            }
            i += 8 + size + (size & 1);
        };
        let theirs: Vec<f32> = data.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let mut t = AudioTrack::open(tone()).unwrap().unwrap();
        let mut ours = Vec::new();
        let mut first = 0.0;
        for i in 0..t.len() {
            let (time, s) = t.decode(i).unwrap();
            if i == 0 {
                first = time;
            }
            ours.extend(s);
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let skip = (-first * 44100.0).round() as usize * 2;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let frames = (t.duration * 44100.0).round() as usize;
        assert_eq!(theirs.len(), frames * 2, "the same length");
        let ours = &ours[skip..skip + theirs.len()];
        let (signal, noise) =
            theirs.iter().zip(ours).fold((0.0f64, 0.0f64), |(s, n), (a, b)| (s + f64::from(*a).powi(2), n + f64::from(a - b).powi(2)));
        let snr = 10.0 * (signal / noise.max(1e-30)).log10();
        assert!(snr > 90.0, "signal to noise {snr:.1} dB");
    }
}
