//! H.264 decoding off macOS: on the GPU where the window has one that
//! takes the stream (`gpu_process.rs`, ADR-0082), else in software
//! (`soft264.rs`). A stream the GPU gives up on goes on in software, from
//! a sync sample and without a gap.

use crate::soft264;
#[cfg(vaapi)]
use crate::gpu_process as gpu;
#[cfg(vaapi)]
use crate::vaapi::STALLED;
#[cfg(vaapi)]
use std::collections::HashSet;

/// A decoded picture.
pub(crate) enum Buffer {
    /// In memory.
    Rgba(soft264::Rgba),
    /// On the GPU.
    #[cfg(vaapi)]
    Gpu(gpu::GpuPicture),
}

/// A picture and its presentation time, in track units.
pub(crate) struct Picture {
    pub pts: i64,
    pub buffer: Buffer,
}

impl From<soft264::Picture> for Picture {
    fn from(p: soft264::Picture) -> Self {
        Self { pts: p.pts, buffer: Buffer::Rgba(p.buffer) }
    }
}

/// Samples kept at most where a stream has no sync samples.
#[cfg(vaapi)]
const MAX_REPLAY: usize = 1000;

/// A decoder on the GPU, and what software needs to take over from it.
#[cfg(vaapi)]
struct Gpu {
    decoder: gpu::Decoder,
    /// The samples since the sync sample before the last one (pictures
    /// from before the last may still be held), and their times.
    samples: Vec<(Vec<u8>, i64)>,
    /// Where the last sync sample is in them.
    sync: usize,
    /// The times of those whose pictures came out.
    returned: HashSet<i64>,
}

pub(crate) struct Decoder {
    #[cfg(vaapi)]
    gpu: Option<Gpu>,
    /// The stream is not for the GPU: no more tries after a seek.
    #[cfg(vaapi)]
    refused: bool,
    /// How far the GPU found the stream to reorder pictures.
    #[cfg(vaapi)]
    reorder: i32,
    /// The times of pictures the GPU returned before it gave up, which
    /// software decodes again.
    #[cfg(vaapi)]
    returned: HashSet<i64>,
    soft: Option<soft264::Decoder>,
    sps: Vec<u8>,
    pps: Vec<u8>,
    nal_length_size: usize,
}

impl Decoder {
    /// A decoder for the stream with these parameter sets and this length
    /// prefix size (from the MP4's `avcC`).
    pub fn new(sps: &[u8], pps: &[u8], nal_length_size: usize, _timescale: u32) -> Result<Self, String> {
        let mut d = Self {
            #[cfg(vaapi)]
            gpu: None,
            #[cfg(vaapi)]
            refused: false,
            #[cfg(vaapi)]
            reorder: 0,
            #[cfg(vaapi)]
            returned: HashSet::new(),
            soft: None,
            sps: sps.to_vec(),
            pps: pps.to_vec(),
            nal_length_size,
        };
        d.reset()?;
        Ok(d)
    }

    /// AV1 has no decoder here ([`crate::av1_supported`] is false, so
    /// sites do not offer it).
    pub fn av1(_av1c: &[u8], _width: u32, _height: u32, _timescale: u32) -> Result<Self, String> {
        Err("no AV1 decoder on this platform".into())
    }

    /// Forgets the pictures in flight (a seek starts again at a sync
    /// sample).
    pub fn reset(&mut self) -> Result<(), String> {
        #[cfg(vaapi)]
        {
            self.returned.clear();
            self.gpu = None; // gives its place on the GPU back
            let headers = soft264::headers(&self.sps, &self.pps);
            self.gpu = if self.refused { None } else { gpu::Decoder::new(&headers, self.reorder) }.map(|decoder| Gpu {
                decoder,
                samples: Vec::new(),
                sync: 0,
                returned: HashSet::new(),
            });
            if self.gpu.is_some() {
                self.soft = None;
                return Ok(());
            }
        }
        match &mut self.soft {
            Some(d) => d.reset(),
            None => {
                self.soft = Some(soft264::Decoder::new(&self.sps, &self.pps, self.nal_length_size)?);
                Ok(())
            }
        }
    }

    /// Whether the GPU decodes.
    pub fn on_gpu(&self) -> bool {
        self.soft.is_none()
    }

    /// Decodes one sample (length-prefixed NAL units) shown at `pts`.
    /// Returns the pictures it completes: a few samples late where there
    /// are B-frames.
    pub fn decode(&mut self, data: &[u8], _dts: i64, pts: i64, _duration: i64, _show: bool) -> Result<Vec<Picture>, String> {
        #[cfg(vaapi)]
        if let Some(gpu) = &mut self.gpu {
            let (annex_b, sync) = soft264::to_annex_b(data, self.nal_length_size).ok_or("damaged H.264 sample")?;
            if sync || gpu.samples.len() > MAX_REPLAY {
                gpu.samples.drain(..gpu.sync);
                gpu.sync = gpu.samples.len();
                gpu.returned = gpu.samples.iter().map(|(_, pts)| *pts).filter(|pts| gpu.returned.contains(pts)).collect();
            }
            gpu.samples.push((data.to_vec(), pts));
            let mut out = match gpu.decoder.decode(&annex_b, pts) {
                Ok(pictures) => gpu.out(pictures),
                Err(e) => return self.give_up(e),
            };
            while let Some(reorder) = self.gpu.as_ref().and_then(|g| g.decoder.learned()) {
                out.extend(self.again(reorder)?);
            }
            return Ok(out);
        }
        let decoded = self.soft.as_mut().ok_or("no H.264 decoder")?.decode(data, pts)?;
        Ok(self.fresh(decoded))
    }

    /// Starts over with a decoder that knows how far the stream reorders:
    /// decodes again from a sync sample, and returns the pictures that had
    /// not come out.
    #[cfg(vaapi)]
    fn again(&mut self, reorder: i32) -> Result<Vec<Picture>, String> {
        self.reorder = reorder;
        let Some(gpu) = &mut self.gpu else { return Ok(Vec::new()) };
        if !gpu.decoder.restart(&soft264::headers(&self.sps, &self.pps), reorder) {
            return self.give_up(0);
        }
        let mut out = Vec::new();
        for i in 0..gpu.samples.len() {
            let (data, pts) = &gpu.samples[i];
            let (annex_b, _) = soft264::to_annex_b(data, self.nal_length_size).ok_or("damaged H.264 sample")?;
            match gpu.decoder.decode(&annex_b, *pts) {
                Ok(pictures) => out.extend(gpu.out(pictures)),
                Err(e) => {
                    out.extend(self.give_up(e)?);
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Goes on in software: decodes again from a sync sample, and
    /// returns the pictures that had not come out.
    #[cfg(vaapi)]
    fn give_up(&mut self, error: i32) -> Result<Vec<Picture>, String> {
        let Some(gpu) = self.gpu.take() else { return Ok(Vec::new()) };
        self.refused = true;
        let why = match error {
            STALLED => "the GPU stalled".into(),
            // Not the stream's fault, perhaps: the next decoder may try.
            gpu::LOST => {
                self.refused = false;
                "the GPU's decoder is gone".into()
            }
            _ => format!("the GPU does not decode this video ({error})"),
        };
        eprintln!("[media] {why}: decoding on the CPU");
        let mut soft = soft264::Decoder::new(&self.sps, &self.pps, self.nal_length_size)?;
        let mut out = Vec::new();
        for (data, pts) in &gpu.samples {
            // A damaged sample loses its own picture only.
            out.extend(soft.decode(data, *pts).ok().flatten());
        }
        self.returned = gpu.returned;
        self.soft = Some(soft);
        Ok(self.fresh(out))
    }

    /// Software's pictures but for those the GPU had returned.
    fn fresh(&self, pictures: impl IntoIterator<Item = soft264::Picture>) -> Vec<Picture> {
        #[cfg(vaapi)]
        let pictures = pictures.into_iter().filter(|p| !self.returned.contains(&p.pts));
        pictures.into_iter().map(Picture::from).collect()
    }

    /// The presentation time of the earliest picture given and not yet
    /// returned: no picture before it is complete.
    pub fn earliest_held(&self) -> Option<i64> {
        #[cfg(vaapi)]
        if let Some(gpu) = &self.gpu {
            return gpu.decoder.earliest_held();
        }
        self.soft.as_ref()?.earliest_held()
    }

    /// The pictures still held for reordering, at the end of the stream.
    pub fn flush(&mut self) -> Vec<Picture> {
        #[cfg(vaapi)]
        if let Some(gpu) = &mut self.gpu {
            match gpu.decoder.flush() {
                Ok(pictures) => return gpu.out(pictures),
                Err(e) => {
                    let mut out = self.give_up(e).unwrap_or_default();
                    out.extend(self.flush());
                    return out;
                }
            }
        }
        let held = self.soft.as_mut().map(soft264::Decoder::flush).unwrap_or_default();
        self.fresh(held)
    }
}

#[cfg(vaapi)]
impl Gpu {
    /// The pictures that did not come out before (samples may have been
    /// decoded again).
    fn out(&mut self, pictures: Vec<gpu::Picture>) -> Vec<Picture> {
        let new = pictures.into_iter().filter(|p| self.returned.insert(p.pts));
        new.map(|p| Picture { pts: p.pts, buffer: Buffer::Gpu(p.buffer) }).collect()
    }
}

#[cfg(all(test, vaapi))]
mod tests {
    use super::{Buffer, Decoder, Picture, gpu};
    use std::collections::BTreeMap;

    /// The pictures of the test clip by time, as RGBA, decoded on the GPU
    /// if `gpu`; the GPU gives up after `fail` samples.
    fn pictures(gpu: bool, fail: Option<usize>) -> (usize, BTreeMap<i64, Vec<u8>>) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets/frames-320x240-high.mp4");
        let url = url::Url::from_file_path(path.canonicalize().unwrap()).unwrap();
        let bytes = crate::source::Buffer::whole(std::fs::read(url.to_file_path().unwrap()).unwrap());
        let mut track = crate::demux::Track::open(&bytes).unwrap().unwrap();
        let mut d = Decoder::new(&track.sps, &track.pps, track.nal_length_size, track.timescale).unwrap();
        if !gpu {
            d.refused = true;
            d.reset().unwrap();
        }
        // Other tests' players may have all the GPU's places.
        for _ in 0..500 {
            if d.on_gpu() == gpu {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            d.reset().unwrap();
        }
        assert_eq!(d.on_gpu(), gpu);
        let (mut on_gpu, mut out) = (0, BTreeMap::new());
        let mut keep = |pictures: Vec<Picture>| {
            for p in pictures {
                let rgba = match p.buffer {
                    Buffer::Rgba(b) => b.data,
                    Buffer::Gpu(b) => {
                        on_gpu += 1;
                        b.to_rgba().unwrap()
                    }
                };
                assert!(out.insert(p.pts, rgba).is_none(), "{} came out twice", p.pts);
            }
        };
        for (i, s) in track.samples.clone().into_iter().enumerate() {
            if fail == Some(i) {
                gpu::kill_helper();
            }
            keep(d.decode(&track.data(i).unwrap(), s.dts, s.pts, s.duration, true).unwrap());
        }
        keep(d.flush());
        (on_gpu, out)
    }

    /// The same pictures at the same times as in software, and none lost
    /// or repeated where software takes over in the middle. Needs a GPU
    /// that decodes H.264 through VA-API: does nothing without one.
    #[test]
    fn the_gpu_decodes_what_software_does_and_hands_over() {
        let nodes = (128..136).map(|n| std::path::PathBuf::from(format!("/dev/dri/renderD{n}")));
        let Some(node) = nodes.into_iter().find(|n| n.exists()) else { return };
        gpu::use_node(&node);
        if gpu::Decoder::new(&[], 0).is_none() {
            eprintln!("no VA-API on {}, or in use: not tested", node.display());
            return;
        }
        let (_, soft) = pictures(false, None);
        assert_eq!(soft.len(), 60);
        for (fail, expected) in [(None, 60..=60), (Some(31), 20..=31)] {
            let (on_gpu, out) = pictures(true, fail);
            let lost: Vec<_> = soft.keys().filter(|pts| !out.contains_key(pts)).collect();
            assert!(lost.is_empty() && out.len() == soft.len(), "{fail:?}: lost {lost:?} of {:?}", soft.keys());
            assert!(expected.contains(&on_gpu), "{on_gpu} on the GPU");
            for (pts, rgba) in &out {
                let off = rgba.iter().zip(&soft[pts]).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(off <= 3, "{fail:?}: picture {pts} differs by {off}");
            }
        }
    }

    /// Not a test: the helper the other tests decode with.
    #[test]
    #[ignore = "a process of the other tests"]
    fn helper() {
        gpu::serve();
    }

    /// How many decoders this GPU runs at once without an error or a wrong
    /// picture: prints it for each number. For choosing
    /// `vaapi::MAX_DECODERS`.
    #[test]
    #[ignore = "measures the GPU"]
    fn decoders_at_once() {
        gpu::use_node(std::path::Path::new("/dev/dri/renderD128"));
        gpu::LIMIT.store(99, std::sync::atomic::Ordering::Relaxed);
        let (_, soft) = pictures(false, None);
        for n in [1, 2, 4, 6, 8, 9, 10, 11, 12, 16] {
            let start = std::time::Instant::now();
            let gate = std::sync::Barrier::new(n);
            let good = std::thread::scope(|scope| {
                let run = || {
                    gate.wait();
                    let (on_gpu, out) = pictures(true, None);
                    on_gpu == 60 && out.iter().all(|(pts, a)| a.iter().zip(&soft[pts]).all(|(a, b)| a.abs_diff(*b) <= 3))
                };
                let threads: Vec<_> = (0..n).map(|_| scope.spawn(run)).collect();
                threads.into_iter().filter_map(|t| t.join().ok()).filter(|good| *good).count()
            });
            println!("{n} at once: {good} right, in {:?}", start.elapsed());
            if good < n {
                break;
            }
        }
    }

    /// Decoders that stop for a while (up to `PAUSE` ms), or with
    /// `ABANDON=1` for good, in mid-stream, in `THREADS` threads; with
    /// `LAZY=1` pictures are read a few at a time, as a player does.
    #[test]
    #[ignore = "measures the GPU"]
    fn decoders_pausing() {
        gpu::LIMIT.store(99, std::sync::atomic::Ordering::Relaxed);
        gpu::use_node(std::path::Path::new("/dev/dri/renderD128"));
        let (_, soft) = pictures(false, None);
        let n: u64 = std::env::var("THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
        let most: u64 = std::env::var("PAUSE").ok().and_then(|v| v.parse().ok()).unwrap_or(1500);
        let lazy = std::env::var_os("LAZY").is_some();
        let abandon = std::env::var_os("ABANDON").is_some();
        let start = std::time::Instant::now();
        std::thread::scope(|scope| {
            for k in 0..n {
                let soft = &soft;
                scope.spawn(move || {
                    let mut seed = k * 7919 + u64::from(std::process::id());
                    let mut random = move |below: u64| {
                        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                        (seed >> 33) % below.max(1)
                    };
                    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/assets/frames-320x240-high.mp4");
                    let mut on_gpu = 0;
                    let (mut runs, mut wrong, mut slowest) = (0, Vec::new(), 0.0_f64);
                    let mut late: Vec<(usize, Picture)> = Vec::new();
                    while start.elapsed().as_secs_f64() < 9.0 {
                        let bytes = crate::source::Buffer::whole(std::fs::read(&path).unwrap());
                        let mut t = crate::demux::Track::open(&bytes).unwrap().unwrap();
                        let mut d = Decoder::new(&t.sps, &t.pps, t.nal_length_size, t.timescale).unwrap();
                        on_gpu += usize::from(d.on_gpu());
                        let (pause, leave) = (random(50), if abandon { random(60) } else { 60 });
                        for (i, s) in t.samples.clone().into_iter().enumerate() {
                            if i as u64 == pause {
                                std::thread::sleep(std::time::Duration::from_millis(random(most)));
                            }
                            if i as u64 == leave {
                                break;
                            }
                            let before = std::time::Instant::now();
                            let got = d.decode(&t.data(i).unwrap(), s.dts, s.pts, s.duration, true).unwrap();
                            if lazy {
                                late.extend(got.into_iter().map(|p| (i, p)));
                                // As a player: a few ahead, one read now and then.
                                if late.len() > 8 {
                                    late.remove(0);
                                }
                                if random(6) != 0 {
                                    continue;
                                }
                            } else {
                                late.extend(got.into_iter().map(|p| (i, p)));
                            }
                            for (i, p) in late.drain(..) {
                                let rgba = match p.buffer {
                                    Buffer::Gpu(b) => b.to_rgba().unwrap(),
                                    Buffer::Rgba(b) => b.data,
                                };
                                let ok = rgba.iter().zip(&soft[&p.pts]).all(|(a, b)| a.abs_diff(*b) <= 3);
                                if !ok {
                                    wrong.push((i, pause, p.pts));
                                }
                            }
                            slowest = slowest.max(before.elapsed().as_secs_f64());
                        }
                        runs += 1;
                        late.clear();
                    }
                    println!("{n} threads: {runs} runs, {on_gpu} on the GPU, {} wrong, slowest picture {slowest:.2} s; {:?}", wrong.len(), &wrong[..wrong.len().min(6)]);
                });
            }
        });
    }

    /// Changes between the clips named in `CLIPS` (paths with `:`), holding
    /// pictures of the one before as the window does.
    #[test]
    #[ignore = "measures the GPU"]
    fn quality_switches() {
        gpu::use_node(std::path::Path::new("/dev/dri/renderD128"));
        let clips = std::env::var("CLIPS").unwrap();
        let threads: usize = std::env::var("THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
        let start = std::time::Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    let mut held: std::collections::VecDeque<Picture> = std::collections::VecDeque::new();
                    for (n, clip) in clips.split(':').cycle().enumerate() {
                        if start.elapsed().as_secs() >= 15 {
                            println!("{n} switches");
                            break;
                        }
                        let bytes = crate::source::Buffer::whole(std::fs::read(clip).unwrap());
                        let mut t = crate::demux::Track::open(&bytes).unwrap().unwrap();
                        let mut d = Decoder::new(&t.sps, &t.pps, t.nal_length_size, t.timescale).unwrap();
                        assert!(d.on_gpu());
                        for (i, s) in t.samples.clone().into_iter().take(40).enumerate() {
                            for p in d.decode(&t.data(i).unwrap(), s.dts, s.pts, s.duration, true).unwrap() {
                                if let Buffer::Gpu(g) = &p.buffer {
                                    assert!(g.dmabuf.modifier != u64::MAX);
                                }
                                held.push_back(p);
                            }
                            while held.len() > 15 {
                                held.pop_front();
                            }
                        }
                    }
                });
            }
        });
    }
}
