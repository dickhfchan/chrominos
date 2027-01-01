//! H.264 decoding on the GPU, on Linux: libavcodec parses the stream and
//! VA-API decodes it (ADR-0082). The pictures stay in GPU memory, which
//! the window hands to the compositor; the calls are in `csrc/vaapi.c`.
#![allow(unsafe_code)]

use crate::dmabuf::{DmaBuf, Plane};
use std::ffi::{CString, c_int, c_void};
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Default)]
struct Planes {
    modifier: u64,
    fd: [i32; 2],
    offset: [u32; 2],
    stride: [u32; 2],
}

unsafe extern "C" {
    fn chr_va_device(node: *const std::ffi::c_char) -> *mut c_void;
    fn chr_va_open(device: *mut c_void, headers: *const u8, len: usize, reorder: c_int) -> *mut c_void;
    fn chr_va_reorder(decoder: *const c_void) -> c_int;
    fn chr_va_close(decoder: *mut c_void);
    fn chr_va_send(decoder: *mut c_void, data: *const u8, len: usize, pts: i64) -> c_int;
    fn chr_va_receive(
        decoder: *mut c_void,
        frame: *mut *mut c_void,
        pts: *mut i64,
        w: *mut u32,
        h: *mut u32,
        pool: *mut u64,
        surface: *mut u32,
    ) -> c_int;
    fn chr_va_free(frame: *mut c_void);
    fn chr_va_export(frame: *const c_void, out: *mut Planes) -> *mut c_void;
    fn chr_va_read(frame: *const c_void, out: *mut u8, w: u32, h: u32) -> c_int;
}

/// A GPU's decoder, kept until the process ends.
struct Device(NonNull<c_void>);
// SAFETY: an `AVBufferRef` that is only referenced again, which
// libavutil does atomically; VA-API displays are safe to share.
unsafe impl Send for Device {}
// SAFETY: as above.
unsafe impl Sync for Device {}

/// The render node to decode on.
static NODE: OnceLock<PathBuf> = OnceLock::new();

/// Decodes videos opened from here on with the GPU of this render node.
/// The first call decides.
pub(crate) fn use_node(node: &Path) {
    let _ = NODE.set(node.to_owned());
}

/// The GPU's decoder, opened for the first video.
fn device() -> Option<&'static Device> {
    static DEVICE: OnceLock<Option<Device>> = OnceLock::new();
    let node = NODE.get()?;
    DEVICE
        .get_or_init(|| {
            let path = CString::new(node.to_str()?).ok()?;
            // SAFETY: a NUL-terminated path, read during the call.
            let device = NonNull::new(unsafe { chr_va_device(path.as_ptr()) }).map(Device);
            if device.is_none() {
                eprintln!("[media] no VA-API on {}: decoding video on the CPU", node.display());
            }
            device
        })
        .as_ref()
}

/// What closing a decoder may take on the GPU.
const CLOSING: Duration = Duration::from_millis(4);

/// A picture that takes this long (the first of a stream 0.2 s, others a
/// few ms) lost its interrupt: the kernel looks again after 0.5 s. Some
/// other program's video is in the way, and pictures may be wrong.
const STALL: Duration = Duration::from_millis(450);

/// [`Decoder::decode`]'s error for that.
pub(crate) const STALLED: i32 = i32::MIN;

/// A frame of libavutil's, freed when dropped.
struct AvFrame(NonNull<c_void>);
// SAFETY: a reference to a surface or mapping that nothing changes once
// made; VA-API displays take calls from any thread.
unsafe impl Send for AvFrame {}
// SAFETY: as above.
unsafe impl Sync for AvFrame {}

impl Drop for AvFrame {
    fn drop(&mut self) {
        // SAFETY: owned here, and freed once.
        unsafe { chr_va_free(self.0.as_ptr()) }
    }
}

/// A decoded picture in GPU memory, which the decoder does not use again
/// while this is alive.
pub(crate) struct GpuPicture {
    frame: AvFrame,
    /// Width and height in pixels.
    pub size: (u32, u32),
    /// The memory holding it: its pool and surface. The same pair is the
    /// same memory for as long as the process runs.
    pub memory: (u64, u32),
}

impl GpuPicture {
    /// The picture's memory, to hand to the compositor. Waits for the GPU
    /// to finish decoding it.
    pub fn dmabuf(&self) -> Option<DmaBuf> {
        let mut planes = Planes::default();
        // SAFETY: a live frame, and a structure the call fills.
        let mapping = NonNull::new(unsafe { chr_va_export(self.frame.0.as_ptr(), &raw mut planes) })?;
        let _mapping = AvFrame(mapping); // owns the descriptors
        let plane = |i: usize| {
            // SAFETY: open for as long as the mapping, which outlives this.
            let fd = (planes.fd[i] >= 0).then(|| unsafe { BorrowedFd::borrow_raw(planes.fd[i]) })?;
            Some(Plane { fd: fd.try_clone_to_owned().ok()?, offset: planes.offset[i], stride: planes.stride[i] })
        };
        Some(DmaBuf { modifier: planes.modifier, planes: [plane(0)?, plane(1)?] })
    }

    /// The picture copied out of GPU memory, as opaque RGBA rows.
    pub(crate) fn to_rgba(&self) -> Option<Vec<u8>> {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let mut nv12 = vec![0; w * h + w.div_ceil(2) * 2 * h.div_ceil(2)];
        // SAFETY: a live frame, and room for what the call writes: `h`
        // rows of `w` bytes, then half as many of `w` rounded up to even.
        let r = unsafe { chr_va_read(self.frame.0.as_ptr(), nv12.as_mut_ptr(), self.size.0, self.size.1) };
        (r >= 0).then(|| nv12_to_rgba(&nv12, w, h))
    }
}

/// Limited-range BT.601, as OpenH264's pictures are converted.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn nv12_to_rgba(nv12: &[u8], w: usize, h: usize) -> Vec<u8> {
    let (luma, chroma) = nv12.split_at(w * h);
    let mut out = vec![255; w * h * 4];
    if w == 0 {
        return out;
    }
    for (y, row) in out.chunks_exact_mut(w * 4).enumerate() {
        let pairs = &chroma[y / 2 * w.div_ceil(2) * 2..];
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let c = 298 * (i32::from(luma[y * w + x]) - 16) + 128;
            let (u, v) = (i32::from(pairs[x / 2 * 2]) - 128, i32::from(pairs[x / 2 * 2 + 1]) - 128);
            let byte = |v: i32| (v >> 8).clamp(0, 255) as u8;
            *px = [byte(c + 409 * v), byte(c - 100 * u - 208 * v), byte(c + 516 * u), 255];
        }
    }
    out
}

/// A decoder. Pictures are decoded one at a time, by the one thread of the
/// helper's (`gpu_process.rs`), and waited for: with several queued from
/// different decoders, UVD 3.1 loses their completion interrupts, and
/// pictures come half a second late or wrong, without an error (ADR-0082).
pub(crate) struct Decoder {
    context: NonNull<c_void>,
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: owned here, and closed once.
        unsafe { chr_va_close(self.context.as_ptr()) }
        // The GPU is told of it in a job of its own, which nothing reports
        // the end of: a picture of another video must not be queued behind
        // it.
        std::thread::sleep(CLOSING);
    }
}

impl Decoder {
    /// A decoder for the stream with these parameter sets (Annex B), which
    /// holds at least `reorder` pictures for reordering.
    pub fn new(headers: &[u8], reorder: i32) -> Option<Self> {
        let device = device()?;
        // SAFETY: a live device, which the decoder takes its own reference
        // to, and bytes copied during the call.
        let context = unsafe { chr_va_open(device.0.as_ptr(), headers.as_ptr(), headers.len(), reorder) };
        Some(Self { context: NonNull::new(context)? })
    }

    /// How many pictures it holds for reordering. Where the stream does not
    /// say, this grows, and a picture is lost each time.
    pub fn reorder(&self) -> u32 {
        // SAFETY: a live decoder.
        unsafe { chr_va_reorder(self.context.as_ptr()) }.try_into().unwrap_or(0)
    }

    /// Decodes one sample (Annex B) shown at a time, and returns the
    /// pictures completed with theirs.
    pub fn decode(&mut self, annex_b: &[u8], pts: i64) -> Result<Vec<(i64, GpuPicture)>, i32> {
        let start = Instant::now();
        // SAFETY: a live decoder, and bytes copied during the call.
        let r = unsafe { chr_va_send(self.context.as_ptr(), annex_b.as_ptr(), annex_b.len(), pts) };
        if r < 0 {
            return Err(r);
        }
        if start.elapsed() >= STALL {
            return Err(STALLED);
        }
        self.receive()
    }

    /// The pictures still held for reordering, at the end of the stream.
    pub fn flush(&mut self) -> Result<Vec<(i64, GpuPicture)>, i32> {
        // SAFETY: a live decoder; no data marks the end.
        let r = unsafe { chr_va_send(self.context.as_ptr(), std::ptr::null(), 0, 0) };
        if r < 0 { Err(r) } else { self.receive() }
    }

    fn receive(&mut self) -> Result<Vec<(i64, GpuPicture)>, i32> {
        let mut out = Vec::new();
        loop {
            let (mut frame, mut pts, mut size, mut memory) = (std::ptr::null_mut(), 0, (0, 0), (0, 0));
            // SAFETY: a live decoder, and places for what it returns.
            let r = unsafe {
                chr_va_receive(
                    self.context.as_ptr(),
                    &raw mut frame,
                    &raw mut pts,
                    &raw mut size.0,
                    &raw mut size.1,
                    &raw mut memory.0,
                    &raw mut memory.1,
                )
            };
            if r < 0 {
                return Err(r);
            }
            let Some(frame) = NonNull::new(frame).filter(|_| r > 0) else { return Ok(out) };
            out.push((pts, GpuPicture { frame: AvFrame(frame), size, memory }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::nv12_to_rgba;

    #[test]
    fn nv12_becomes_rgba() {
        // Three by two: white, black and grey over red, chroma rounded up.
        let nv12 = [235, 16, 126, 81, 81, 81, 128, 128, 128, 128];
        let out = nv12_to_rgba(&nv12, 3, 2);
        assert_eq!(out[..12], [255, 255, 255, 255, 0, 0, 0, 255, 128, 128, 128, 255]);
        let red = nv12_to_rgba(&[81, 81, 81, 81, 90, 240], 2, 2);
        assert!(red[0] > 250 && red[1] < 5 && red[2] < 5, "{red:?}");
    }
}
