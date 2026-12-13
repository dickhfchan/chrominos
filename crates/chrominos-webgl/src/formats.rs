//! GL texture formats on wgpu, and the pixel conversions between them.
//!
//! wgpu has no RGB, luminance or alpha formats, so those are stored as
//! RGBA (`a` 1, `l l l 1`, `0 0 0 a`), which samples as GL does. Packed
//! 16-bit types (4444, 5551, 565) are stored as RGBA8.

use crate::consts::*;
use wgpu::TextureFormat as F;

/// What a GL internal format is stored as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Format {
    pub wgpu: F,
    /// The internal format as GL reports it.
    pub internal: u32,
    /// The client format whose components it keeps (RGBA, RGB, ALPHA, …).
    pub base: u32,
}

/// The GL type a texture's data is uploaded as: which conversion applies.
#[must_use]
pub fn bytes_per_pixel(format: u32, ty: u32) -> Option<usize> {
    let comps = components(format)?;
    Some(match ty {
        UNSIGNED_BYTE | BYTE => comps,
        UNSIGNED_SHORT | SHORT | HALF_FLOAT | HALF_FLOAT_OES => comps * 2,
        UNSIGNED_INT | INT | FLOAT => comps * 4,
        UNSIGNED_SHORT_4_4_4_4 | UNSIGNED_SHORT_5_5_5_1 | UNSIGNED_SHORT_5_6_5 => 2,
        UNSIGNED_INT_2_10_10_10_REV | UNSIGNED_INT_10F_11F_11F_REV | UNSIGNED_INT_5_9_9_9_REV | UNSIGNED_INT_24_8 => 4,
        FLOAT_32_UNSIGNED_INT_24_8_REV => 8,
        _ => return None,
    })
}

/// The number of components of a client format.
#[must_use]
pub fn components(format: u32) -> Option<usize> {
    Some(match format {
        RGBA | RGBA_INTEGER => 4,
        RGB | RGB_INTEGER => 3,
        RG | RG_INTEGER | LUMINANCE_ALPHA => 2,
        RED | RED_INTEGER | LUMINANCE | ALPHA | DEPTH_COMPONENT => 1,
        DEPTH_STENCIL => 1,
        _ => return None,
    })
}

/// Resolves `texImage`'s (internalformat, format, type) to a stored
/// format, or the GL error.
pub fn resolve(internal: u32, format: u32, ty: u32, webgl2: bool, ext: &Ext) -> Result<Format, u32> {
    let f = |wgpu, base| Ok(Format { wgpu, internal, base });
    // Unsized formats: internalformat equals format.
    if internal == format || (!webgl2 && internal != format && matches!(internal, RGBA | RGB | LUMINANCE | LUMINANCE_ALPHA | ALPHA | DEPTH_COMPONENT | DEPTH_STENCIL)) {
        if internal != format {
            return Err(INVALID_OPERATION);
        }
        // A type WebGL 1 doesn't have (an extension's, not enabled) is an
        // unknown enum; a known one that doesn't go with the format is not.
        let known = matches!(ty, UNSIGNED_BYTE | UNSIGNED_SHORT_5_6_5 | UNSIGNED_SHORT_4_4_4_4 | UNSIGNED_SHORT_5_5_5_1)
            || (ty == FLOAT && ext.texture_float)
            || (ty == HALF_FLOAT_OES && ext.texture_half_float)
            || (matches!(ty, UNSIGNED_SHORT | UNSIGNED_INT | UNSIGNED_INT_24_8) && ext.depth_texture);
        if !webgl2 && !known {
            return Err(INVALID_ENUM);
        }
        return match (format, ty) {
            (RGBA | RGB | LUMINANCE | LUMINANCE_ALPHA | ALPHA, UNSIGNED_BYTE) => f(F::Rgba8Unorm, format),
            (RGBA, UNSIGNED_SHORT_4_4_4_4 | UNSIGNED_SHORT_5_5_5_1) | (RGB, UNSIGNED_SHORT_5_6_5) => f(F::Rgba8Unorm, format),
            (RGBA | RGB | LUMINANCE | LUMINANCE_ALPHA | ALPHA, FLOAT) if webgl2 || ext.texture_float => f(F::Rgba32Float, format),
            (RGBA | RGB | LUMINANCE | LUMINANCE_ALPHA | ALPHA, HALF_FLOAT_OES) if !webgl2 && ext.texture_half_float => f(F::Rgba16Float, format),
            (RGBA | RGB | LUMINANCE | LUMINANCE_ALPHA | ALPHA, HALF_FLOAT) if webgl2 => f(F::Rgba16Float, format),
            (DEPTH_COMPONENT, UNSIGNED_SHORT | UNSIGNED_INT) if webgl2 || ext.depth_texture => f(F::Depth32Float, format),
            (DEPTH_STENCIL, UNSIGNED_INT_24_8) if webgl2 || ext.depth_texture => f(F::Depth24PlusStencil8, format),
            (SRGB_ALPHA_EXT | SRGB_EXT, UNSIGNED_BYTE) if !webgl2 && ext.srgb => f(F::Rgba8UnormSrgb, format),
            (RGBA | RGB | LUMINANCE | LUMINANCE_ALPHA | ALPHA | DEPTH_COMPONENT | DEPTH_STENCIL, _) => Err(INVALID_OPERATION),
            _ => Err(INVALID_ENUM),
        };
    }
    if !webgl2 {
        return Err(INVALID_ENUM);
    }
    let (wgpu, base, types): (F, u32, &[u32]) = match internal {
        R8 => (F::R8Unorm, RED, &[UNSIGNED_BYTE]),
        R8_SNORM => (F::R8Snorm, RED, &[BYTE]),
        RG8 => (F::Rg8Unorm, RG, &[UNSIGNED_BYTE]),
        RG8_SNORM => (F::Rg8Snorm, RG, &[BYTE]),
        RGB8 => (F::Rgba8Unorm, RGB, &[UNSIGNED_BYTE]),
        RGB8_SNORM => (F::Rgba8Snorm, RGB, &[BYTE]),
        RGB565 => (F::Rgba8Unorm, RGB, &[UNSIGNED_BYTE, UNSIGNED_SHORT_5_6_5]),
        RGBA4 => (F::Rgba8Unorm, RGBA, &[UNSIGNED_BYTE, UNSIGNED_SHORT_4_4_4_4]),
        RGB5_A1 => (F::Rgba8Unorm, RGBA, &[UNSIGNED_BYTE, UNSIGNED_SHORT_5_5_5_1, UNSIGNED_INT_2_10_10_10_REV]),
        RGBA8 => (F::Rgba8Unorm, RGBA, &[UNSIGNED_BYTE]),
        RGBA8_SNORM => (F::Rgba8Snorm, RGBA, &[BYTE]),
        RGB10_A2 => (F::Rgb10a2Unorm, RGBA, &[UNSIGNED_INT_2_10_10_10_REV]),
        SRGB8 => (F::Rgba8UnormSrgb, RGB, &[UNSIGNED_BYTE]),
        SRGB8_ALPHA8 => (F::Rgba8UnormSrgb, RGBA, &[UNSIGNED_BYTE]),
        R16F => (F::R16Float, RED, &[HALF_FLOAT, FLOAT]),
        RG16F => (F::Rg16Float, RG, &[HALF_FLOAT, FLOAT]),
        RGB16F => (F::Rgba16Float, RGB, &[HALF_FLOAT, FLOAT]),
        RGBA16F => (F::Rgba16Float, RGBA, &[HALF_FLOAT, FLOAT]),
        R32F => (F::R32Float, RED, &[FLOAT]),
        RG32F => (F::Rg32Float, RG, &[FLOAT]),
        RGB32F => (F::Rgba32Float, RGB, &[FLOAT]),
        RGBA32F => (F::Rgba32Float, RGBA, &[FLOAT]),
        R11F_G11F_B10F => (F::Rg11b10Ufloat, RGB, &[UNSIGNED_INT_10F_11F_11F_REV, HALF_FLOAT, FLOAT]),
        RGB9_E5 => (F::Rgb9e5Ufloat, RGB, &[UNSIGNED_INT_5_9_9_9_REV, HALF_FLOAT, FLOAT]),
        R8UI => (F::R8Uint, RED_INTEGER, &[UNSIGNED_BYTE]),
        R8I => (F::R8Sint, RED_INTEGER, &[BYTE]),
        R16UI => (F::R16Uint, RED_INTEGER, &[UNSIGNED_SHORT]),
        R16I => (F::R16Sint, RED_INTEGER, &[SHORT]),
        R32UI => (F::R32Uint, RED_INTEGER, &[UNSIGNED_INT]),
        R32I => (F::R32Sint, RED_INTEGER, &[INT]),
        RG8UI => (F::Rg8Uint, RG_INTEGER, &[UNSIGNED_BYTE]),
        RG8I => (F::Rg8Sint, RG_INTEGER, &[BYTE]),
        RG16UI => (F::Rg16Uint, RG_INTEGER, &[UNSIGNED_SHORT]),
        RG16I => (F::Rg16Sint, RG_INTEGER, &[SHORT]),
        RG32UI => (F::Rg32Uint, RG_INTEGER, &[UNSIGNED_INT]),
        RG32I => (F::Rg32Sint, RG_INTEGER, &[INT]),
        RGBA8UI | RGB8UI => (F::Rgba8Uint, if internal == RGB8UI { RGB_INTEGER } else { RGBA_INTEGER }, &[UNSIGNED_BYTE]),
        RGBA8I | RGB8I => (F::Rgba8Sint, if internal == RGB8I { RGB_INTEGER } else { RGBA_INTEGER }, &[BYTE]),
        RGBA16UI | RGB16UI => (F::Rgba16Uint, if internal == RGB16UI { RGB_INTEGER } else { RGBA_INTEGER }, &[UNSIGNED_SHORT]),
        RGBA16I | RGB16I => (F::Rgba16Sint, if internal == RGB16I { RGB_INTEGER } else { RGBA_INTEGER }, &[SHORT]),
        RGBA32UI | RGB32UI => (F::Rgba32Uint, if internal == RGB32UI { RGB_INTEGER } else { RGBA_INTEGER }, &[UNSIGNED_INT]),
        RGBA32I | RGB32I => (F::Rgba32Sint, if internal == RGB32I { RGB_INTEGER } else { RGBA_INTEGER }, &[INT]),
        RGB10_A2UI => (F::Rgb10a2Uint, RGBA_INTEGER, &[UNSIGNED_INT_2_10_10_10_REV]),
        DEPTH_COMPONENT16 => (F::Depth16Unorm, DEPTH_COMPONENT, &[UNSIGNED_SHORT, UNSIGNED_INT]),
        DEPTH_COMPONENT24 => (F::Depth24Plus, DEPTH_COMPONENT, &[UNSIGNED_INT]),
        DEPTH_COMPONENT32F => (F::Depth32Float, DEPTH_COMPONENT, &[FLOAT]),
        DEPTH24_STENCIL8 => (F::Depth24PlusStencil8, DEPTH_STENCIL, &[UNSIGNED_INT_24_8]),
        DEPTH32F_STENCIL8 => (F::Depth32FloatStencil8, DEPTH_STENCIL, &[FLOAT_32_UNSIGNED_INT_24_8_REV]),
        _ => return Err(INVALID_VALUE),
    };
    if format != base && !(base == RGB && format == RGB) {
        return Err(INVALID_OPERATION);
    }
    if !types.contains(&ty) {
        return Err(INVALID_OPERATION);
    }
    f(wgpu, base)
}

/// The stored format for a sized internal format alone (`texStorage`,
/// `renderbufferStorage`), or `None` if invalid.
#[must_use]
pub fn sized(internal: u32, webgl2: bool, ext: &Ext) -> Option<Format> {
    let fmt = |wgpu, base| Some(Format { wgpu, internal, base });
    match internal {
        RGBA4 | RGB5_A1 | RGBA8 => fmt(F::Rgba8Unorm, RGBA),
        RGB565 | RGB8 => fmt(F::Rgba8Unorm, RGB),
        DEPTH_COMPONENT16 => fmt(F::Depth16Unorm, DEPTH_COMPONENT),
        STENCIL_INDEX8 => fmt(F::Stencil8, STENCIL_INDEX8),
        DEPTH_STENCIL if !webgl2 => fmt(F::Depth24PlusStencil8, DEPTH_STENCIL),
        SRGB8_ALPHA8 if webgl2 || ext.srgb => fmt(F::Rgba8UnormSrgb, RGBA),
        RGBA32F_EXT if !webgl2 && ext.color_buffer_float => fmt(F::Rgba32Float, RGBA),
        RGBA16F_EXT if !webgl2 && ext.color_buffer_half_float => fmt(F::Rgba16Float, RGBA),
        _ if !webgl2 => None,
        _ => {
            let ty = match internal {
                R8 | RG8 | RGB8 | RGBA8 | SRGB8 | SRGB8_ALPHA8 | R8UI | RG8UI | RGBA8UI | RGB8UI => UNSIGNED_BYTE,
                R8_SNORM | RG8_SNORM | RGB8_SNORM | RGBA8_SNORM | R8I | RG8I | RGBA8I | RGB8I => BYTE,
                R16F | RG16F | RGB16F | RGBA16F => HALF_FLOAT,
                R32F | RG32F | RGB32F | RGBA32F | DEPTH_COMPONENT32F => FLOAT,
                R11F_G11F_B10F => UNSIGNED_INT_10F_11F_11F_REV,
                RGB9_E5 => UNSIGNED_INT_5_9_9_9_REV,
                R16UI | RG16UI | RGBA16UI | RGB16UI | DEPTH_COMPONENT16 => UNSIGNED_SHORT,
                R16I | RG16I | RGBA16I | RGB16I => SHORT,
                R32UI | RG32UI | RGBA32UI | RGB32UI | DEPTH_COMPONENT24 => UNSIGNED_INT,
                R32I | RG32I | RGBA32I | RGB32I => INT,
                RGB10_A2 | RGB10_A2UI => UNSIGNED_INT_2_10_10_10_REV,
                DEPTH24_STENCIL8 => UNSIGNED_INT_24_8,
                DEPTH32F_STENCIL8 => FLOAT_32_UNSIGNED_INT_24_8_REV,
                RGB565 => UNSIGNED_SHORT_5_6_5,
                RGBA4 => UNSIGNED_SHORT_4_4_4_4,
                RGB5_A1 => UNSIGNED_SHORT_5_5_5_1,
                _ => return None,
            };
            let base = base_of(internal)?;
            resolve(internal, base, ty, true, ext).ok()
        }
    }
}

/// The client format a sized internal format goes with.
fn base_of(internal: u32) -> Option<u32> {
    Some(match internal {
        R8 | R8_SNORM | R16F | R32F => RED,
        RG8 | RG8_SNORM | RG16F | RG32F => RG,
        RGB8 | RGB8_SNORM | SRGB8 | RGB565 | R11F_G11F_B10F | RGB9_E5 | RGB16F | RGB32F => RGB,
        RGBA8 | RGBA8_SNORM | SRGB8_ALPHA8 | RGB5_A1 | RGBA4 | RGB10_A2 | RGBA16F | RGBA32F => RGBA,
        R8UI | R8I | R16UI | R16I | R32UI | R32I => RED_INTEGER,
        RG8UI | RG8I | RG16UI | RG16I | RG32UI | RG32I => RG_INTEGER,
        RGB8UI | RGB8I | RGB16UI | RGB16I | RGB32UI | RGB32I => RGB_INTEGER,
        RGBA8UI | RGBA8I | RGBA16UI | RGBA16I | RGBA32UI | RGBA32I | RGB10_A2UI => RGBA_INTEGER,
        DEPTH_COMPONENT16 | DEPTH_COMPONENT24 | DEPTH_COMPONENT32F => DEPTH_COMPONENT,
        DEPTH24_STENCIL8 | DEPTH32F_STENCIL8 => DEPTH_STENCIL,
        _ => return None,
    })
}

/// The extensions a context has enabled that change what is valid.
#[derive(Clone, Copy, Debug, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct Ext {
    pub texture_float: bool,
    pub texture_half_float: bool,
    pub depth_texture: bool,
    pub srgb: bool,
    pub color_buffer_float: bool,
    pub color_buffer_half_float: bool,
    pub element_index_uint: bool,
    pub float_linear: bool,
    pub half_float_linear: bool,
    pub anisotropic: bool,
    pub instanced: bool,
    pub vao: bool,
    pub draw_buffers: bool,
    pub blend_minmax: bool,
    pub frag_depth: bool,
    pub derivatives: bool,
    pub lod: bool,
}

/// Whether a stored format is a depth or stencil format.
#[must_use]
pub fn is_depth(f: F) -> bool {
    matches!(f, F::Depth16Unorm | F::Depth24Plus | F::Depth24PlusStencil8 | F::Depth32Float | F::Depth32FloatStencil8 | F::Stencil8)
}

/// What a stored format samples as: 0 float, 1 signed, 2 unsigned.
#[must_use]
pub fn sample_kind(f: F) -> u8 {
    match f.sample_type(None, None) {
        Some(wgpu::TextureSampleType::Sint) => 1,
        Some(wgpu::TextureSampleType::Uint) => 2,
        _ => 0,
    }
}

/// Bytes per texel of a stored (color) format.
#[must_use]
pub fn texel_size(f: F) -> u32 {
    f.block_copy_size(None).unwrap_or(4)
}

fn half_to_f32(h: u16) -> f32 {
    let s = u32::from(h >> 15) << 31;
    let e = (h >> 10) & 0x1f;
    let m = u32::from(h & 0x3ff);
    let bits = if e == 0 {
        if m == 0 {
            s
        } else {
            // Subnormal.
            #[allow(clippy::cast_precision_loss)]
            let v = m as f32 / 1024.0 / 16384.0;
            return if s != 0 { -v } else { v };
        }
    } else if e == 31 {
        s | 0x7f80_0000 | (m << 13)
    } else {
        s | ((u32::from(e) + 112) << 23) | (m << 13)
    };
    f32::from_bits(bits)
}

/// f32 to half, rounding to nearest.
#[must_use]
pub fn f32_to_half(v: f32) -> u16 {
    let b = v.to_bits();
    let s = ((b >> 16) & 0x8000) as u16;
    let e = ((b >> 23) & 0xff) as i32;
    let m = b & 0x7f_ffff;
    if e == 255 {
        return s | 0x7c00 | if m != 0 { 0x200 } else { 0 };
    }
    let e2 = e - 127 + 15;
    if e2 >= 31 {
        return s | 0x7c00;
    }
    if e2 <= 0 {
        if e2 < -10 {
            return s;
        }
        let m = m | 0x80_0000;
        let shift = u32::try_from(14 - e2).unwrap_or(31);
        let half = (m >> shift) as u16;
        let round = (m >> (shift - 1)) & 1;
        return s | (half + round as u16);
    }
    let half = s | ((e2 as u16) << 10) | ((m >> 13) as u16);
    if m & 0x1000 != 0 { half + 1 } else { half }
}

/// Reads GL client pixel data (`format`/`type`) as RGBA floats (normalized
/// types to 0..1, integer types as their values), applying the format's
/// component rules (RGB: alpha 1; LUMINANCE: l l l 1; ALPHA: 0 0 0 a).
#[allow(clippy::too_many_lines, clippy::cast_precision_loss)]
#[must_use]
pub fn decode(px: &[u8], format: u32, ty: u32) -> [f64; 4] {
    let comps = components(format).unwrap_or(4);
    let mut c = [0.0f64; 4];
    let rd16 = |i: usize| u16::from_le_bytes([px[i], px[i + 1]]);
    let rd32 = |i: usize| u32::from_le_bytes([px[i], px[i + 1], px[i + 2], px[i + 3]]);
    let integer = matches!(format, RED_INTEGER | RG_INTEGER | RGB_INTEGER | RGBA_INTEGER);
    match ty {
        UNSIGNED_SHORT_4_4_4_4 => {
            let v = rd16(0);
            return [f64::from(v >> 12) / 15.0, f64::from((v >> 8) & 15) / 15.0, f64::from((v >> 4) & 15) / 15.0, f64::from(v & 15) / 15.0];
        }
        UNSIGNED_SHORT_5_5_5_1 => {
            let v = rd16(0);
            return [f64::from(v >> 11) / 31.0, f64::from((v >> 6) & 31) / 31.0, f64::from((v >> 1) & 31) / 31.0, f64::from(v & 1)];
        }
        UNSIGNED_SHORT_5_6_5 => {
            let v = rd16(0);
            return [f64::from(v >> 11) / 31.0, f64::from((v >> 5) & 63) / 63.0, f64::from(v & 31) / 31.0, 1.0];
        }
        UNSIGNED_INT_2_10_10_10_REV => {
            let v = rd32(0);
            let n = |x: u32, max: f64| if integer { f64::from(x) } else { f64::from(x) / max };
            return [n(v & 1023, 1023.0), n((v >> 10) & 1023, 1023.0), n((v >> 20) & 1023, 1023.0), n(v >> 30, 3.0)];
        }
        _ => {}
    }
    for (i, slot) in c.iter_mut().enumerate().take(comps) {
        *slot = match ty {
            UNSIGNED_BYTE => {
                let v = f64::from(px[i]);
                if integer { v } else { v / 255.0 }
            }
            BYTE => {
                let v = f64::from(px[i] as i8);
                if integer { v } else { (v / 127.0).max(-1.0) }
            }
            UNSIGNED_SHORT => {
                let v = f64::from(rd16(i * 2));
                if integer || format == DEPTH_COMPONENT { if integer { v } else { v / 65535.0 } } else { v / 65535.0 }
            }
            SHORT => f64::from(rd16(i * 2) as i16),
            UNSIGNED_INT => {
                let v = f64::from(rd32(i * 4));
                if format == DEPTH_COMPONENT { v / 4_294_967_295.0 } else { v }
            }
            INT => f64::from(rd32(i * 4) as i32),
            FLOAT => f64::from(f32::from_bits(rd32(i * 4))),
            HALF_FLOAT | HALF_FLOAT_OES => f64::from(half_to_f32(rd16(i * 2))),
            _ => 0.0,
        };
    }
    project(c, format)
}

/// Applies a client format's component rules to RGBA.
#[must_use]
pub fn project(c: [f64; 4], format: u32) -> [f64; 4] {
    match format {
        RGBA | RGBA_INTEGER | SRGB_ALPHA_EXT => c,
        RGB | RGB_INTEGER | SRGB_EXT => [c[0], c[1], c[2], 1.0],
        RG | RG_INTEGER => [c[0], c[1], 0.0, 1.0],
        RED | RED_INTEGER | DEPTH_COMPONENT => [c[0], 0.0, 0.0, 1.0],
        LUMINANCE => [c[0], c[0], c[0], 1.0],
        LUMINANCE_ALPHA => [c[0], c[0], c[0], c[1]],
        ALPHA => [0.0, 0.0, 0.0, c[0]],
        _ => c,
    }
}

/// Writes RGBA values as one texel of a stored format.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn encode(c: [f64; 4], f: F, out: &mut Vec<u8>) {
    let un8 = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let sn8 = |v: f64| ((v.clamp(-1.0, 1.0) * 127.0).round() as i8) as u8;
    match f {
        F::Rgba8Unorm | F::Rgba8UnormSrgb => out.extend(c.map(un8)),
        F::Rgba8Snorm => out.extend(c.map(sn8)),
        F::R8Unorm => out.push(un8(c[0])),
        F::R8Snorm => out.push(sn8(c[0])),
        F::Rg8Unorm => out.extend([un8(c[0]), un8(c[1])]),
        F::Rg8Snorm => out.extend([sn8(c[0]), sn8(c[1])]),
        F::R16Float => out.extend(f32_to_half(c[0] as f32).to_le_bytes()),
        F::Rg16Float => c[..2].iter().for_each(|v| out.extend(f32_to_half(*v as f32).to_le_bytes())),
        F::Rgba16Float => c.iter().for_each(|v| out.extend(f32_to_half(*v as f32).to_le_bytes())),
        F::R32Float => out.extend((c[0] as f32).to_le_bytes()),
        F::Rg32Float => c[..2].iter().for_each(|v| out.extend((*v as f32).to_le_bytes())),
        F::Rgba32Float => c.iter().for_each(|v| out.extend((*v as f32).to_le_bytes())),
        F::Rgb10a2Unorm => {
            let q = |v: f64, m: f64| (v.clamp(0.0, 1.0) * m).round() as u32;
            out.extend((q(c[0], 1023.0) | q(c[1], 1023.0) << 10 | q(c[2], 1023.0) << 20 | q(c[3], 3.0) << 30).to_le_bytes());
        }
        F::Rgb10a2Uint => {
            let q = |v: f64, m: u32| (v.max(0.0) as u32).min(m);
            out.extend((q(c[0], 1023) | q(c[1], 1023) << 10 | q(c[2], 1023) << 20 | q(c[3], 3) << 30).to_le_bytes());
        }
        F::R8Uint => out.push(c[0] as u8),
        F::Rg8Uint => out.extend([c[0] as u8, c[1] as u8]),
        F::Rgba8Uint => out.extend(c.map(|v| v as u8)),
        F::R8Sint => out.push(c[0] as i8 as u8),
        F::Rg8Sint => out.extend([c[0] as i8 as u8, c[1] as i8 as u8]),
        F::Rgba8Sint => out.extend(c.map(|v| v as i8 as u8)),
        F::R16Uint => out.extend((c[0] as u16).to_le_bytes()),
        F::Rg16Uint => c[..2].iter().for_each(|v| out.extend((*v as u16).to_le_bytes())),
        F::Rgba16Uint => c.iter().for_each(|v| out.extend((*v as u16).to_le_bytes())),
        F::R16Sint => out.extend((c[0] as i16).to_le_bytes()),
        F::Rg16Sint => c[..2].iter().for_each(|v| out.extend((*v as i16).to_le_bytes())),
        F::Rgba16Sint => c.iter().for_each(|v| out.extend((*v as i16).to_le_bytes())),
        F::R32Uint => out.extend((c[0] as u32).to_le_bytes()),
        F::Rg32Uint => c[..2].iter().for_each(|v| out.extend((*v as u32).to_le_bytes())),
        F::Rgba32Uint => c.iter().for_each(|v| out.extend((*v as u32).to_le_bytes())),
        F::R32Sint => out.extend((c[0] as i32).to_le_bytes()),
        F::Rg32Sint => c[..2].iter().for_each(|v| out.extend((*v as i32).to_le_bytes())),
        F::Rgba32Sint => c.iter().for_each(|v| out.extend((*v as i32).to_le_bytes())),
        F::Depth16Unorm => out.extend(((c[0].clamp(0.0, 1.0) * 65535.0).round() as u16).to_le_bytes()),
        F::Depth32Float => out.extend((c[0] as f32).to_le_bytes()),
        _ => out.extend([0u8; 4]),
    }
}

/// Reads one texel of a stored format back as RGBA (normalized or float
/// values; integer values for integer formats).
#[allow(clippy::cast_precision_loss)]
#[must_use]
pub fn decode_texel(px: &[u8], f: F) -> [f64; 4] {
    let rd16 = |i: usize| u16::from_le_bytes([px[i], px[i + 1]]);
    let rd32 = |i: usize| u32::from_le_bytes([px[i], px[i + 1], px[i + 2], px[i + 3]]);
    let fl = |i: usize| f64::from(f32::from_bits(rd32(i)));
    let hf = |i: usize| f64::from(half_to_f32(rd16(i)));
    match f {
        F::Rgba8Unorm | F::Rgba8UnormSrgb => [0, 1, 2, 3].map(|i| f64::from(px[i]) / 255.0),
        F::R8Unorm => [f64::from(px[0]) / 255.0, 0.0, 0.0, 1.0],
        F::Rg8Unorm => [f64::from(px[0]) / 255.0, f64::from(px[1]) / 255.0, 0.0, 1.0],
        F::R16Float => [hf(0), 0.0, 0.0, 1.0],
        F::Rg16Float => [hf(0), hf(2), 0.0, 1.0],
        F::Rgba16Float => [hf(0), hf(2), hf(4), hf(6)],
        F::R32Float => [fl(0), 0.0, 0.0, 1.0],
        F::Rg32Float => [fl(0), fl(4), 0.0, 1.0],
        F::Rgba32Float => [fl(0), fl(4), fl(8), fl(12)],
        F::Rgba8Uint => [0, 1, 2, 3].map(|i| f64::from(px[i])),
        F::Rgba8Sint => [0, 1, 2, 3].map(|i| f64::from(px[i] as i8)),
        F::R32Uint => [f64::from(rd32(0)), 0.0, 0.0, 1.0],
        F::R32Sint => [f64::from(rd32(0) as i32), 0.0, 0.0, 1.0],
        F::Rgba32Uint => [0, 4, 8, 12].map(|i| f64::from(rd32(i))),
        F::Rgba32Sint => [0, 4, 8, 12].map(|i| f64::from(rd32(i) as i32)),
        F::Rgba16Uint => [0, 2, 4, 6].map(|i| f64::from(rd16(i))),
        F::Rgba16Sint => [0, 2, 4, 6].map(|i| f64::from(rd16(i) as i16)),
        F::Rgb10a2Unorm => {
            let v = rd32(0);
            [f64::from(v & 1023) / 1023.0, f64::from((v >> 10) & 1023) / 1023.0, f64::from((v >> 20) & 1023) / 1023.0, f64::from(v >> 30) / 3.0]
        }
        _ => [0.0, 0.0, 0.0, 1.0],
    }
}

/// Encodes RGBA values as GL client pixel data for `readPixels`.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn encode_client(c: [f64; 4], format: u32, ty: u32, out: &mut Vec<u8>) {
    let comps: &[usize] = match format {
        RGBA | RGBA_INTEGER => &[0, 1, 2, 3],
        RGB | RGB_INTEGER => &[0, 1, 2],
        RG | RG_INTEGER => &[0, 1],
        RED | RED_INTEGER => &[0],
        ALPHA => &[3],
        _ => &[0, 1, 2, 3],
    };
    for &i in comps {
        let v = c[i];
        match ty {
            UNSIGNED_BYTE => out.push(if format == RGBA_INTEGER || format == RGB_INTEGER || format == RG_INTEGER || format == RED_INTEGER { v as u8 } else { (v.clamp(0.0, 1.0) * 255.0).round() as u8 }),
            FLOAT => out.extend((v as f32).to_le_bytes()),
            HALF_FLOAT | HALF_FLOAT_OES => out.extend(f32_to_half(v as f32).to_le_bytes()),
            INT => out.extend((v as i32).to_le_bytes()),
            UNSIGNED_INT => out.extend((v as u32).to_le_bytes()),
            _ => out.push(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats_round_trip() {
        for v in [0.0f32, 1.0, -2.5, 0.333, 65504.0, 1e-5] {
            let h = f32_to_half(v);
            assert!((half_to_f32(h) - v).abs() <= v.abs() * 1e-3 + 1e-7, "{v}");
        }
    }

    #[test]
    fn formats_resolve_as_gl() {
        let e = Ext { texture_float: true, ..Ext::default() };
        assert_eq!(resolve(RGB, RGB, UNSIGNED_BYTE, false, &e).unwrap().wgpu, F::Rgba8Unorm);
        assert_eq!(resolve(RGBA, RGBA, FLOAT, false, &e).unwrap().wgpu, F::Rgba32Float);
        assert_eq!(resolve(RGBA, RGB, UNSIGNED_BYTE, false, &e), Err(INVALID_OPERATION));
        // FLOAT without OES_texture_float is an unknown type, as in Chrome.
        assert_eq!(resolve(RGBA, RGBA, FLOAT, false, &Ext::default()), Err(INVALID_ENUM));
        assert_eq!(resolve(R8, RED, UNSIGNED_BYTE, true, &e).unwrap().wgpu, F::R8Unorm);
        assert_eq!(resolve(RGBA16F, RGBA, FLOAT, true, &e).unwrap().wgpu, F::Rgba16Float);
        assert_eq!(resolve(R8, RGBA, UNSIGNED_BYTE, true, &e), Err(INVALID_OPERATION));
        assert_eq!(decode(&[255, 0], LUMINANCE_ALPHA, UNSIGNED_BYTE), [1.0, 1.0, 1.0, 0.0]);
        assert_eq!(decode(&[0xff, 0xff], RGB, UNSIGNED_SHORT_5_6_5), [1.0, 1.0, 1.0, 1.0]);
    }
}
