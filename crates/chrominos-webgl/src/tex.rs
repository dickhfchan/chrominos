//! Textures, framebuffers, renderbuffers, samplers, queries, sync
//! objects and `readPixels`.

use crate::consts::*;
use crate::context::{Attachment, Context, FboObj, GpuTex, Level, RbObj, SamplerParams, TexObj, Value, latin1};
use crate::draw::{SLOT_DEPTH, SLOT_FLOAT, SLOT_SINT, SLOT_UINT, SLOT_UNFILTERABLE, dim_index};
use crate::formats::{self, Format};
use crate::glsl;
use wgpu::TextureFormat as F;

/// The read framebuffer's colour image: texture, its format, mip level,
/// layer, width, height and GL format.
type ReadSource = (wgpu::Texture, F, u32, u32, u32, u32, Format);

/// A DOM image's pixels: RGBA8, not premultiplied, top row first.
pub struct DomPixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl TexObj {
    pub(crate) fn level(&self, face: usize, level: u32) -> Option<Level> {
        self.levels.get(face)?.get(level as usize).copied().flatten()
    }
}

fn is_pot(v: u32) -> bool {
    v.is_power_of_two()
}

/// The target a `texImage2D` target binds through, and its face.
fn face_of(target: u32) -> Option<(u32, usize)> {
    match target {
        TEXTURE_2D => Some((TEXTURE_2D, 0)),
        TEXTURE_3D => Some((TEXTURE_3D, 0)),
        TEXTURE_2D_ARRAY => Some((TEXTURE_2D_ARRAY, 0)),
        t if (TEXTURE_CUBE_MAP_POSITIVE_X..=TEXTURE_CUBE_MAP_NEGATIVE_Z).contains(&t) => Some((TEXTURE_CUBE_MAP, (t - TEXTURE_CUBE_MAP_POSITIVE_X) as usize)),
        _ => None,
    }
}

fn mip_count(w: u32, h: u32, d: u32) -> u32 {
    32 - w.max(h).max(d).max(1).leading_zeros()
}

fn renderable(f: F) -> bool {
    f.guaranteed_format_features(wgpu::Features::empty()).allowed_usages.contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
}

impl Context {
    fn tex_index(&self, target: u32) -> Option<usize> {
        Some(match target {
            TEXTURE_2D => 0,
            TEXTURE_CUBE_MAP => 1,
            TEXTURE_3D if self.webgl2 => 2,
            TEXTURE_2D_ARRAY if self.webgl2 => 3,
            _ => return None,
        })
    }

    /// The texture bound to `target` on the active unit, or the error.
    fn bound_texture(&mut self, target: u32) -> Option<u32> {
        let Some(i) = self.tex_index(target) else {
            self.err(INVALID_ENUM);
            return None;
        };
        let id = self.s.units[self.s.active_texture as usize][i];
        if id == 0 {
            self.err(INVALID_OPERATION);
            return None;
        }
        Some(id)
    }

    /// Makes the GPU texture hold a `w`×`h`×`d` image at `level` in
    /// `fmt`, recreating it when the shape or format changed.
    fn realize(&mut self, id: u32, level: u32, w: u32, h: u32, d: u32, fmt: F) {
        let t = self.textures.get_mut(&id).unwrap_or_else(|| unreachable!());
        let three_d = t.target == TEXTURE_3D;
        let cube = t.target == TEXTURE_CUBE_MAP;
        let (w0, h0) = ((w << level).max(1), (h << level).max(1));
        let d0 = if three_d { (d << level).max(1) } else { d.max(1) };
        if let Some(g) = &t.gpu {
            let lw = (g.w >> level).max(1);
            let lh = (g.h >> level).max(1);
            let ld = if three_d { (g.layers >> level).max(1) } else { g.layers };
            if g.fmt == fmt && level < g.mips && lw == w && lh == h && (ld == d || cube) {
                return;
            }
        }
        let mips = t.immutable.unwrap_or_else(|| mip_count(w0, h0, if three_d { d0 } else { 1 }));
        let layers = if cube { 6 } else { d0 };
        let mut usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC;
        if renderable(fmt) {
            usage |= wgpu::TextureUsages::RENDER_ATTACHMENT;
        }
        let tex = self.g.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("webgl texture"),
            size: wgpu::Extent3d { width: w0, height: h0, depth_or_array_layers: layers },
            mip_level_count: mips,
            sample_count: 1,
            dimension: if three_d { wgpu::TextureDimension::D3 } else { wgpu::TextureDimension::D2 },
            format: fmt,
            usage,
            view_formats: &[],
        });
        // Levels already defined that no longer fit are dropped.
        for face in &mut t.levels {
            for (l, lv) in face.iter_mut().enumerate() {
                if let Some(x) = lv {
                    let fits = x.fmt.wgpu == fmt && x.w == (w0 >> l).max(1) && x.h == (h0 >> l).max(1);
                    if !fits && l as u32 != level {
                        *lv = None;
                    }
                }
            }
        }
        t.gpu = Some(GpuTex { tex, fmt, w: w0, h: h0, layers, mips });
        self.epoch += 1;
    }

    /// Writes texels (in the stored format) into a level's region.
    #[allow(clippy::too_many_arguments)]
    fn write_texels(&mut self, id: u32, level: u32, layer: u32, x: u32, y: u32, z: u32, w: u32, h: u32, d: u32, data: &[u8]) {
        let Some(g) = self.textures.get(&id).and_then(|t| t.gpu.as_ref()) else { return };
        if formats::is_depth(g.fmt) && !matches!(g.fmt, F::Depth16Unorm) {
            // wgpu can't upload to these depth formats; they start zeroed.
            return;
        }
        if w == 0 || h == 0 || d == 0 {
            return;
        }
        let bpp = formats::texel_size(g.fmt);
        let tex = g.tex.clone();
        self.flush_gpu();
        self.g.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: level, origin: wgpu::Origin3d { x, y, z: z + layer }, aspect: wgpu::TextureAspect::All },
            data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * bpp), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: d },
        );
    }

    /// Converts client pixel data to the stored format, applying the
    /// unpack state. `None` (with the error raised) if it is too short.
    #[allow(clippy::too_many_arguments, clippy::cast_precision_loss)]
    fn unpack(&mut self, data: &[u8], w: u32, h: u32, d: u32, format: u32, ty: u32, fmt: F, dom: bool) -> Option<Vec<u8>> {
        let (w, h, d) = (w as usize, h as usize, d as usize);
        let bpp = if dom { 4 } else { formats::bytes_per_pixel(format, ty)? };
        let (row_len, img_h, skip_px, skip_rows, skip_imgs, align) = if dom {
            (w, h, 0, 0, 0, 1)
        } else {
            let s = &self.s;
            (if s.unpack_row_length > 0 { s.unpack_row_length as usize } else { w }, if s.unpack_image_height > 0 { s.unpack_image_height as usize } else { h }, s.unpack_skip_pixels as usize, s.unpack_skip_rows as usize, s.unpack_skip_images as usize, s.unpack_alignment as usize)
        };
        let stride = (row_len * bpp).next_multiple_of(align);
        let needed = if w * h * d == 0 { 0 } else { (skip_imgs + d - 1) * img_h * stride + (skip_rows + h - 1) * stride + (skip_px + w) * bpp };
        if data.len() < needed {
            self.err(INVALID_OPERATION);
            return None;
        }
        let flip = self.s.unpack_flip_y;
        let premul = self.s.unpack_premultiply;
        let out_bpp = formats::texel_size(fmt) as usize;
        let mut out = Vec::with_capacity(w * h * d * out_bpp);
        let fast = (dom || (format == RGBA && ty == UNSIGNED_BYTE)) && fmt == F::Rgba8Unorm;
        for z in 0..d {
            for row in 0..h {
                let src_row = if flip { h - 1 - row } else { row };
                let base = (skip_imgs + z) * img_h * stride + (skip_rows + src_row) * stride + skip_px * bpp;
                let line = &data[base..base + w * bpp];
                if fast && !premul {
                    out.extend_from_slice(line);
                    continue;
                }
                for px in line.chunks_exact(bpp) {
                    let mut c = if dom {
                        let rgba = [0, 1, 2, 3].map(|i| f64::from(px[i]) / 255.0);
                        // A DOM source converted to the requested format
                        // and type keeps only what they can hold.
                        let q = formats::project(rgba, format);
                        quantize(q, ty)
                    } else {
                        formats::decode(px, format, ty)
                    };
                    if premul && !matches!(format, RGBA_INTEGER | RGB_INTEGER | RG_INTEGER | RED_INTEGER) {
                        for k in 0..3 {
                            c[k] *= c[3];
                        }
                    }
                    formats::encode(c, fmt, &mut out);
                }
            }
        }
        Some(out)
    }

    /// `texImage2D`/`texImage3D`: `pixels` is client data (Latin-1), a DOM
    /// source, or nothing.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn tex_image(&mut self, target: u32, level: i32, internal: u32, w: i32, h: i32, d: i32, border: i32, format: u32, ty: u32, pixels: Option<&[u8]>, dom: Option<&DomPixels>) {
        let Some((bind, face)) = face_of(target) else {
            self.err(INVALID_ENUM);
            return;
        };
        if (bind == TEXTURE_3D || bind == TEXTURE_2D_ARRAY) && !self.webgl2 {
            self.err(INVALID_ENUM);
            return;
        }
        let Some(id) = self.bound_texture(bind) else { return };
        let (w, h, d) = match dom {
            Some(p) => (i32::try_from(p.width).unwrap_or(0), i32::try_from(p.height).unwrap_or(0), d.max(1)),
            None => (w, h, d),
        };
        if level < 0 || w < 0 || h < 0 || d < 0 || border != 0 {
            self.err(INVALID_VALUE);
            return;
        }
        let max = if bind == TEXTURE_3D || bind == TEXTURE_2D_ARRAY { 2048 } else { 16384 };
        if w > max || h > max || d > 2048 || level > 14 || (w > (max >> level) || h > (max >> level)) {
            self.err(INVALID_VALUE);
            return;
        }
        if bind == TEXTURE_CUBE_MAP && w != h {
            self.err(INVALID_VALUE);
            return;
        }
        if !self.webgl2 && level > 0 && (!is_pot(w.max(1) as u32) || !is_pot(h.max(1) as u32)) {
            self.err(INVALID_VALUE);
            return;
        }
        let fmt = match formats::resolve(internal, format, ty, self.webgl2, &self.ext) {
            Ok(f) => f,
            Err(e) => {
                self.err(e);
                return;
            }
        };
        if formats::is_depth(fmt.wgpu) && (bind != TEXTURE_2D && !(self.webgl2 && bind == TEXTURE_2D_ARRAY)) {
            self.err(INVALID_OPERATION);
            return;
        }
        if formats::is_depth(fmt.wgpu) && !self.webgl2 && (pixels.is_some() || level != 0) {
            self.err(INVALID_OPERATION);
            return;
        }
        if self.textures.get(&id).is_some_and(|t| t.immutable.is_some()) {
            self.err(INVALID_OPERATION);
            return;
        }
        let (w, h, d) = (w as u32, h as u32, d.max(1) as u32);
        let data = match (pixels, dom) {
            (_, Some(p)) => self.unpack(&p.rgba, w, h, 1, format, ty, fmt.wgpu, true),
            (Some(px), None) => self.unpack(px, w, h, d, format, ty, fmt.wgpu, false),
            (None, None) => None,
        };
        if (pixels.is_some() || dom.is_some()) && data.is_none() {
            return;
        }
        let t = self.textures.get_mut(&id).unwrap_or_else(|| unreachable!());
        let faces = if bind == TEXTURE_CUBE_MAP { 6 } else { 1 };
        if t.levels.len() != faces {
            t.levels = vec![Vec::new(); faces];
        }
        let lv = &mut t.levels[face];
        if lv.len() <= level as usize {
            lv.resize(level as usize + 1, None);
        }
        lv[level as usize] = Some(Level { w, h, d, fmt });
        if w == 0 || h == 0 {
            return;
        }
        self.realize(id, level as u32, w, h, d, fmt.wgpu);
        let layer = if bind == TEXTURE_CUBE_MAP { face as u32 } else { 0 };
        let zero;
        let bytes = match &data {
            Some(b) => b.as_slice(),
            None => {
                zero = vec![0u8; (w * h * d * formats::texel_size(fmt.wgpu)) as usize];
                &zero
            }
        };
        self.write_texels(id, level as u32, layer, 0, 0, 0, w, h, d, bytes);
    }

    /// `texSubImage2D`/`texSubImage3D`.
    #[allow(clippy::too_many_arguments)]
    pub fn tex_sub_image(&mut self, target: u32, level: i32, x: i32, y: i32, z: i32, w: i32, h: i32, d: i32, format: u32, ty: u32, pixels: Option<&[u8]>, dom: Option<&DomPixels>) {
        let Some((bind, face)) = face_of(target) else {
            self.err(INVALID_ENUM);
            return;
        };
        let Some(id) = self.bound_texture(bind) else { return };
        let (w, h, d) = match dom {
            Some(p) => (i32::try_from(p.width).unwrap_or(0), i32::try_from(p.height).unwrap_or(0), d.max(1)),
            None => (w, h, d.max(1)),
        };
        if level < 0 || x < 0 || y < 0 || z < 0 || w < 0 || h < 0 {
            self.err(INVALID_VALUE);
            return;
        }
        let Some(lv) = self.textures.get(&id).and_then(|t| t.level(face, level as u32)) else {
            self.err(INVALID_OPERATION);
            return;
        };
        if (x + w) as u32 > lv.w || (y + h) as u32 > lv.h || (z + d) as u32 > lv.d.max(1) {
            self.err(INVALID_VALUE);
            return;
        }
        // The format and type must suit the level's internal format.
        let ok = formats::resolve(lv.fmt.internal, format, ty, self.webgl2, &self.ext).is_ok() || (self.webgl2 && formats::resolve(lv.fmt.internal, format, ty, true, &self.ext).is_ok());
        if !ok {
            self.err(INVALID_OPERATION);
            return;
        }
        let (w, h, d) = (w as u32, h as u32, d as u32);
        let data = match (pixels, dom) {
            (_, Some(p)) => self.unpack(&p.rgba, w, h, 1, format, ty, lv.fmt.wgpu, true),
            (Some(px), None) => self.unpack(px, w, h, d, format, ty, lv.fmt.wgpu, false),
            (None, None) => {
                self.err(INVALID_VALUE);
                None
            }
        };
        let Some(data) = data else { return };
        let layer = if bind == TEXTURE_CUBE_MAP { face as u32 } else { 0 };
        self.write_texels(id, level as u32, layer, x as u32, y as u32, z as u32, w, h, d, &data);
    }

    /// The view, slot kind and sampler state a sampler reads from a unit;
    /// incomplete textures read as black.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn sampling_view(&mut self, unit: usize, s: glsl::Sampler) -> (wgpu::TextureView, u8, SamplerParams) {
        let want_kind = if s.shadow {
            SLOT_DEPTH
        } else {
            match s.kind {
                glsl::Kind::I => SLOT_SINT,
                glsl::Kind::U => SLOT_UINT,
                _ => SLOT_FLOAT,
            }
        };
        let tid = self.s.units.get(unit).map_or(0, |u| u[dim_index(s.dim)]);
        let sampler_obj = self.s.sampler_units.get(unit).copied().unwrap_or(0);
        let complete = self.textures.get(&tid).and_then(|t| {
            let p = self.samplers.get(&sampler_obj).map_or(t.p, |x| x.0);
            let g = t.gpu.as_ref()?;
            let faces = if t.target == TEXTURE_CUBE_MAP { 6 } else { 1 };
            let base = t.base_level;
            let b = t.level(0, base)?;
            if b.w == 0 || b.h == 0 {
                return None;
            }
            let mipmapped = p.min != NEAREST && p.min != LINEAR;
            let mut levels = 1;
            if mipmapped {
                let top = if t.immutable.is_some() { (g.mips - 1).min(t.max_level) } else { (base + mip_count(b.w, b.h, if t.target == TEXTURE_3D { b.d } else { 1 }) - 1).min(t.max_level) };
                for l in base..=top {
                    for f in 0..faces {
                        let lv = t.level(f, l)?;
                        let k = l - base;
                        if lv.w != (b.w >> k).max(1) || lv.h != (b.h >> k).max(1) || lv.fmt != b.fmt {
                            return None;
                        }
                    }
                }
                levels = top - base + 1;
            }
            for f in 1..faces {
                let lv = t.level(f, base)?;
                if lv.w != b.w || lv.h != b.h || lv.fmt != b.fmt {
                    return None;
                }
            }
            if !self.webgl2 && (!is_pot(b.w) || !is_pot(b.h)) && (mipmapped || p.wrap_s != CLAMP_TO_EDGE || p.wrap_t != CLAMP_TO_EDGE) {
                return None;
            }
            let linear = |f: u32| matches!(f, LINEAR | LINEAR_MIPMAP_NEAREST | NEAREST_MIPMAP_LINEAR | LINEAR_MIPMAP_LINEAR);
            let filtered = linear(p.mag) || linear(p.min);
            let fk = formats::sample_kind(g.fmt);
            let depth = formats::is_depth(g.fmt);
            let f32fmt = matches!(g.fmt, F::Rgba32Float | F::Rg32Float | F::R32Float);
            let f16fmt = matches!(g.fmt, F::Rgba16Float | F::Rg16Float | F::R16Float);
            if filtered && (fk != 0 || (depth && p.compare_mode == NONE && !s.shadow)) {
                return None;
            }
            if filtered && f32fmt && !(self.ext.float_linear && self.g.float32_filterable) {
                return None;
            }
            if filtered && f16fmt && !self.webgl2 && !self.ext.half_float_linear {
                return None;
            }
            let kind = if s.shadow {
                if !depth {
                    return None;
                }
                SLOT_DEPTH
            } else if depth || (f32fmt && !self.g.float32_filterable) {
                if want_kind != SLOT_FLOAT {
                    return None;
                }
                SLOT_UNFILTERABLE
            } else {
                let k = match fk {
                    1 => SLOT_SINT,
                    2 => SLOT_UINT,
                    _ => SLOT_FLOAT,
                };
                if k != want_kind {
                    return None;
                }
                k
            };
            let view = g.tex.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(crate::draw::view_dim(s.dim)),
                base_mip_level: base.min(g.mips - 1),
                mip_level_count: Some(levels.min(g.mips - base.min(g.mips - 1))),
                aspect: if depth { wgpu::TextureAspect::DepthOnly } else { wgpu::TextureAspect::All },
                ..Default::default()
            });
            Some((view, kind, p))
        });
        if let Some(c) = complete {
            return c;
        }
        // Black (0, 0, 0, 1), as GL samples incomplete textures.
        let dim = crate::draw::view_dim(s.dim);
        let kind = if want_kind == SLOT_FLOAT { SLOT_FLOAT } else { want_kind };
        let tex = self.dummy(dim, kind);
        let view = tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(dim), ..Default::default() });
        let p = SamplerParams { min: NEAREST, mag: NEAREST, compare_func: LEQUAL, ..SamplerParams::default() };
        (view, kind, p)
    }

    fn dummy(&mut self, dim: wgpu::TextureViewDimension, kind: u8) -> std::rc::Rc<wgpu::Texture> {
        if let Some(t) = self.dummies.get(&(dim, kind)) {
            return t.clone();
        }
        let (fmt, px): (F, Vec<u8>) = match kind {
            SLOT_SINT => (F::Rgba8Sint, vec![0, 0, 0, 1]),
            SLOT_UINT => (F::Rgba8Uint, vec![0, 0, 0, 1]),
            SLOT_DEPTH => (F::Depth16Unorm, vec![0, 0]),
            _ => (F::Rgba8Unorm, vec![0, 0, 0, 255]),
        };
        let layers = if dim == wgpu::TextureViewDimension::Cube { 6 } else { 1 };
        let tex = self.g.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("webgl incomplete"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: layers },
            mip_level_count: 1,
            sample_count: 1,
            dimension: if dim == wgpu::TextureViewDimension::D3 { wgpu::TextureDimension::D3 } else { wgpu::TextureDimension::D2 },
            format: fmt,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for l in 0..layers {
            self.g.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: 0, z: l }, aspect: wgpu::TextureAspect::All },
                &px,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(px.len() as u32), rows_per_image: Some(1) },
                wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            );
        }
        let tex = std::rc::Rc::new(tex);
        self.dummies.insert((dim, kind), tex.clone());
        tex
    }

    /// `checkFramebufferStatus` for a framebuffer object.
    pub(crate) fn fbo_status(&self, fid: u32) -> u32 {
        let Some(f) = self.fbos.get(&fid) else { return FRAMEBUFFER_UNSUPPORTED };
        let mut size: Option<(u32, u32)> = None;
        let mut samples: Option<u32> = None;
        let mut any = false;
        let check = |a: Attachment, color: bool, depth: bool, stencil: bool| -> Result<(u32, u32, u32), u32> {
            let (fmt, w, h, s) = match a {
                Attachment::Rb(id) => {
                    let rb = self.rbs.get(&id).ok_or(FRAMEBUFFER_INCOMPLETE_ATTACHMENT)?;
                    let fmt = rb.fmt.ok_or(FRAMEBUFFER_INCOMPLETE_ATTACHMENT)?;
                    (fmt, rb.w, rb.h, rb.samples)
                }
                Attachment::Tex(id, level, layer) => {
                    let t = self.textures.get(&id).ok_or(FRAMEBUFFER_INCOMPLETE_ATTACHMENT)?;
                    let face = if t.target == TEXTURE_CUBE_MAP { layer as usize } else { 0 };
                    let lv = t.level(face, level).ok_or(FRAMEBUFFER_INCOMPLETE_ATTACHMENT)?;
                    if t.gpu.is_none() {
                        return Err(FRAMEBUFFER_INCOMPLETE_ATTACHMENT);
                    }
                    (lv.fmt, lv.w, lv.h, 0)
                }
            };
            if w == 0 || h == 0 {
                return Err(FRAMEBUFFER_INCOMPLETE_ATTACHMENT);
            }
            let is_d = fmt.wgpu.has_depth_aspect();
            let is_s = fmt.wgpu.has_stencil_aspect();
            let ok = if color {
                !formats::is_depth(fmt.wgpu) && renderable(fmt.wgpu) && self.color_renderable(fmt)
            } else {
                (!depth || is_d) && (!stencil || is_s)
            };
            if !ok {
                return Err(FRAMEBUFFER_INCOMPLETE_ATTACHMENT);
            }
            Ok((w, h, s))
        };
        let mut atts: Vec<(Attachment, bool, bool, bool)> = f.color.iter().flatten().map(|a| (*a, true, false, false)).collect();
        match (f.depth, f.stencil) {
            (Some(d), Some(s)) if d == s => atts.push((d, false, true, true)),
            (Some(_), Some(_)) => return FRAMEBUFFER_UNSUPPORTED,
            (Some(d), None) => atts.push((d, false, true, false)),
            (None, Some(s)) => atts.push((s, false, false, true)),
            (None, None) => {}
        }
        for (a, c, d, s) in atts {
            any = true;
            match check(a, c, d, s) {
                Ok((w, h, sm)) => {
                    if size.is_some_and(|x| x != (w, h)) {
                        return FRAMEBUFFER_INCOMPLETE_DIMENSIONS;
                    }
                    if samples.is_some_and(|x| x != sm) {
                        return FRAMEBUFFER_INCOMPLETE_MULTISAMPLE;
                    }
                    size = Some((w, h));
                    samples = Some(sm);
                }
                Err(e) => return e,
            }
        }
        if !any {
            return FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT;
        }
        FRAMEBUFFER_COMPLETE
    }

    /// Whether GL lets this format be rendered to here.
    fn color_renderable(&self, f: Format) -> bool {
        match f.wgpu {
            F::Rgba32Float | F::Rg32Float | F::R32Float => self.ext.color_buffer_float,
            F::Rgba16Float | F::Rg16Float | F::R16Float => self.ext.color_buffer_float || self.ext.color_buffer_half_float,
            F::Rg11b10Ufloat => self.ext.color_buffer_float,
            F::Rgba8Unorm => !matches!(f.base, LUMINANCE | LUMINANCE_ALPHA | ALPHA) && (f.base == RGBA || f.base == RGB),
            _ => true,
        }
    }

    /// The read framebuffer's colour image: texture, format, size.
    fn read_source(&mut self) -> Result<ReadSource, u32> {
        let fid = self.s.read_fbo;
        if fid == 0 {
            if self.s.default_read_buffer == NONE {
                return Err(INVALID_OPERATION);
            }
            self.settle_default();
            let fmt = Format { wgpu: F::Rgba8Unorm, internal: RGBA8, base: if self.attrs.alpha { RGBA } else { RGB } };
            return Ok((self.fb.color.clone(), F::Rgba8Unorm, 0, 0, self.width, self.height, fmt));
        }
        if self.fbo_status(fid) != FRAMEBUFFER_COMPLETE {
            return Err(INVALID_FRAMEBUFFER_OPERATION);
        }
        let f = &self.fbos[&fid];
        let rb = f.read_buffer;
        if rb == NONE {
            return Err(INVALID_OPERATION);
        }
        let Some(a) = f.color.get((rb - COLOR_ATTACHMENT0) as usize).copied().flatten() else { return Err(INVALID_OPERATION) };
        self.flush_gpu();
        match a {
            Attachment::Rb(id) => {
                let r = &self.rbs[&id];
                let t = r.tex.clone().ok_or(INVALID_OPERATION)?;
                if t.sample_count() > 1 {
                    return Err(INVALID_OPERATION);
                }
                Ok((t, r.fmt.map_or(F::Rgba8Unorm, |f| f.wgpu), 0, 0, r.w, r.h, r.fmt.unwrap_or(Format { wgpu: F::Rgba8Unorm, internal: RGBA8, base: RGBA })))
            }
            Attachment::Tex(id, level, layer) => {
                let t = &self.textures[&id];
                let g = t.gpu.as_ref().ok_or(INVALID_OPERATION)?;
                let face = if t.target == TEXTURE_CUBE_MAP { layer as usize } else { 0 };
                let lv = t.level(face, level).ok_or(INVALID_OPERATION)?;
                Ok((g.tex.clone(), g.fmt, level, layer, lv.w, lv.h, lv.fmt))
            }
        }
    }

    /// Reads a rectangle of the read framebuffer as RGBA values, rows from
    /// the bottom; pixels outside it read as 0.
    fn read_rect(&mut self, x: i32, y: i32, w: u32, h: u32) -> Result<(Vec<[f64; 4]>, Format), u32> {
        let (tex, fmt, level, layer, fw, fh, gl_fmt) = self.read_source()?;
        let mut out = vec![[0.0; 4]; (w * h) as usize];
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (i64::from(x) + i64::from(w)).min(i64::from(fw));
        let y1 = (i64::from(y) + i64::from(h)).min(i64::from(fh));
        if i64::from(x0) < x1 && i64::from(y0) < y1 {
            let (rw, rh) = ((x1 - i64::from(x0)) as u32, (y1 - i64::from(y0)) as u32);
            let raw = self.read_texture(&tex, fmt, level, if tex.dimension() == wgpu::TextureDimension::D3 { 0 } else { layer }, x0 as u32, y0 as u32, rw, rh);
            let bpp = formats::texel_size(fmt) as usize;
            for r in 0..rh as usize {
                for c in 0..rw as usize {
                    let px = &raw[(r * rw as usize + c) * bpp..][..bpp];
                    let v = formats::project(formats::decode_texel(px, fmt), gl_fmt.base);
                    let ox = (x0 - x) as usize + c;
                    let oy = (y0 - y) as usize + r;
                    out[oy * w as usize + ox] = v;
                }
            }
        }
        Ok((out, gl_fmt))
    }

    /// `readPixels`: the packed bytes, rows from the bottom.
    #[allow(clippy::cast_sign_loss)]
    pub(crate) fn read_pixels(&mut self, x: i32, y: i32, w: i32, h: i32, format: u32, ty: u32) -> Value {
        if w < 0 || h < 0 {
            self.err(INVALID_VALUE);
            return Value::Null;
        }
        let known_fmt = matches!(format, RGBA | RGB | ALPHA | RGBA_INTEGER | RG | RED | RG_INTEGER | RED_INTEGER | RGB_INTEGER | LUMINANCE | LUMINANCE_ALPHA);
        let known_ty = matches!(ty, UNSIGNED_BYTE | FLOAT | HALF_FLOAT | HALF_FLOAT_OES | INT | UNSIGNED_INT | UNSIGNED_SHORT_5_6_5 | UNSIGNED_SHORT_4_4_4_4 | UNSIGNED_SHORT_5_5_5_1 | UNSIGNED_INT_2_10_10_10_REV | BYTE | SHORT | UNSIGNED_SHORT);
        if !known_fmt || !known_ty {
            self.err(INVALID_ENUM);
            return Value::Null;
        }
        let src_kind = match self.read_source() {
            Ok(s) => formats::sample_kind(s.1),
            Err(e) => {
                self.err(e);
                return Value::Null;
            }
        };
        let src_float = match self.read_source() {
            Ok(s) => matches!(s.1, F::Rgba32Float | F::Rg32Float | F::R32Float | F::Rgba16Float | F::Rg16Float | F::R16Float | F::Rg11b10Ufloat),
            Err(_) => false,
        };
        // The combinations GL ES allows, plus the implementation's.
        let ok = match src_kind {
            1 => format == RGBA_INTEGER && ty == INT,
            2 => format == RGBA_INTEGER && ty == UNSIGNED_INT,
            _ if src_float => format == RGBA && ty == FLOAT,
            _ => format == RGBA && ty == UNSIGNED_BYTE,
        };
        if !ok {
            self.err(INVALID_OPERATION);
            return Value::Null;
        }
        let (w, h) = (w as u32, h as u32);
        let (vals, _) = match self.read_rect(x, y, w, h) {
            Ok(v) => v,
            Err(e) => {
                self.err(e);
                return Value::Null;
            }
        };
        let bpp = formats::bytes_per_pixel(format, ty).unwrap_or(4);
        let row = (w as usize * bpp).next_multiple_of(self.s.pack_alignment as usize);
        let mut out = Vec::with_capacity(row * h as usize);
        for r in 0..h as usize {
            let start = out.len();
            for c in 0..w as usize {
                formats::encode_client(vals[r * w as usize + c], format, ty, &mut out);
            }
            if r + 1 < h as usize {
                out.resize(start + row, 0);
            }
        }
        latin1(&out)
    }

    // ---- dispatch ---------------------------------------------------------------

    #[allow(clippy::too_many_lines, clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_possible_wrap)]
    pub(crate) fn call_tex(&mut self, op: &str, a: &[Value]) -> Value {
        let n = |i: usize| a.get(i).map_or(0.0, Value::num);
        let u = |i: usize| {
            let v = n(i);
            if v < 0.0 { u32::MAX } else { v as u32 }
        };
        let i = |i: usize| n(i) as i32;
        let bytes = |i: usize| a.get(i).and_then(Value::bytes);
        match op {
            "createTexture" => {
                let id = self.next_id();
                self.textures.insert(id, TexObj { target: 0, levels: Vec::new(), immutable: None, p: SamplerParams::default(), base_level: 0, max_level: 1000, gpu: None, deleted: false });
                Value::Num(f64::from(id))
            }
            "deleteTexture" => {
                let id = u(0);
                if let Some(t) = self.textures.get_mut(&id) {
                    t.deleted = true;
                    t.gpu = None;
                    for unit in &mut self.s.units {
                        for b in unit.iter_mut() {
                            if *b == id {
                                *b = 0;
                            }
                        }
                    }
                    self.detach_everywhere(|a| matches!(a, Attachment::Tex(t, ..) if t == id));
                }
                Value::Undefined
            }
            "isTexture" => Value::Bool(self.textures.get(&u(0)).is_some_and(|t| !t.deleted && t.target != 0)),
            "bindTexture" => {
                let (target, id) = (u(0), u(1));
                let Some(slot) = self.tex_index(target) else {
                    self.err(INVALID_ENUM);
                    return Value::Undefined;
                };
                if id != 0 {
                    let Some(t) = self.textures.get_mut(&id) else {
                        self.err(INVALID_OPERATION);
                        return Value::Undefined;
                    };
                    if t.deleted || (t.target != 0 && t.target != target) {
                        self.err(INVALID_OPERATION);
                        return Value::Undefined;
                    }
                    if t.target == 0 {
                        t.target = target;
                        if target == TEXTURE_CUBE_MAP {
                            t.levels = vec![Vec::new(); 6];
                        }
                    }
                }
                self.s.units[self.s.active_texture as usize][slot] = id;
                Value::Undefined
            }
            "texParameter" | "samplerParameter" => {
                let is_sampler = op == "samplerParameter";
                let (pname, v) = (u(1), n(2));
                let p = if is_sampler {
                    let Some(s) = self.samplers.get(&u(0)) else {
                        self.err(INVALID_OPERATION);
                        return Value::Undefined;
                    };
                    s.0
                } else {
                    let Some(id) = self.bound_texture(u(0)) else { return Value::Undefined };
                    self.textures[&id].p
                };
                let mut p = p;
                let vu = v as u32;
                let ok = match pname {
                    TEXTURE_MAG_FILTER if matches!(vu, NEAREST | LINEAR) => {
                        p.mag = vu;
                        true
                    }
                    TEXTURE_MIN_FILTER if matches!(vu, NEAREST | LINEAR | NEAREST_MIPMAP_NEAREST | LINEAR_MIPMAP_NEAREST | NEAREST_MIPMAP_LINEAR | LINEAR_MIPMAP_LINEAR) => {
                        p.min = vu;
                        true
                    }
                    TEXTURE_WRAP_S | TEXTURE_WRAP_T | TEXTURE_WRAP_R if matches!(vu, REPEAT | CLAMP_TO_EDGE | MIRRORED_REPEAT) && (pname != TEXTURE_WRAP_R || self.webgl2) => {
                        match pname {
                            TEXTURE_WRAP_S => p.wrap_s = vu,
                            TEXTURE_WRAP_T => p.wrap_t = vu,
                            _ => p.wrap_r = vu,
                        }
                        true
                    }
                    TEXTURE_MIN_LOD if self.webgl2 => {
                        p.min_lod = v as f32;
                        true
                    }
                    TEXTURE_MAX_LOD if self.webgl2 => {
                        p.max_lod = v as f32;
                        true
                    }
                    TEXTURE_COMPARE_MODE if self.webgl2 && matches!(vu, NONE | COMPARE_REF_TO_TEXTURE) => {
                        p.compare_mode = vu;
                        true
                    }
                    TEXTURE_COMPARE_FUNC if self.webgl2 && (NEVER..=ALWAYS).contains(&vu) => {
                        p.compare_func = vu;
                        true
                    }
                    TEXTURE_MAX_ANISOTROPY_EXT if self.ext.anisotropic => {
                        if v < 1.0 {
                            self.err(INVALID_VALUE);
                            return Value::Undefined;
                        }
                        p.aniso = v as f32;
                        true
                    }
                    TEXTURE_BASE_LEVEL | TEXTURE_MAX_LEVEL if self.webgl2 && !is_sampler => {
                        if v < 0.0 {
                            self.err(INVALID_VALUE);
                            return Value::Undefined;
                        }
                        let id = self.s.units[self.s.active_texture as usize][self.tex_index(u(0)).unwrap_or(0)];
                        if let Some(t) = self.textures.get_mut(&id) {
                            if pname == TEXTURE_BASE_LEVEL {
                                t.base_level = vu;
                            } else {
                                t.max_level = vu;
                            }
                        }
                        true
                    }
                    TEXTURE_MAG_FILTER | TEXTURE_MIN_FILTER | TEXTURE_WRAP_S | TEXTURE_WRAP_T | TEXTURE_WRAP_R | TEXTURE_COMPARE_MODE | TEXTURE_COMPARE_FUNC if self.webgl2 || !matches!(pname, TEXTURE_WRAP_R | TEXTURE_COMPARE_MODE | TEXTURE_COMPARE_FUNC) => {
                        self.err(INVALID_ENUM);
                        return Value::Undefined;
                    }
                    _ => false,
                };
                if !ok {
                    self.err(INVALID_ENUM);
                    return Value::Undefined;
                }
                if is_sampler {
                    if let Some(s) = self.samplers.get_mut(&u(0)) {
                        s.0 = p;
                    }
                } else if let Some(id) = self.tex_index(u(0)).map(|k| self.s.units[self.s.active_texture as usize][k])
                    && let Some(t) = self.textures.get_mut(&id) {
                        t.p = p;
                    }
                Value::Undefined
            }
            "getTexParameter" | "getSamplerParameter" => {
                let is_sampler = op == "getSamplerParameter";
                let (p, t) = if is_sampler {
                    let Some(s) = self.samplers.get(&u(0)) else {
                        self.err(INVALID_OPERATION);
                        return Value::Null;
                    };
                    (s.0, None)
                } else {
                    let Some(id) = self.bound_texture(u(0)) else { return Value::Null };
                    let t = &self.textures[&id];
                    (t.p, Some((t.base_level, t.max_level, t.immutable)))
                };
                let num = |v: u32| Value::Num(f64::from(v));
                match u(1) {
                    TEXTURE_MAG_FILTER => num(p.mag),
                    TEXTURE_MIN_FILTER => num(p.min),
                    TEXTURE_WRAP_S => num(p.wrap_s),
                    TEXTURE_WRAP_T => num(p.wrap_t),
                    TEXTURE_WRAP_R if self.webgl2 => num(p.wrap_r),
                    TEXTURE_MIN_LOD if self.webgl2 => Value::Num(f64::from(p.min_lod)),
                    TEXTURE_MAX_LOD if self.webgl2 => Value::Num(f64::from(p.max_lod)),
                    TEXTURE_COMPARE_MODE if self.webgl2 => num(p.compare_mode),
                    TEXTURE_COMPARE_FUNC if self.webgl2 => num(p.compare_func),
                    TEXTURE_MAX_ANISOTROPY_EXT if self.ext.anisotropic => Value::Num(f64::from(p.aniso)),
                    TEXTURE_BASE_LEVEL if self.webgl2 && t.is_some() => num(t.map_or(0, |t| t.0)),
                    TEXTURE_MAX_LEVEL if self.webgl2 && t.is_some() => num(t.map_or(0, |t| t.1)),
                    TEXTURE_IMMUTABLE_FORMAT if self.webgl2 && t.is_some() => Value::Bool(t.is_some_and(|t| t.2.is_some())),
                    TEXTURE_IMMUTABLE_LEVELS if self.webgl2 && t.is_some() => num(t.and_then(|t| t.2).unwrap_or(0)),
                    _ => {
                        self.err(INVALID_ENUM);
                        Value::Null
                    }
                }
            }
            "texImage" => {
                // texImage(target, level, internal, w, h, d, border, format, type, pixels | null)
                let px = bytes(9);
                self.tex_image(u(0), i(1), u(2), i(3), i(4), i(5).max(1), i(6), u(7), u(8), px.as_deref(), None);
                Value::Undefined
            }
            "texSubImage" => {
                // texSubImage(target, level, x, y, z, w, h, d, format, type, pixels)
                let px = bytes(10);
                self.tex_sub_image(u(0), i(1), i(2), i(3), i(4), i(5), i(6), i(7).max(1), u(8), u(9), px.as_deref(), None);
                Value::Undefined
            }
            "texStorage" => {
                // texStorage(target, levels, internal, w, h, d)
                self.tex_storage(u(0), i(1), u(2), i(3), i(4), i(5).max(1));
                Value::Undefined
            }
            "generateMipmap" => {
                self.generate_mipmap(u(0));
                Value::Undefined
            }
            "copyTexImage2D" | "copyTexSubImage" => {
                self.copy_tex(op == "copyTexImage2D", a);
                Value::Undefined
            }
            "compressedTexImage" | "compressedTexSubImage" => {
                // No compressed formats are exposed.
                self.err(INVALID_ENUM);
                Value::Undefined
            }
            // ---- framebuffers ----
            "createFramebuffer" => {
                let id = self.next_id();
                let mut f = FboObj::default();
                f.draw_buffers[0] = COLOR_ATTACHMENT0;
                f.read_buffer = COLOR_ATTACHMENT0;
                self.fbos.insert(id, f);
                Value::Num(f64::from(id))
            }
            "deleteFramebuffer" => {
                let id = u(0);
                if let Some(f) = self.fbos.get_mut(&id) {
                    f.deleted = true;
                    self.flush_gpu();
                    if self.s.draw_fbo == id {
                        self.s.draw_fbo = 0;
                    }
                    if self.s.read_fbo == id {
                        self.s.read_fbo = 0;
                    }
                }
                Value::Undefined
            }
            "isFramebuffer" => Value::Bool(self.fbos.get(&u(0)).is_some_and(|f| !f.deleted && f.bound)),
            "bindFramebuffer" => {
                let (target, id) = (u(0), u(1));
                if !(target == FRAMEBUFFER || (self.webgl2 && matches!(target, DRAW_FRAMEBUFFER | READ_FRAMEBUFFER))) {
                    self.err(INVALID_ENUM);
                    return Value::Undefined;
                }
                if id != 0 {
                    match self.fbos.get_mut(&id) {
                        Some(f) if !f.deleted => f.bound = true,
                        _ => {
                            self.err(INVALID_OPERATION);
                            return Value::Undefined;
                        }
                    }
                }
                if target != READ_FRAMEBUFFER {
                    self.s.draw_fbo = id;
                }
                if target != DRAW_FRAMEBUFFER {
                    self.s.read_fbo = id;
                }
                Value::Undefined
            }
            "checkFramebufferStatus" => {
                let target = u(0);
                let fid = match target {
                    FRAMEBUFFER => self.s.draw_fbo,
                    DRAW_FRAMEBUFFER if self.webgl2 => self.s.draw_fbo,
                    READ_FRAMEBUFFER if self.webgl2 => self.s.read_fbo,
                    _ => {
                        self.err(INVALID_ENUM);
                        return Value::Num(0.0);
                    }
                };
                Value::Num(f64::from(if fid == 0 { FRAMEBUFFER_COMPLETE } else { self.fbo_status(fid) }))
            }
            "framebufferTexture2D" | "framebufferTextureLayer" | "framebufferRenderbuffer" => {
                self.attach(op, a);
                Value::Undefined
            }
            "getFramebufferAttachmentParameter" => self.attachment_parameter(u(0), u(1), u(2)),
            "invalidateFramebuffer" | "invalidateSubFramebuffer" => Value::Undefined,
            "blitFramebuffer" => {
                self.blit([i(0), i(1), i(2), i(3)], [i(4), i(5), i(6), i(7)], u(8), u(9));
                Value::Undefined
            }
            // ---- renderbuffers ----
            "createRenderbuffer" => {
                let id = self.next_id();
                self.rbs.insert(id, RbObj { fmt: None, w: 0, h: 0, samples: 0, tex: None, deleted: false, bound: false });
                Value::Num(f64::from(id))
            }
            "deleteRenderbuffer" => {
                let id = u(0);
                if let Some(r) = self.rbs.get_mut(&id) {
                    r.deleted = true;
                    if self.s.renderbuffer == id {
                        self.s.renderbuffer = 0;
                    }
                    self.detach_everywhere(|a| a == Attachment::Rb(id));
                }
                Value::Undefined
            }
            "isRenderbuffer" => Value::Bool(self.rbs.get(&u(0)).is_some_and(|r| !r.deleted && r.bound)),
            "bindRenderbuffer" => {
                if u(0) != RENDERBUFFER {
                    self.err(INVALID_ENUM);
                    return Value::Undefined;
                }
                let id = u(1);
                if id != 0 {
                    match self.rbs.get_mut(&id) {
                        Some(r) if !r.deleted => r.bound = true,
                        _ => {
                            self.err(INVALID_OPERATION);
                            return Value::Undefined;
                        }
                    }
                }
                self.s.renderbuffer = id;
                Value::Undefined
            }
            "renderbufferStorage" | "renderbufferStorageMultisample" => {
                let ms = op == "renderbufferStorageMultisample";
                let (samples, internal, w, h) = if ms { (i(1), u(2), i(3), i(4)) } else { (0, u(1), i(2), i(3)) };
                self.rb_storage(u(0), samples, internal, w, h);
                Value::Undefined
            }
            "getRenderbufferParameter" => {
                if u(0) != RENDERBUFFER {
                    self.err(INVALID_ENUM);
                    return Value::Null;
                }
                let Some(r) = self.rbs.get(&self.s.renderbuffer) else {
                    self.err(INVALID_OPERATION);
                    return Value::Null;
                };
                let bits = |f: Option<Format>, c: usize| -> f64 {
                    let Some(f) = f else { return 0.0 };
                    match (f.wgpu, c) {
                        (F::Depth16Unorm, 4) => 16.0,
                        (F::Depth24Plus | F::Depth24PlusStencil8, 4) => 24.0,
                        (F::Depth32Float | F::Depth32FloatStencil8, 4) => 32.0,
                        (F::Depth24PlusStencil8 | F::Depth32FloatStencil8 | F::Stencil8, 5) => 8.0,
                        (_, 4 | 5) => 0.0,
                        (fm, _) if formats::is_depth(fm) => 0.0,
                        (_, 3) if f.base == RGB => 0.0,
                        (F::Rgba16Float, _) => 16.0,
                        (F::Rgba32Float, _) => 32.0,
                        _ => match f.internal {
                            RGBA4 => 4.0,
                            RGB565 => [5.0, 6.0, 5.0, 0.0][c.min(3)],
                            RGB5_A1 => [5.0, 5.0, 5.0, 1.0][c.min(3)],
                            _ => 8.0,
                        },
                    }
                };
                match u(1) {
                    RENDERBUFFER_WIDTH => Value::Num(f64::from(r.w)),
                    RENDERBUFFER_HEIGHT => Value::Num(f64::from(r.h)),
                    RENDERBUFFER_INTERNAL_FORMAT => Value::Num(f64::from(r.fmt.map_or(RGBA4, |f| f.internal))),
                    RENDERBUFFER_RED_SIZE => Value::Num(bits(r.fmt, 0)),
                    RENDERBUFFER_GREEN_SIZE => Value::Num(bits(r.fmt, 1)),
                    RENDERBUFFER_BLUE_SIZE => Value::Num(bits(r.fmt, 2)),
                    RENDERBUFFER_ALPHA_SIZE => Value::Num(bits(r.fmt, 3)),
                    RENDERBUFFER_DEPTH_SIZE => Value::Num(bits(r.fmt, 4)),
                    RENDERBUFFER_STENCIL_SIZE => Value::Num(bits(r.fmt, 5)),
                    RENDERBUFFER_SAMPLES if self.webgl2 => Value::Num(f64::from(r.samples)),
                    _ => {
                        self.err(INVALID_ENUM);
                        Value::Null
                    }
                }
            }
            "getInternalformatParameter" => {
                if u(0) != RENDERBUFFER {
                    self.err(INVALID_ENUM);
                    return Value::Null;
                }
                if u(2) != SAMPLES {
                    self.err(INVALID_ENUM);
                    return Value::Null;
                }
                let f = formats::sized(u(1), true, &self.ext);
                let samples = match f {
                    Some(f) if formats::sample_kind(f.wgpu) == 0 && (renderable(f.wgpu) || formats::is_depth(f.wgpu)) => vec![Value::Num(4.0)],
                    _ => Vec::new(),
                };
                let mut v = vec![Value::Str("I".into())];
                v.extend(samples);
                Value::Arr(v)
            }
            // ---- samplers ----
            "createSampler" => {
                let id = self.next_id();
                self.samplers.insert(id, (SamplerParams::default(), false));
                Value::Num(f64::from(id))
            }
            "deleteSampler" => {
                let id = u(0);
                if self.samplers.remove(&id).is_some() {
                    for s in &mut self.s.sampler_units {
                        if *s == id {
                            *s = 0;
                        }
                    }
                }
                Value::Undefined
            }
            "isSampler" => Value::Bool(self.samplers.contains_key(&u(0))),
            "bindSampler" => {
                if u(0) >= 32 {
                    self.err(INVALID_VALUE);
                } else if u(1) != 0 && !self.samplers.contains_key(&u(1)) {
                    self.err(INVALID_OPERATION);
                } else {
                    self.s.sampler_units[u(0) as usize] = u(1);
                }
                Value::Undefined
            }
            // ---- queries and sync ----
            "createQuery" => {
                let id = self.next_id();
                self.queries.insert(id, (0, false));
                Value::Num(f64::from(id))
            }
            "deleteQuery" => {
                self.queries.remove(&u(0));
                Value::Undefined
            }
            "isQuery" => Value::Bool(self.queries.get(&u(0)).is_some_and(|q| q.0 != 0)),
            "beginQuery" => {
                let (target, id) = (u(0), u(1));
                if !matches!(target, ANY_SAMPLES_PASSED | ANY_SAMPLES_PASSED_CONSERVATIVE | TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN | TIME_ELAPSED_EXT) {
                    self.err(INVALID_ENUM);
                } else if self.active_queries.contains_key(&target) || !self.queries.contains_key(&id) {
                    self.err(INVALID_OPERATION);
                } else {
                    self.queries.insert(id, (target, false));
                    self.active_queries.insert(target, id);
                }
                Value::Undefined
            }
            "endQuery" => {
                match self.active_queries.remove(&u(0)) {
                    Some(id) => {
                        if let Some(q) = self.queries.get_mut(&id) {
                            q.1 = true;
                        }
                    }
                    None => self.err(INVALID_OPERATION),
                }
                Value::Undefined
            }
            "getQuery" => {
                let target = u(0);
                Value::Num(f64::from(self.active_queries.get(&target).copied().unwrap_or(0)))
            }
            "getQueryParameter" => {
                let Some(q) = self.queries.get(&u(0)) else {
                    self.err(INVALID_OPERATION);
                    return Value::Null;
                };
                match u(1) {
                    QUERY_RESULT_AVAILABLE => Value::Bool(q.1),
                    // Occlusion is not measured: any samples are assumed.
                    QUERY_RESULT => match q.0 {
                        ANY_SAMPLES_PASSED | ANY_SAMPLES_PASSED_CONSERVATIVE => Value::Bool(true),
                        _ => Value::Num(0.0),
                    },
                    _ => {
                        self.err(INVALID_ENUM);
                        Value::Null
                    }
                }
            }
            "fenceSync" => {
                self.flush_gpu();
                Value::Num(f64::from(self.next_id()))
            }
            "clientWaitSync" => Value::Num(f64::from(ALREADY_SIGNALED)),
            "getSyncParameter" => match u(1) {
                OBJECT_TYPE => Value::Num(f64::from(SYNC_FENCE)),
                SYNC_STATUS => Value::Num(f64::from(SIGNALED)),
                SYNC_CONDITION => Value::Num(f64::from(SYNC_GPU_COMMANDS_COMPLETE)),
                SYNC_FLAGS => Value::Num(0.0),
                _ => {
                    self.err(INVALID_ENUM);
                    Value::Null
                }
            },
            "waitSync" | "deleteSync" => Value::Undefined,
            _ => {
                self.err(INVALID_OPERATION);
                Value::Undefined
            }
        }
    }

    pub(crate) fn next_id(&mut self) -> u32 {
        let id = self.next;
        self.next += 1;
        id
    }

    fn detach_everywhere(&mut self, pred: impl Fn(Attachment) -> bool) {
        // Only the bound framebuffers lose the attachment (GL ES §4.4.2.3).
        self.flush_gpu();
        for fid in [self.s.draw_fbo, self.s.read_fbo] {
            if let Some(f) = self.fbos.get_mut(&fid) {
                for c in &mut f.color {
                    if c.is_some_and(&pred) {
                        *c = None;
                    }
                }
                if f.depth.is_some_and(&pred) {
                    f.depth = None;
                }
                if f.stencil.is_some_and(&pred) {
                    f.stencil = None;
                }
            }
        }
        self.epoch += 1;
    }

    fn tex_storage(&mut self, target: u32, levels: i32, internal: u32, w: i32, h: i32, d: i32) {
        if !self.webgl2 {
            self.err(INVALID_OPERATION);
            return;
        }
        let Some(id) = self.bound_texture(target) else { return };
        if levels < 1 || w < 1 || h < 1 || d < 1 {
            self.err(INVALID_VALUE);
            return;
        }
        let Some(fmt) = formats::sized(internal, true, &self.ext) else {
            self.err(INVALID_ENUM);
            return;
        };
        let (w, h, d) = (w as u32, h as u32, d as u32);
        let max = mip_count(w, h, if target == TEXTURE_3D { d } else { 1 });
        if levels as u32 > max {
            self.err(INVALID_OPERATION);
            return;
        }
        let t = self.textures.get_mut(&id).unwrap_or_else(|| unreachable!());
        if t.immutable.is_some() {
            self.err(INVALID_OPERATION);
            return;
        }
        let faces = if target == TEXTURE_CUBE_MAP { 6 } else { 1 };
        t.levels = vec![Vec::new(); faces];
        for face in &mut t.levels {
            for l in 0..levels as u32 {
                let ld = if target == TEXTURE_3D { (d >> l).max(1) } else { d };
                face.push(Some(Level { w: (w >> l).max(1), h: (h >> l).max(1), d: ld, fmt }));
            }
        }
        t.immutable = Some(levels as u32);
        t.gpu = None;
        self.realize(id, 0, w, h, d, fmt.wgpu);
    }

    fn rb_storage(&mut self, target: u32, samples: i32, internal: u32, w: i32, h: i32) {
        if target != RENDERBUFFER {
            self.err(INVALID_ENUM);
            return;
        }
        let rid = self.s.renderbuffer;
        if rid == 0 {
            self.err(INVALID_OPERATION);
            return;
        }
        if w < 0 || h < 0 || samples < 0 || w > 16384 || h > 16384 {
            self.err(INVALID_VALUE);
            return;
        }
        let Some(fmt) = formats::sized(internal, self.webgl2, &self.ext) else {
            self.err(INVALID_ENUM);
            return;
        };
        if samples > 4 {
            self.err(INVALID_OPERATION);
            return;
        }
        let sc = if samples > 1 { 4 } else { 1 };
        if sc > 1 && formats::sample_kind(fmt.wgpu) != 0 {
            self.err(INVALID_OPERATION);
            return;
        }
        let (w, h) = (w as u32, h as u32);
        let tex = (w > 0 && h > 0).then(|| {
            self.g.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("webgl renderbuffer"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: sc,
                dimension: wgpu::TextureDimension::D2,
                format: fmt.wgpu,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | if sc == 1 { wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING } else { wgpu::TextureUsages::empty() },
                view_formats: &[],
            })
        });
        let r = self.rbs.get_mut(&rid).unwrap_or_else(|| unreachable!());
        r.fmt = Some(fmt);
        r.w = w;
        r.h = h;
        r.samples = if sc > 1 { 4 } else { 0 };
        r.tex = tex;
        self.flush_gpu();
        self.epoch += 1;
        // New storage starts cleared (WebGL §5.14.7).
    }

    fn attach(&mut self, op: &str, a: &[Value]) {
        let n = |i: usize| a.get(i).map_or(0.0, Value::num);
        let u = |i: usize| n(i) as u32;
        let target = u(0);
        let fid = match target {
            FRAMEBUFFER => self.s.draw_fbo,
            DRAW_FRAMEBUFFER if self.webgl2 => self.s.draw_fbo,
            READ_FRAMEBUFFER if self.webgl2 => self.s.read_fbo,
            _ => {
                self.err(INVALID_ENUM);
                return;
            }
        };
        if fid == 0 {
            self.err(INVALID_OPERATION);
            return;
        }
        let point = u(1);
        let max_color = if self.webgl2 || self.ext.draw_buffers { 8 } else { 1 };
        let valid_point = (COLOR_ATTACHMENT0..COLOR_ATTACHMENT0 + max_color).contains(&point) || matches!(point, DEPTH_ATTACHMENT | STENCIL_ATTACHMENT | DEPTH_STENCIL_ATTACHMENT);
        if !valid_point {
            self.err(INVALID_ENUM);
            return;
        }
        let att = match op {
            "framebufferRenderbuffer" => {
                if u(2) != RENDERBUFFER {
                    self.err(INVALID_ENUM);
                    return;
                }
                let id = u(3);
                if id != 0 && !self.rbs.get(&id).is_some_and(|r| !r.deleted) {
                    self.err(INVALID_OPERATION);
                    return;
                }
                (id != 0).then_some(Attachment::Rb(id))
            }
            "framebufferTexture2D" => {
                let (tt, id, level) = (u(2), u(3), n(4) as i32);
                let Some((bind, face)) = face_of(tt).filter(|(b, _)| *b == TEXTURE_2D || *b == TEXTURE_CUBE_MAP) else {
                    self.err(INVALID_ENUM);
                    return;
                };
                if id != 0 {
                    let Some(t) = self.textures.get(&id).filter(|t| !t.deleted) else {
                        self.err(INVALID_OPERATION);
                        return;
                    };
                    if t.target != bind {
                        self.err(INVALID_OPERATION);
                        return;
                    }
                    if level < 0 || (!self.webgl2 && level != 0) || level > 14 {
                        self.err(INVALID_VALUE);
                        return;
                    }
                }
                (id != 0).then_some(Attachment::Tex(id, level.max(0) as u32, face as u32))
            }
            _ => {
                let (id, level, layer) = (u(2), n(3) as i32, n(4) as i32);
                if id != 0 {
                    let Some(t) = self.textures.get(&id).filter(|t| !t.deleted) else {
                        self.err(INVALID_OPERATION);
                        return;
                    };
                    if !matches!(t.target, TEXTURE_3D | TEXTURE_2D_ARRAY) {
                        self.err(INVALID_OPERATION);
                        return;
                    }
                    if level < 0 || layer < 0 {
                        self.err(INVALID_VALUE);
                        return;
                    }
                }
                (id != 0).then_some(Attachment::Tex(id, level.max(0) as u32, layer.max(0) as u32))
            }
        };
        self.flush_gpu();
        let f = self.fbos.get_mut(&fid).unwrap_or_else(|| unreachable!());
        match point {
            DEPTH_ATTACHMENT => f.depth = att,
            STENCIL_ATTACHMENT => f.stencil = att,
            DEPTH_STENCIL_ATTACHMENT => {
                f.depth = att;
                f.stencil = att;
            }
            p => f.color[(p - COLOR_ATTACHMENT0) as usize] = att,
        }
        self.epoch += 1;
    }

    fn attachment_parameter(&mut self, target: u32, point: u32, pname: u32) -> Value {
        let fid = match target {
            FRAMEBUFFER | DRAW_FRAMEBUFFER => self.s.draw_fbo,
            READ_FRAMEBUFFER => self.s.read_fbo,
            _ => {
                self.err(INVALID_ENUM);
                return Value::Null;
            }
        };
        if fid == 0 {
            if !self.webgl2 {
                self.err(INVALID_OPERATION);
                return Value::Null;
            }
            return match pname {
                FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE => Value::Num(f64::from(FRAMEBUFFER_DEFAULT)),
                _ => Value::Num(8.0),
            };
        }
        let f = &self.fbos[&fid];
        let att = match point {
            DEPTH_ATTACHMENT => f.depth,
            STENCIL_ATTACHMENT => f.stencil,
            DEPTH_STENCIL_ATTACHMENT => {
                if f.depth != f.stencil {
                    self.err(INVALID_OPERATION);
                    return Value::Null;
                }
                f.depth
            }
            p if (COLOR_ATTACHMENT0..COLOR_ATTACHMENT0 + 8).contains(&p) => f.color[(p - COLOR_ATTACHMENT0) as usize],
            _ => {
                self.err(INVALID_ENUM);
                return Value::Null;
            }
        };
        let Some(att) = att else {
            return match pname {
                FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE => Value::Num(f64::from(NONE)),
                FRAMEBUFFER_ATTACHMENT_OBJECT_NAME => Value::Null,
                _ => {
                    self.err(INVALID_OPERATION);
                    Value::Null
                }
            };
        };
        let obj = |kind: &str, id: u32| Value::Arr(vec![Value::Str("o".into()), Value::Str(kind.into()), Value::Num(f64::from(id))]);
        match (pname, att) {
            (FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE, Attachment::Rb(_)) => Value::Num(f64::from(RENDERBUFFER)),
            (FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE, Attachment::Tex(..)) => Value::Num(f64::from(TEXTURE)),
            (FRAMEBUFFER_ATTACHMENT_OBJECT_NAME, Attachment::Rb(id)) => obj("renderbuffer", id),
            (FRAMEBUFFER_ATTACHMENT_OBJECT_NAME, Attachment::Tex(id, ..)) => obj("texture", id),
            (FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL, Attachment::Tex(_, l, _)) => Value::Num(f64::from(l)),
            (FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE, Attachment::Tex(id, _, layer)) => {
                let cube = self.textures.get(&id).is_some_and(|t| t.target == TEXTURE_CUBE_MAP);
                Value::Num(if cube { f64::from(TEXTURE_CUBE_MAP_POSITIVE_X + layer) } else { 0.0 })
            }
            (FRAMEBUFFER_ATTACHMENT_TEXTURE_LAYER, Attachment::Tex(_, _, layer)) if self.webgl2 => Value::Num(f64::from(layer)),
            (FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE, _) if self.webgl2 => Value::Num(f64::from(UNSIGNED_NORMALIZED)),
            (FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING, _) if self.webgl2 => Value::Num(f64::from(LINEAR)),
            (FRAMEBUFFER_ATTACHMENT_RED_SIZE | FRAMEBUFFER_ATTACHMENT_GREEN_SIZE | FRAMEBUFFER_ATTACHMENT_BLUE_SIZE | FRAMEBUFFER_ATTACHMENT_ALPHA_SIZE, _) if self.webgl2 => Value::Num(8.0),
            (FRAMEBUFFER_ATTACHMENT_DEPTH_SIZE, _) if self.webgl2 => Value::Num(24.0),
            (FRAMEBUFFER_ATTACHMENT_STENCIL_SIZE, _) if self.webgl2 => Value::Num(8.0),
            _ => {
                self.err(INVALID_ENUM);
                Value::Null
            }
        }
    }

    /// `generateMipmap`, on the CPU with a box filter.
    #[allow(clippy::cast_possible_truncation)]
    fn generate_mipmap(&mut self, target: u32) {
        let Some(id) = self.bound_texture(target) else { return };
        let t = &self.textures[&id];
        let faces = if target == TEXTURE_CUBE_MAP { 6 } else { 1 };
        let base = t.base_level;
        let Some(b) = t.level(0, base) else {
            self.err(INVALID_OPERATION);
            return;
        };
        if (!self.webgl2 && (!is_pot(b.w) || !is_pot(b.h))) || formats::is_depth(b.fmt.wgpu) || formats::sample_kind(b.fmt.wgpu) != 0 || matches!(b.fmt.wgpu, F::Rgb9e5Ufloat | F::Rgba8Snorm | F::Rg8Snorm | F::R8Snorm) {
            self.err(INVALID_OPERATION);
            return;
        }
        if target == TEXTURE_3D || target == TEXTURE_2D_ARRAY {
            // Not generated for these targets; levels stay as they are.
            return;
        }
        let Some(g) = t.gpu.as_ref() else { return };
        let (tex, fmt) = (g.tex.clone(), g.fmt);
        let top = mip_count(b.w, b.h, 1) - 1 + base;
        let immutable_top = t.immutable.map(|m| m - 1);
        let top = immutable_top.map_or(top, |m| top.min(m));
        self.flush_gpu();
        for face in 0..faces {
            let mut cur: Vec<[f64; 4]> = {
                let raw = self.read_texture(&tex, fmt, base, face as u32, 0, 0, b.w, b.h);
                let bpp = formats::texel_size(fmt) as usize;
                raw.chunks_exact(bpp).map(|p| formats::decode_texel(p, fmt)).collect()
            };
            let (mut w, mut h) = (b.w, b.h);
            for l in base + 1..=top {
                let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
                let mut next = Vec::with_capacity((nw * nh) as usize);
                for y in 0..nh {
                    for x in 0..nw {
                        let mut acc = [0.0; 4];
                        let mut k = 0.0;
                        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                            let sx = (x * 2 + dx).min(w - 1);
                            let sy = (y * 2 + dy).min(h - 1);
                            let p = cur[(sy * w + sx) as usize];
                            for c in 0..4 {
                                acc[c] += p[c];
                            }
                            k += 1.0;
                        }
                        next.push(acc.map(|v| v / k));
                    }
                }
                let mut bytes = Vec::new();
                for p in &next {
                    formats::encode(*p, fmt, &mut bytes);
                }
                let tt = self.textures.get_mut(&id).unwrap_or_else(|| unreachable!());
                let lv = &mut tt.levels[face];
                if lv.len() <= l as usize {
                    lv.resize(l as usize + 1, None);
                }
                lv[l as usize] = Some(Level { w: nw, h: nh, d: 1, fmt: b.fmt });
                if tt.gpu.as_ref().is_some_and(|g| l < g.mips) {
                    self.write_texels(id, l, face as u32, 0, 0, 0, nw, nh, 1, &bytes);
                }
                cur = next;
                (w, h) = (nw, nh);
            }
        }
    }

    /// `copyTexImage2D(target, level, internal, x, y, w, h, border)` and
    /// `copyTexSubImage2D/3D(target, level, xoff, yoff, zoff, x, y, w, h)`.
    #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
    fn copy_tex(&mut self, whole: bool, a: &[Value]) {
        let n = |i: usize| a.get(i).map_or(0.0, Value::num);
        let (target, level) = (n(0) as u32, n(1) as i32);
        let Some((bind, face)) = face_of(target) else {
            self.err(INVALID_ENUM);
            return;
        };
        let (x, y, w, h) = if whole { (n(3) as i32, n(4) as i32, n(5) as i32, n(6) as i32) } else { (n(5) as i32, n(6) as i32, n(7) as i32, n(8) as i32) };
        if w < 0 || h < 0 || level < 0 {
            self.err(INVALID_VALUE);
            return;
        }
        let (vals, src_fmt) = match self.read_rect(x, y, w as u32, h as u32) {
            Ok(v) => v,
            Err(e) => {
                self.err(if e == INVALID_OPERATION { INVALID_OPERATION } else { e });
                return;
            }
        };
        if whole {
            let internal = n(2) as u32;
            if n(7) as i32 != 0 {
                self.err(INVALID_VALUE);
                return;
            }
            if (internal == ALPHA || internal == LUMINANCE_ALPHA || internal == RGBA)
                && src_fmt.base == RGB {
                    self.err(INVALID_OPERATION);
                    return;
                }
            if !matches!(internal, RGBA | RGB | ALPHA | LUMINANCE | LUMINANCE_ALPHA) && !(self.webgl2 && formats::sized(internal, true, &self.ext).is_some()) {
                self.err(INVALID_ENUM);
                return;
            }
            let fmt_ty = if matches!(internal, RGBA | RGB | ALPHA | LUMINANCE | LUMINANCE_ALPHA) { (internal, UNSIGNED_BYTE) } else { (RGBA, UNSIGNED_BYTE) };
            let data: Vec<u8> = vals.iter().flat_map(|c| formats::project(*c, fmt_ty.0).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)).collect();
            let fmt_ty = if formats::sized(internal, true, &self.ext).is_some_and(|f| f.base == RGB) { (RGB, UNSIGNED_BYTE) } else { fmt_ty };
            let saved = (self.s.unpack_flip_y, self.s.unpack_premultiply, self.s.unpack_alignment, self.s.unpack_row_length, self.s.unpack_skip_pixels, self.s.unpack_skip_rows);
            (self.s.unpack_flip_y, self.s.unpack_premultiply, self.s.unpack_alignment, self.s.unpack_row_length, self.s.unpack_skip_pixels, self.s.unpack_skip_rows) = (false, false, 1, 0, 0, 0);
            let rgba_data: Vec<u8> = if fmt_ty.0 == RGBA { data } else { vals.iter().flat_map(|c| formats::project(*c, fmt_ty.0).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)).collect() };
            let packed: Vec<u8> = match fmt_ty.0 {
                RGB => rgba_data.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect(),
                LUMINANCE => rgba_data.as_chunks::<4>().0.iter().map(|p| p[0]).collect(),
                ALPHA => rgba_data.as_chunks::<4>().0.iter().map(|p| p[3]).collect(),
                LUMINANCE_ALPHA => rgba_data.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[3]]).collect(),
                _ => rgba_data,
            };
            self.tex_image(target, level, internal, w, h, 1, 0, fmt_ty.0, fmt_ty.1, Some(&packed), None);
            (self.s.unpack_flip_y, self.s.unpack_premultiply, self.s.unpack_alignment, self.s.unpack_row_length, self.s.unpack_skip_pixels, self.s.unpack_skip_rows) = saved;
            return;
        }
        let Some(id) = self.bound_texture(bind) else { return };
        let Some(lv) = self.textures.get(&id).and_then(|t| t.level(face, level as u32)) else {
            self.err(INVALID_OPERATION);
            return;
        };
        let (xo, yo, zo) = (n(2) as i32, n(3) as i32, n(4) as i32);
        if xo < 0 || yo < 0 || zo < 0 || (xo + w) as u32 > lv.w || (yo + h) as u32 > lv.h {
            self.err(INVALID_VALUE);
            return;
        }
        let mut bytes = Vec::new();
        for c in &vals {
            formats::encode(formats::project(*c, lv.fmt.base), lv.fmt.wgpu, &mut bytes);
        }
        let layer = if bind == TEXTURE_CUBE_MAP { face as u32 } else { 0 };
        self.write_texels(id, level as u32, layer, xo as u32, yo as u32, zo as u32, w as u32, h as u32, 1, &bytes);
    }

    /// `blitFramebuffer` for colour, through the CPU; depth and stencil
    /// are copied when the rectangles match.
    #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    fn blit(&mut self, src: [i32; 4], dst: [i32; 4], mask: u32, filter: u32) {
        if !self.webgl2 {
            self.err(INVALID_OPERATION);
            return;
        }
        if mask & !(COLOR_BUFFER_BIT | DEPTH_BUFFER_BIT | STENCIL_BUFFER_BIT) != 0 {
            self.err(INVALID_VALUE);
            return;
        }
        if !matches!(filter, NEAREST | LINEAR) {
            self.err(INVALID_ENUM);
            return;
        }
        if mask & COLOR_BUFFER_BIT == 0 {
            return;
        }
        // Resolve a multisampled read framebuffer by rendering it.
        let msaa_src = self.s.read_fbo != 0
            && self.fbos.get(&self.s.read_fbo).and_then(|f| f.color.get((f.read_buffer.wrapping_sub(COLOR_ATTACHMENT0)) as usize).copied().flatten()).is_some_and(|a| matches!(a, Attachment::Rb(id) if self.rbs.get(&id).is_some_and(|r| r.samples > 1)));
        if msaa_src {
            self.resolve_blit();
            return;
        }
        let (sw, sh) = ((src[2] - src[0]).unsigned_abs(), (src[3] - src[1]).unsigned_abs());
        let (sx, sy) = (src[0].min(src[2]), src[1].min(src[3]));
        let (vals, _) = match self.read_rect(sx, sy, sw, sh) {
            Ok(v) => v,
            Err(e) => {
                self.err(e);
                return;
            }
        };
        let t = match self.target() {
            Ok(t) => t,
            Err(_) => {
                self.err(INVALID_FRAMEBUFFER_OPERATION);
                return;
            }
        };
        let (dx0, dy0, dx1, dy1) = (dst[0], dst[1], dst[2], dst[3]);
        let (dw, dh) = ((dx1 - dx0).unsigned_abs(), (dy1 - dy0).unsigned_abs());
        if dw == 0 || dh == 0 || sw == 0 || sh == 0 {
            return;
        }
        let flip_x = (src[2] < src[0]) != (dx1 < dx0);
        let flip_y = (src[3] < src[1]) != (dy1 < dy0);
        let (ox, oy) = (dx0.min(dx1), dy0.min(dy1));
        // Clip the destination to the target.
        let cx0 = ox.max(0);
        let cy0 = oy.max(0);
        let cx1 = (ox + dw as i32).min(t.w as i32);
        let cy1 = (oy + dh as i32).min(t.h as i32);
        if cx1 <= cx0 || cy1 <= cy0 {
            return;
        }
        self.flush_gpu();
        for (i, c) in t.colors.iter().enumerate() {
            let Some((_, _, fmt)) = c else { continue };
            let Some(Attachment::Tex(..) | Attachment::Rb(..)) = (if self.s.draw_fbo == 0 { Some(Attachment::Rb(0)) } else { self.fbos[&self.s.draw_fbo].color[i] }) else { continue };
            let mut out = Vec::new();
            for y in cy0..cy1 {
                for x in cx0..cx1 {
                    let fx = (f64::from(x - ox) + 0.5) / f64::from(dw);
                    let fy = (f64::from(y - oy) + 0.5) / f64::from(dh);
                    let fx = if flip_x { 1.0 - fx } else { fx };
                    let fy = if flip_y { 1.0 - fy } else { fy };
                    let px = ((fx * f64::from(sw)) as u32).min(sw - 1);
                    let py = ((fy * f64::from(sh)) as u32).min(sh - 1);
                    formats::encode(vals[(py * sw + px) as usize], *fmt, &mut out);
                }
            }
            let (w, h) = ((cx1 - cx0) as u32, (cy1 - cy0) as u32);
            let tex = if self.s.draw_fbo == 0 {
                self.settle_default();
                if self.attrs.antialias {
                    // The multisampled buffer is what draws continue on.
                    self.err(INVALID_OPERATION);
                    return;
                }
                self.fb.color.clone()
            } else {
                match self.fbos[&self.s.draw_fbo].color[i] {
                    Some(Attachment::Tex(id, level, layer)) => {
                        self.write_texels(id, level, layer, cx0 as u32, cy0 as u32, 0, w, h, 1, &out);
                        continue;
                    }
                    Some(Attachment::Rb(id)) => match self.rbs.get(&id).and_then(|r| r.tex.clone()) {
                        Some(t) => t,
                        None => continue,
                    },
                    None => continue,
                }
            };
            self.g.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d { x: cx0 as u32, y: cy0 as u32, z: 0 }, aspect: wgpu::TextureAspect::All },
                &out,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * formats::texel_size(*fmt)), rows_per_image: Some(h) },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
        }
        if self.s.draw_fbo == 0 {
            self.dirty = true;
        }
    }

    /// Resolves the multisampled read buffer into the draw framebuffer's
    /// first colour image (whole images, as WebGL requires equal rects).
    fn resolve_blit(&mut self) {
        let f = &self.fbos[&self.s.read_fbo];
        let Some(Attachment::Rb(rid)) = f.color[(f.read_buffer - COLOR_ATTACHMENT0) as usize] else { return };
        let Some(src) = self.rbs.get(&rid).and_then(|r| r.tex.clone()) else { return };
        let dst_view = if self.s.draw_fbo == 0 {
            self.settle_default();
            if self.attrs.antialias {
                self.err(INVALID_OPERATION);
                return;
            }
            self.dirty = true;
            self.fb.color.create_view(&wgpu::TextureViewDescriptor::default())
        } else {
            let Some(a) = self.fbos.get(&self.s.draw_fbo).and_then(|f| f.color[0]) else { return };
            match self.attachment_view(a) {
                Some(v) => v.0,
                None => return,
            }
        };
        self.flush_gpu();
        let sv = src.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = self.g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let _pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("webgl resolve"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &sv, depth_slice: None, resolve_target: Some(&dst_view), ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        self.g.queue.submit([enc.finish()]);
    }
}

/// Reduces values to what a client type holds.
fn quantize(c: [f64; 4], ty: u32) -> [f64; 4] {
    let q = |v: f64, bits: u32| {
        let m = f64::from((1u32 << bits) - 1);
        (v * m).round() / m
    };
    match ty {
        UNSIGNED_SHORT_4_4_4_4 => c.map(|v| q(v, 4)),
        UNSIGNED_SHORT_5_5_5_1 => [q(c[0], 5), q(c[1], 5), q(c[2], 5), q(c[3], 1)],
        UNSIGNED_SHORT_5_6_5 => [q(c[0], 5), q(c[1], 6), q(c[2], 5), c[3]],
        _ => c,
    }
}
