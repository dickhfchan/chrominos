//! H.264 and AV1 decoding with macOS's VideoToolbox (ADR-0021,
//! ADR-0039), the decoder Chrome itself uses on macOS.
//!
//! This module and its functions are the media crate's only `unsafe`
//! code: CoreMedia and VideoToolbox are C APIs. Each call states why it is
//! sound. The rest of the crate sees [`Decoder`], whose API is safe.
//!
//! Decoding is synchronous: `decode` hands one sample to the session and
//! returns the picture it produced (in decoding order; the caller orders
//! by presentation time).
#![allow(unsafe_code)]

use objc2_core_foundation::{CFData, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMSampleTimingInfo, CMTime, CMTimeFlags, CMVideoFormatDescriptionCreate,
    CMVideoFormatDescriptionCreateFromH264ParameterSets, kCMBlockBufferAssureMemoryNowFlag,
    kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms, kCMVideoCodecType_AV1,
};
use objc2_core_video::{
    CVImageBuffer, CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
    CVPixelBufferGetIOSurface, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_32BGRA,
};
use objc2_io_surface::IOSurfaceRef;
use objc2_video_toolbox::{
    VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionSession, VTIsHardwareDecodeSupported,
    VTRegisterSupplementalVideoDecoderIfAvailable,
};
use std::ptr::{NonNull, null, null_mut};
use std::sync::{Arc, Mutex};

/// A decoded picture as VideoToolbox made it: 32-bit BGRA in
/// IOSurface-backed memory, which the window can show without copying it
/// (ADR-0034).
pub struct PixelBuffer(CFRetained<CVPixelBuffer>);

// SAFETY: Core Video pixel buffers are reference counted Core Foundation
// objects, retained and released from any thread; their pixels are only
// read here, under `CVPixelBufferLockBaseAddress`.
unsafe impl Send for PixelBuffer {}
// SAFETY: as above; `&PixelBuffer` only reads.
unsafe impl Sync for PixelBuffer {}

impl PixelBuffer {
    /// Width and height in pixels.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        let (w, h) = (CVPixelBufferGetWidth(&self.0), CVPixelBufferGetHeight(&self.0));
        (u32::try_from(w).unwrap_or(0), u32::try_from(h).unwrap_or(0))
    }

    /// The IOSurface holding the pixels, for a layer to show.
    #[must_use]
    pub fn surface(&self) -> Option<CFRetained<IOSurfaceRef>> {
        CVPixelBufferGetIOSurface(Some(&self.0))
    }

    /// The pixels copied into tightly packed opaque RGBA rows (for
    /// drawing in software).
    #[must_use]
    pub fn to_rgba(&self) -> Option<(u32, u32, Vec<u8>)> {
        // SAFETY: the decoder asked for `kCVPixelFormatType_32BGRA`.
        unsafe { read_bgra(&self.0) }
    }
}

/// A decoded picture and its presentation time in track units.
pub(crate) struct Picture {
    pub pts: i64,
    pub buffer: PixelBuffer,
}

/// Whether this Mac decodes AV1 in hardware (Apple M3 and later): its
/// supplemental decoder is registered on first use. Chrome on macOS
/// offers AV1 to sites only where the hardware decodes it.
pub fn av1_supported() -> bool {
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        // SAFETY: plain calls with a codec constant; registration is
        // idempotent and thread-safe.
        unsafe { VTRegisterSupplementalVideoDecoderIfAvailable(kCMVideoCodecType_AV1) };
        // SAFETY: as above.
        unsafe { VTIsHardwareDecodeSupported(kCMVideoCodecType_AV1) }
    })
}

/// One H.264 or AV1 stream's decompression session.
pub(crate) struct Decoder {
    session: CFRetained<VTDecompressionSession>,
    format: CFRetained<CMFormatDescription>,
    timescale: i32,
    /// Where the output handler leaves pictures.
    out: Arc<Mutex<Vec<Result<Picture, i32>>>>,
}

impl Decoder {
    /// Whether the GPU decodes: the system picks its media engine.
    #[allow(clippy::unused_self)]
    pub fn on_gpu(&self) -> bool {
        true
    }

    /// A session for the stream with these parameter sets, whose samples
    /// prefix NAL units with `nal_length_size`-byte lengths.
    pub fn new(sps: &[u8], pps: &[u8], nal_length_size: usize, timescale: u32) -> Result<Self, String> {
        let timescale = i32::try_from(timescale).map_err(|_| "timescale out of range")?;
        let (Some(sps_ptr), Some(pps_ptr)) = (NonNull::new(sps.as_ptr().cast_mut()), NonNull::new(pps.as_ptr().cast_mut())) else {
            return Err("empty parameter set".into());
        };
        let pointers = [sps_ptr, pps_ptr];
        let sizes = [sps.len(), pps.len()];
        let mut format: *const CMFormatDescription = null();
        // SAFETY: `pointers` and `sizes` are two-element arrays that
        // outlive the call, each pointer addresses `sizes[i]` readable
        // bytes (the slices), and `format` is a valid out-pointer.
        // CoreMedia copies the parameter sets.
        let status = unsafe {
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                None,
                2,
                NonNull::from(&pointers).cast(),
                NonNull::from(&sizes).cast(),
                i32::try_from(nal_length_size).unwrap_or(4),
                NonNull::from(&mut format),
            )
        };
        let format =
            NonNull::new(format.cast_mut()).filter(|_| status == 0).ok_or_else(|| format!("unsupported H.264 parameters ({status})"))?;
        // SAFETY: the call succeeded, so `format` is a +1 reference we own.
        let format: CFRetained<CMFormatDescription> = unsafe { CFRetained::from_raw(format) };
        Self::session(format, timescale)
    }

    /// A session for an AV1 stream described by the body of its `av1C`
    /// box (AV1 in ISO BMFF §2.3), whose samples are the temporal units'
    /// OBUs as stored.
    pub fn av1(av1c: &[u8], width: u32, height: u32, timescale: u32) -> Result<Self, String> {
        if !av1_supported() {
            return Err("no AV1 decoder".into());
        }
        let timescale = i32::try_from(timescale).map_err(|_| "timescale out of range")?;
        // The sample description's `av1C` atom, as the extension CoreMedia
        // hands the decoder.
        let atom = CFData::from_bytes(av1c);
        let atoms = CFDictionary::<CFString, CFType>::from_slices(&[&CFString::from_static_str("av1C")], &[atom.as_ref()]);
        // SAFETY: an immutable `CFString` constant exported by CoreMedia.
        let key: &CFString = unsafe { kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms };
        let extensions = CFDictionary::<CFString, CFType>::from_slices(&[key], &[atoms.as_ref()]);
        let mut format: *const objc2_core_media::CMVideoFormatDescription = null();
        let (w, h) = (i32::try_from(width).unwrap_or(0), i32::try_from(height).unwrap_or(0));
        // SAFETY: `extensions` is a live dictionary of CF strings to CF
        // objects (CoreMedia deep-copies it); `format` is a valid
        // out-pointer.
        let status = unsafe {
            CMVideoFormatDescriptionCreate(None, kCMVideoCodecType_AV1, w, h, Some(extensions.as_opaque()), NonNull::from(&mut format))
        };
        let format =
            NonNull::new(format.cast_mut()).filter(|_| status == 0).ok_or_else(|| format!("unsupported AV1 parameters ({status})"))?;
        // SAFETY: the call succeeded, so `format` is a +1 reference we own.
        let format: CFRetained<CMFormatDescription> = unsafe { CFRetained::from_raw(format.cast()) };
        Self::session(format, timescale)
    }

    /// A decompression session for streams of `format`.
    fn session(format: CFRetained<CMFormatDescription>, timescale: i32) -> Result<Self, String> {
        // Ask for 32-bit BGRA pictures (converted from the decoder's YUV
        // by VideoToolbox) in IOSurface memory, which a layer shows as it
        // is.
        let pixel_format = CFNumber::new_i32(i32::from_ne_bytes(kCVPixelFormatType_32BGRA.to_ne_bytes()));
        // SAFETY: immutable `CFString` constants exported by CoreVideo.
        let (format_key, surface_key): (&CFString, &CFString) =
            unsafe { (kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferIOSurfacePropertiesKey) };
        let surface_properties = CFDictionary::<CFString, CFType>::from_slices(&[], &[]);
        let attributes = CFDictionary::<CFString, CFType>::from_slices(
            &[format_key, surface_key],
            &[pixel_format.as_ref(), surface_properties.as_ref()],
        );
        let mut session: *mut VTDecompressionSession = null_mut();
        // SAFETY: `format` and `attributes` are live CF objects; a null
        // output callback is allowed when frames are decoded with an
        // output handler (as `decode` does); `session` is a valid
        // out-pointer.
        let status = unsafe {
            VTDecompressionSession::create(None, &format, None, Some(attributes.as_opaque()), null(), NonNull::from(&mut session))
        };
        let session = NonNull::new(session).filter(|_| status == 0).ok_or_else(|| format!("no video decoder ({status})"))?;
        // SAFETY: the call succeeded, so `session` is a +1 reference we own.
        let session: CFRetained<VTDecompressionSession> = unsafe { CFRetained::from_raw(session) };
        Ok(Self { session, format, timescale, out: Arc::default() })
    }

    /// Decodes one sample (length-prefixed NAL units) with these times, in
    /// track units. Returns the picture it completes, if any: a sample can
    /// fail on its own (a damaged picture) without ending the stream.
    /// Without `show` the sample only updates the decoder's references (a
    /// frame before a seek's target): no picture is converted or copied.
    pub fn decode(&mut self, data: &[u8], dts: i64, pts: i64, duration: i64, show: bool) -> Result<Option<Picture>, String> {
        let len = data.len();
        let Some(src) = NonNull::new(data.as_ptr().cast_mut()) else { return Ok(None) };
        let mut block: *mut CMBlockBuffer = null_mut();
        // SAFETY: no memory block is passed, so CoreMedia allocates `len`
        // bytes itself (assured now by the flag); `block` is a valid
        // out-pointer.
        let status = unsafe {
            CMBlockBuffer::create_with_memory_block(
                None,
                null_mut(),
                len,
                None,
                null(),
                0,
                len,
                kCMBlockBufferAssureMemoryNowFlag,
                NonNull::from(&mut block),
            )
        };
        let block = NonNull::new(block).filter(|_| status == 0).ok_or_else(|| format!("no sample buffer ({status})"))?;
        // SAFETY: the call succeeded: a +1 reference we own.
        let block: CFRetained<CMBlockBuffer> = unsafe { CFRetained::from_raw(block) };
        // SAFETY: `src` addresses `len` readable bytes (`data`), and the
        // block buffer holds exactly `len` bytes from offset 0.
        let status = unsafe { CMBlockBuffer::replace_data_bytes(src.cast(), &block, 0, len) };
        if status != 0 {
            return Err(format!("sample copy failed ({status})"));
        }
        let time = |value: i64| CMTime { value, timescale: self.timescale, flags: CMTimeFlags::Valid, epoch: 0 };
        let timing = CMSampleTimingInfo { duration: time(duration), presentationTimeStamp: time(pts), decodeTimeStamp: time(dts) };
        let mut sample: *mut CMSampleBuffer = null_mut();
        // SAFETY: one sample with one timing entry and one size entry, each
        // pointer addressing a single live value; `block` and `format` are
        // live; `sample` is a valid out-pointer.
        let status = unsafe {
            CMSampleBuffer::create_ready(
                None,
                Some(&block),
                Some(&self.format),
                1,
                1,
                &raw const timing,
                1,
                &raw const len,
                NonNull::from(&mut sample),
            )
        };
        let sample = NonNull::new(sample).filter(|_| status == 0).ok_or_else(|| format!("no sample ({status})"))?;
        // SAFETY: the call succeeded: a +1 reference we own.
        let sample: CFRetained<CMSampleBuffer> = unsafe { CFRetained::from_raw(sample) };

        let out = Arc::clone(&self.out);
        let handler = block2::RcBlock::new(
            move |status: i32, _info: VTDecodeInfoFlags, image: *mut CVImageBuffer, pts: CMTime, _duration: CMTime| {
                // SAFETY: VideoToolbox passes a pixel buffer that is valid for
                // the duration of the handler, or null on failure.
                // SAFETY: a non-null image is a live pixel buffer for the
                // duration of the handler; retaining it keeps it past that.
                let picture = if status == 0 && show {
                    NonNull::new(image).map(|img| Picture { pts: pts.value, buffer: PixelBuffer(unsafe { CFRetained::retain(img) }) })
                } else {
                    None
                };
                if let Ok(mut o) = out.lock() {
                    o.push(picture.ok_or(status));
                }
            },
        );
        // SAFETY: `sample` is live; without the asynchronous flag the
        // handler runs before the call returns; `handler` is a live block
        // whose signature matches `VTDecompressionOutputHandler`, and
        // VideoToolbox copies (retains) it.
        let status = unsafe {
            self.session.decode_frame_with_output_handler(
                &sample,
                if show { VTDecodeFrameFlags::empty() } else { VTDecodeFrameFlags::Frame_DoNotOutputFrame },
                null_mut(),
                (&raw const *handler).cast_mut(),
            )
        };
        if status != 0 {
            return Err(format!("decode failed ({status})"));
        }
        // SAFETY: the session is live.
        unsafe { self.session.wait_for_asynchronous_frames() };
        let mut out = self.out.lock().map_err(|_| "decoder poisoned")?;
        match out.pop() {
            Some(Ok(p)) => Ok(Some(p)),
            Some(Err(_)) | None => Ok(None),
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: the session is live; invalidating it ends its work before
        // the last reference goes.
        unsafe { self.session.invalidate() };
    }
}

/// Copies a BGRA pixel buffer into tightly packed RGBA rows.
///
/// # Safety
/// `img` must be a live pixel buffer in `kCVPixelFormatType_32BGRA`.
unsafe fn read_bgra(img: &CVImageBuffer) -> Option<(u32, u32, Vec<u8>)> {
    // SAFETY: `img` is live (the caller's contract); locking for reading
    // makes the base address valid until the matching unlock.
    if unsafe { CVPixelBufferLockBaseAddress(img, CVPixelBufferLockFlags::ReadOnly) } != 0 {
        return None;
    }
    let (w, h) = (CVPixelBufferGetWidth(img), CVPixelBufferGetHeight(img));
    let stride = CVPixelBufferGetBytesPerRow(img);
    // The buffer is locked, so its base address stays valid.
    let base = CVPixelBufferGetBaseAddress(img).cast::<u8>().cast_const();
    let mut rgba = Vec::new();
    if !base.is_null() && stride >= w * 4 {
        rgba = vec![0u8; w * h * 4];
        for (y, out) in rgba.chunks_exact_mut(w * 4).enumerate() {
            // SAFETY: a locked BGRA buffer holds `h` rows of `stride`
            // bytes, each with `w * 4` bytes of pixels.
            let row = unsafe { std::slice::from_raw_parts(base.add(y * stride), w * 4) };
            swizzle_row(row, out);
        }
    }
    // SAFETY: unlocks the lock taken above, with the same flags.
    unsafe { CVPixelBufferUnlockBaseAddress(img, CVPixelBufferLockFlags::ReadOnly) };
    (!rgba.is_empty()).then(|| (u32::try_from(w).ok(), u32::try_from(h).ok())).and_then(|(w, h)| Some((w?, h?, rgba)))
}

/// BGRA pixels to opaque RGBA: one 32-bit word at a time, which the
/// compiler vectorises (byte-wise pushes ran at a fraction of the speed,
/// a large share of the CPU a 1080p video took).
fn swizzle_row(bgra: &[u8], rgba: &mut [u8]) {
    for (src, dst) in bgra.as_chunks::<4>().0.iter().zip(rgba.as_chunks_mut::<4>().0) {
        let p = u32::from_le_bytes(*src);
        let q = (p & 0x0000_ff00) | ((p >> 16) & 0xff) | ((p & 0xff) << 16) | 0xff00_0000;
        *dst = q.to_le_bytes();
    }
}

// The session and format description are thread-safe CF objects, used by
// one thread at a time here (the player's decoding thread owns them).
// SAFETY: VideoToolbox sessions and CoreMedia format descriptions may be
// used from any thread; `Decoder` is moved, never shared.
unsafe impl Send for Decoder {}

#[cfg(test)]
mod tests {
    #[test]
    fn swizzles_bgra_to_opaque_rgba() {
        let mut out = [0u8; 8];
        super::swizzle_row(&[1, 2, 3, 0, 10, 20, 30, 7], &mut out);
        assert_eq!(out, [3, 2, 1, 255, 30, 20, 10, 255]);
    }
}
