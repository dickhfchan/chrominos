//! Drawing: render targets, pipelines, vertex fetch and clears.
//!
//! Consecutive draws to the same target share one render pass; the pass
//! ends when the target changes, or before anything that must see its
//! results (copies, readback, buffer and texture writes).

use crate::consts::*;
use crate::context::{Attachment, Context, SamplerParams, Value};
use crate::formats;
use crate::glsl::{self, Kind};
use std::rc::Rc;
use wgpu::TextureFormat as F;
use wgpu::util::DeviceExt;

/// What a pipeline depends on.
/// A colour target in a pipeline key: format, blend state, write mask.
type ColorTarget = (F, Option<[u32; 6]>, u8);

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) struct PipeKey {
    program: (u32, u32),
    vertex: Vec<(u32, wgpu::VertexFormat, u64, bool)>,
    topology: wgpu::PrimitiveTopology,
    strip: Option<wgpu::IndexFormat>,
    colors: Vec<Option<ColorTarget>>,
    depth: Option<(F, bool, u32, [u32; 14])>,
    samples: u32,
    cull: Option<wgpu::Face>,
    ccw: bool,
    a2c: bool,
    bias: (i32, u32),
    layout: LayoutKey,
}

/// What a bind group layout set depends on: per sampler slot its view
/// dimension, sample type and sampler type; the number of uniform blocks.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) struct LayoutKey {
    slots: Vec<(wgpu::TextureViewDimension, u8)>,
    blocks: u32,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) struct SamplerKey {
    addr: [u32; 3],
    filters: [u32; 3],
    lod: (u32, u32),
    compare: Option<u32>,
    aniso: u16,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) struct ClearKey {
    colors: Vec<Option<(F, u8, bool)>>,
    depth: Option<(F, bool, bool, u32)>,
    samples: u32,
}

/// The attachments of the current draw framebuffer.
pub(crate) struct Target {
    pub key: (u32, u64, [u32; 8]),
    pub colors: Vec<Option<(wgpu::TextureView, Option<wgpu::TextureView>, F)>>,
    pub depth: Option<(wgpu::TextureView, F)>,
    pub samples: u32,
    pub w: u32,
    pub h: u32,
    /// Whether the depth (and stencil) attachment has those aspects.
    pub has_depth: bool,
    pub has_stencil: bool,
}

/// The open render pass.
pub(crate) struct OpenPass {
    pub key: (u32, u64, [u32; 8]),
    pub pass: wgpu::RenderPass<'static>,
}

fn blend_factor(f: u32) -> wgpu::BlendFactor {
    use wgpu::BlendFactor as B;
    match f {
        ZERO => B::Zero,
        ONE => B::One,
        SRC_COLOR => B::Src,
        ONE_MINUS_SRC_COLOR => B::OneMinusSrc,
        DST_COLOR => B::Dst,
        ONE_MINUS_DST_COLOR => B::OneMinusDst,
        SRC_ALPHA => B::SrcAlpha,
        ONE_MINUS_SRC_ALPHA => B::OneMinusSrcAlpha,
        DST_ALPHA => B::DstAlpha,
        ONE_MINUS_DST_ALPHA => B::OneMinusDstAlpha,
        CONSTANT_COLOR => B::Constant,
        ONE_MINUS_CONSTANT_COLOR => B::OneMinusConstant,
        // wgpu has one blend constant; GL's constant alpha is its alpha.
        CONSTANT_ALPHA => B::Constant,
        ONE_MINUS_CONSTANT_ALPHA => B::OneMinusConstant,
        SRC_ALPHA_SATURATE => B::SrcAlphaSaturated,
        _ => B::One,
    }
}

fn blend_op(m: u32) -> wgpu::BlendOperation {
    match m {
        FUNC_SUBTRACT => wgpu::BlendOperation::Subtract,
        FUNC_REVERSE_SUBTRACT => wgpu::BlendOperation::ReverseSubtract,
        MIN => wgpu::BlendOperation::Min,
        MAX => wgpu::BlendOperation::Max,
        _ => wgpu::BlendOperation::Add,
    }
}

fn compare(f: u32) -> wgpu::CompareFunction {
    use wgpu::CompareFunction as C;
    match f {
        NEVER => C::Never,
        LESS => C::Less,
        EQUAL => C::Equal,
        LEQUAL => C::LessEqual,
        GREATER => C::Greater,
        NOTEQUAL => C::NotEqual,
        GEQUAL => C::GreaterEqual,
        _ => C::Always,
    }
}

fn stencil_op(o: u32) -> wgpu::StencilOperation {
    use wgpu::StencilOperation as S;
    match o {
        ZERO => S::Zero,
        REPLACE => S::Replace,
        INCR => S::IncrementClamp,
        DECR => S::DecrementClamp,
        INVERT => S::Invert,
        INCR_WRAP => S::IncrementWrap,
        DECR_WRAP => S::DecrementWrap,
        _ => S::Keep,
    }
}

/// The wgpu vertex format that reads an attribute as GL does, or `None`
/// when it has to be converted first.
fn vertex_format(size: u32, ty: u32, norm: bool, integer: bool) -> Option<wgpu::VertexFormat> {
    use wgpu::VertexFormat as V;
    Some(match (ty, size, norm || integer) {
        (FLOAT, 1, _) if !integer => V::Float32,
        (FLOAT, 2, _) if !integer => V::Float32x2,
        (FLOAT, 3, _) if !integer => V::Float32x3,
        (FLOAT, 4, _) if !integer => V::Float32x4,
        (HALF_FLOAT | HALF_FLOAT_OES, 1, _) if !integer => V::Float16,
        (HALF_FLOAT | HALF_FLOAT_OES, 2, _) if !integer => V::Float16x2,
        (HALF_FLOAT | HALF_FLOAT_OES, 4, _) if !integer => V::Float16x4,
        (UNSIGNED_BYTE, 1, true) => if integer { V::Uint8 } else { V::Unorm8 },
        (UNSIGNED_BYTE, 2, true) => if integer { V::Uint8x2 } else { V::Unorm8x2 },
        (UNSIGNED_BYTE, 4, true) => if integer { V::Uint8x4 } else { V::Unorm8x4 },
        (BYTE, 1, true) => if integer { V::Sint8 } else { V::Snorm8 },
        (BYTE, 2, true) => if integer { V::Sint8x2 } else { V::Snorm8x2 },
        (BYTE, 4, true) => if integer { V::Sint8x4 } else { V::Snorm8x4 },
        (UNSIGNED_SHORT, 1, true) => if integer { V::Uint16 } else { V::Unorm16 },
        (UNSIGNED_SHORT, 2, true) => if integer { V::Uint16x2 } else { V::Unorm16x2 },
        (UNSIGNED_SHORT, 4, true) => if integer { V::Uint16x4 } else { V::Unorm16x4 },
        (SHORT, 1, true) => if integer { V::Sint16 } else { V::Snorm16 },
        (SHORT, 2, true) => if integer { V::Sint16x2 } else { V::Snorm16x2 },
        (SHORT, 4, true) => if integer { V::Sint16x4 } else { V::Snorm16x4 },
        (INT, 1, _) if integer => V::Sint32,
        (INT, 2, _) if integer => V::Sint32x2,
        (INT, 3, _) if integer => V::Sint32x3,
        (INT, 4, _) if integer => V::Sint32x4,
        (UNSIGNED_INT, 1, _) if integer => V::Uint32,
        (UNSIGNED_INT, 2, _) if integer => V::Uint32x2,
        (UNSIGNED_INT, 3, _) if integer => V::Uint32x3,
        (UNSIGNED_INT, 4, _) if integer => V::Uint32x4,
        _ => return None,
    })
}

/// Reads component `c` of the attribute element at `at` as GL converts it.
#[allow(clippy::cast_precision_loss)]
fn read_component(d: &[u8], at: usize, ty: u32, norm: bool) -> f64 {
    let g = |n: usize| d.get(at..at + n);
    match ty {
        FLOAT => g(4).map_or(0.0, |b| f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))),
        HALF_FLOAT | HALF_FLOAT_OES => g(2).map_or(0.0, |b| formats::decode(&[b[0], b[1]], RED, HALF_FLOAT)[0]),
        UNSIGNED_BYTE => g(1).map_or(0.0, |b| if norm { f64::from(b[0]) / 255.0 } else { f64::from(b[0]) }),
        BYTE => g(1).map_or(0.0, |b| {
            let v = f64::from(b[0] as i8);
            if norm { (v / 127.0).max(-1.0) } else { v }
        }),
        UNSIGNED_SHORT => g(2).map_or(0.0, |b| {
            let v = f64::from(u16::from_le_bytes([b[0], b[1]]));
            if norm { v / 65535.0 } else { v }
        }),
        SHORT => g(2).map_or(0.0, |b| {
            let v = f64::from(i16::from_le_bytes([b[0], b[1]]));
            if norm { (v / 32767.0).max(-1.0) } else { v }
        }),
        UNSIGNED_INT => g(4).map_or(0.0, |b| {
            let v = f64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            if norm { v / 4_294_967_295.0 } else { v }
        }),
        INT => g(4).map_or(0.0, |b| {
            let v = f64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            if norm { (v / 2_147_483_647.0).max(-1.0) } else { v }
        }),
        _ => 0.0,
    }
}

/// The 2_10_10_10 packed attribute types, as four components.
fn read_packed(d: &[u8], at: usize, signed: bool, norm: bool) -> [f64; 4] {
    let v = d.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let field = |shift: u32, bits: u32| -> f64 {
        let raw = (v >> shift) & ((1 << bits) - 1);
        if signed {
            let s = (i64::from(raw) << (64 - bits)) >> (64 - bits);
            #[allow(clippy::cast_precision_loss)]
            let x = s as f64;
            if norm { (x / f64::from((1u32 << (bits - 1)) - 1)).max(-1.0) } else { x }
        } else if norm {
            f64::from(raw) / f64::from((1u32 << bits) - 1)
        } else {
            f64::from(raw)
        }
    };
    [field(0, 10), field(10, 10), field(20, 10), field(30, 2)]
}

impl Context {
    /// Ends the open render pass and submits recorded commands.
    pub(crate) fn flush_gpu(&mut self) {
        self.pass = None;
        if let Some(enc) = self.enc.take() {
            self.g.queue.submit([enc.finish()]);
        }
    }

    fn encoder(&mut self) -> &mut wgpu::CommandEncoder {
        self.enc.get_or_insert_with(|| self.g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("webgl") }))
    }

    /// The draw framebuffer's attachments, or its status if incomplete.
    pub(crate) fn target(&mut self) -> Result<Target, u32> {
        let fid = self.s.draw_fbo;
        if fid == 0 {
            let color = self.fb.color.create_view(&wgpu::TextureViewDescriptor::default());
            let (view, resolve) = match &self.fb.msaa {
                Some(m) => (m.create_view(&wgpu::TextureViewDescriptor::default()), Some(color)),
                None => (color, None),
            };
            let colors = if self.s.default_draw_buffer == NONE { vec![None] } else { vec![Some((view, resolve, F::Rgba8Unorm))] };
            return Ok(Target {
                key: (0, self.fb_gen, [0; 8]),
                colors,
                depth: self.fb.depth.as_ref().map(|d| (d.create_view(&wgpu::TextureViewDescriptor::default()), F::Depth24PlusStencil8)),
                samples: if self.attrs.antialias { 4 } else { 1 },
                w: self.width,
                h: self.height,
                has_depth: self.attrs.depth,
                has_stencil: self.attrs.stencil,
            });
        }
        let status = self.fbo_status(fid);
        if status != FRAMEBUFFER_COMPLETE {
            return Err(status);
        }
        let f = &self.fbos[&fid];
        let draw_buffers = f.draw_buffers;
        let color_att = f.color;
        let (dep, sten) = (f.depth, f.stencil);
        let mut colors = Vec::new();
        let (mut w, mut h, mut samples) = (0, 0, 1);
        let last = (0..8).rev().find(|&i| draw_buffers[i] != NONE && color_att[i].is_some()).map_or(0, |i| i + 1);
        for (i, db) in draw_buffers.iter().enumerate().take(last.max(1)) {
            let att = if *db == NONE { None } else { color_att[i] };
            match att.and_then(|a| self.attachment_view(a)) {
                Some((v, fmt, aw, ah, s)) => {
                    (w, h, samples) = (aw, ah, s);
                    colors.push(Some((v, None, fmt)));
                }
                None => colors.push(None),
            }
        }
        let mut depth = None;
        let (mut has_depth, mut has_stencil) = (false, false);
        if let Some(a) = dep.or(sten)
            && let Some((v, fmt, aw, ah, s)) = self.attachment_view(a) {
                (w, h, samples) = (aw, ah, s);
                has_depth = fmt.has_depth_aspect() && dep.is_some();
                has_stencil = fmt.has_stencil_aspect() && sten.is_some();
                depth = Some((v, fmt));
            }
        if w == 0 {
            // Attachments without drawable formats: size from the first.
            if let Some(a) = color_att.iter().flatten().next()
                && let Some((_, _, aw, ah, s)) = self.attachment_view(*a) {
                    (w, h, samples) = (aw, ah, s);
                }
        }
        Ok(Target { key: (fid, self.epoch, draw_buffers), colors, depth, samples, w, h, has_depth, has_stencil })
    }

    /// A view of one attachment's image: view, format, size, samples.
    pub(crate) fn attachment_view(&mut self, a: Attachment) -> Option<(wgpu::TextureView, F, u32, u32, u32)> {
        match a {
            Attachment::Rb(id) => {
                let rb = self.rbs.get(&id)?;
                let t = rb.tex.as_ref()?;
                Some((t.create_view(&wgpu::TextureViewDescriptor::default()), t.format(), rb.w, rb.h, t.sample_count()))
            }
            Attachment::Tex(id, level, layer) => {
                let t = self.textures.get(&id)?;
                let g = t.gpu.as_ref()?;
                let lv = t.level(layer_face(t.target, layer), level)?;
                let three_d = t.target == TEXTURE_3D;
                let view = g.tex.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(if three_d { wgpu::TextureViewDimension::D3 } else { wgpu::TextureViewDimension::D2 }),
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    base_array_layer: if three_d { 0 } else { layer },
                    array_layer_count: Some(1),
                    ..Default::default()
                });
                Some((view, g.fmt, lv.w, lv.h, 1))
            }
        }
    }

    /// Opens (or keeps) a render pass on the draw framebuffer.
    fn begin_pass(&mut self, t: &Target) {
        if self.pass.as_ref().is_some_and(|p| p.key == t.key) {
            return;
        }
        self.pass = None;
        let clear = t.key.0 == 0 && self.pending_clear;
        if clear {
            self.pending_clear = false;
        }
        let a = if self.attrs.alpha { 0.0 } else { 1.0 };
        let colors: Vec<Option<wgpu::RenderPassColorAttachment<'_>>> = t
            .colors
            .iter()
            .map(|c| {
                c.as_ref().map(|(v, r, _)| wgpu::RenderPassColorAttachment {
                    view: v,
                    depth_slice: None,
                    resolve_target: r.as_ref(),
                    ops: wgpu::Operations { load: if clear { wgpu::LoadOp::Clear(wgpu::Color { r: 0.0, g: 0.0, b: 0.0, a }) } else { wgpu::LoadOp::Load }, store: wgpu::StoreOp::Store },
                })
            })
            .collect();
        let depth = t.depth.as_ref().map(|(v, f)| wgpu::RenderPassDepthStencilAttachment {
            view: v,
            depth_ops: f.has_depth_aspect().then_some(wgpu::Operations { load: if clear { wgpu::LoadOp::Clear(1.0) } else { wgpu::LoadOp::Load }, store: wgpu::StoreOp::Store }),
            stencil_ops: f.has_stencil_aspect().then_some(wgpu::Operations { load: if clear { wgpu::LoadOp::Clear(0) } else { wgpu::LoadOp::Load }, store: wgpu::StoreOp::Store }),
        });
        let key = t.key;
        let enc = self.encoder();
        let pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("webgl"), color_attachments: &colors, depth_stencil_attachment: depth, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None }).forget_lifetime();
        self.pass = Some(OpenPass { key, pass });
    }

    /// Applies a pending clear of the drawing buffer.
    pub(crate) fn settle_default(&mut self) {
        if self.pending_clear {
            let saved = (self.s.draw_fbo, self.s.default_draw_buffer);
            self.s.draw_fbo = 0;
            self.s.default_draw_buffer = BACK;
            if let Ok(t) = self.target() {
                self.begin_pass(&t);
            }
            (self.s.draw_fbo, self.s.default_draw_buffer) = saved;
        }
        self.flush_gpu();
    }

    /// The scissor rectangle for the target: the viewport, the scissor box
    /// if enabled, and the target, intersected. `None` if empty.
    fn clip_rect(&self, t: &Target, with_viewport: bool) -> Option<(u32, u32, u32, u32)> {
        let (mut x0, mut y0, mut x1, mut y1) = (0i64, 0i64, i64::from(t.w), i64::from(t.h));
        let mut cut = |r: [i32; 4]| {
            x0 = x0.max(i64::from(r[0]));
            y0 = y0.max(i64::from(r[1]));
            x1 = x1.min(i64::from(r[0]) + i64::from(r[2]));
            y1 = y1.min(i64::from(r[1]) + i64::from(r[3]));
        };
        if with_viewport {
            cut(self.s.viewport);
        }
        if self.s.scissor_test {
            cut(self.s.scissor);
        }
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let c = |v: i64| u32::try_from(v).unwrap_or(0);
        Some((c(x0), c(y0), c(x1 - x0), c(y1 - y0)))
    }

    // ---- draws -------------------------------------------------------------------

    /// `drawArrays`/`drawElements` and their instanced forms.
    #[allow(clippy::too_many_lines, clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
    pub(crate) fn draw(&mut self, mode: u32, first: i32, count: i32, elements: Option<(u32, f64)>, instances: i32) {
        if mode > TRIANGLE_FAN {
            self.err(INVALID_ENUM);
            return;
        }
        if first < 0 || count < 0 || instances < 0 {
            self.err(INVALID_VALUE);
            return;
        }
        if let Some((ty, off)) = elements {
            if !(ty == UNSIGNED_BYTE || ty == UNSIGNED_SHORT || (ty == UNSIGNED_INT && self.ext.element_index_uint)) {
                self.err(INVALID_ENUM);
                return;
            }
            if off < 0.0 {
                self.err(INVALID_VALUE);
                return;
            }
            if !(off as u64).is_multiple_of(u64::from(crate::context::type_size(ty).min(if ty == UNSIGNED_BYTE { 1 } else { 4 }))) {
                self.err(INVALID_OPERATION);
                return;
            }
        }
        let Some(prog) = self.programs.get(&self.s.program) else {
            self.err(INVALID_OPERATION);
            return;
        };
        let Some(linked) = prog.linked.clone() else {
            self.err(INVALID_OPERATION);
            return;
        };
        let target = match self.target() {
            Ok(t) => t,
            Err(_) => {
                self.err(INVALID_FRAMEBUFFER_OPERATION);
                return;
            }
        };
        // Feedback loop: a texture sampled while it is a draw attachment.
        if self.s.draw_fbo != 0 && self.feedback_loop(&linked) {
            self.err(INVALID_OPERATION);
            return;
        }
        if count == 0 || instances == 0 || self.s.rasterizer_discard {
            return;
        }
        // Indices: read them on the CPU for bounds, conversion and the
        // primitives wgpu lacks.
        let mut max_vertex: u64 = (first as u64) + (count as u64);
        let mut indices: Option<(Vec<u32>, bool)> = None;
        let mut index_buffer: Option<(wgpu::Buffer, wgpu::IndexFormat, u64)> = None;
        if let Some((ty, off)) = elements {
            let eid = self.vao().element;
            let Some(eb) = self.buffers.get(&eid) else {
                self.err(INVALID_OPERATION);
                return;
            };
            let size = crate::context::type_size(ty) as usize;
            let (start, end) = (off as usize, off as usize + count as usize * size);
            if end > eb.data.len() {
                self.err(INVALID_OPERATION);
                return;
            }
            let raw = &eb.data[start..end];
            let restart = match ty {
                UNSIGNED_BYTE => 0xff,
                UNSIGNED_SHORT => 0xffff,
                _ => u32::MAX,
            };
            let idx: Vec<u32> = match ty {
                UNSIGNED_BYTE => raw.iter().map(|b| u32::from(*b)).collect(),
                UNSIGNED_SHORT => raw.as_chunks::<2>().0.iter().map(|c| u32::from(u16::from_le_bytes([c[0], c[1]]))).collect(),
                _ => raw.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
            };
            let webgl2 = self.webgl2;
            max_vertex = idx.iter().filter(|&&i| !(webgl2 && i == restart)).map(|&i| u64::from(i) + 1).max().unwrap_or(0);
            if matches!(mode, LINE_LOOP | TRIANGLE_FAN) || ty == UNSIGNED_BYTE {
                let mapped: Vec<u32> = idx.iter().map(|&i| if i == restart { u32::MAX } else { i }).collect();
                indices = Some((mapped, true));
            } else {
                let fmt = if ty == UNSIGNED_SHORT { wgpu::IndexFormat::Uint16 } else { wgpu::IndexFormat::Uint32 };
                let Some(buf) = self.gpu_buffer(eid) else { return };
                index_buffer = Some((buf, fmt, off as u64));
            }
        } else if matches!(mode, LINE_LOOP | TRIANGLE_FAN) {
            indices = Some(((first as u32..(first + count) as u32).collect(), false));
        }
        // Generated index lists for LINE_LOOP and TRIANGLE_FAN.
        let (topology, strip) = match mode {
            POINTS => (wgpu::PrimitiveTopology::PointList, None),
            LINES | LINE_LOOP => (wgpu::PrimitiveTopology::LineList, None),
            LINE_STRIP => (wgpu::PrimitiveTopology::LineStrip, None),
            TRIANGLE_STRIP => (wgpu::PrimitiveTopology::TriangleStrip, None),
            _ => (wgpu::PrimitiveTopology::TriangleList, None),
        };
        let mut draw_count = count as u32;
        if let Some((idx, _)) = &indices {
            let list: Vec<u32> = match mode {
                LINE_LOOP => {
                    let mut out = Vec::new();
                    for seg in idx.split(|&i| i == u32::MAX) {
                        if seg.len() < 2 {
                            continue;
                        }
                        for w in seg.windows(2) {
                            out.extend([w[0], w[1]]);
                        }
                        out.extend([seg[seg.len() - 1], seg[0]]);
                    }
                    out
                }
                TRIANGLE_FAN => {
                    let mut out = Vec::new();
                    for seg in idx.split(|&i| i == u32::MAX) {
                        for k in 1..seg.len().saturating_sub(1) {
                            out.extend([seg[0], seg[k], seg[k + 1]]);
                        }
                    }
                    out
                }
                LINES | TRIANGLES | POINTS => idx.iter().copied().filter(|&i| i != u32::MAX).collect(),
                _ => idx.clone(),
            };
            let strip_fmt = matches!(mode, LINE_STRIP | TRIANGLE_STRIP).then_some(wgpu::IndexFormat::Uint32);
            if list.is_empty() {
                return;
            }
            draw_count = list.len() as u32;
            let buf = self.g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("webgl indices"), contents: &bytemuck_u32(&list), usage: wgpu::BufferUsages::INDEX });
            index_buffer = Some((buf, wgpu::IndexFormat::Uint32, 0));
            let _ = strip_fmt;
        }
        let strip = if index_buffer.is_some() && matches!(topology, wgpu::PrimitiveTopology::LineStrip | wgpu::PrimitiveTopology::TriangleStrip) { index_buffer.as_ref().map(|b| b.1) } else { strip };
        // Vertex buffers.
        let mut vbufs: Vec<(wgpu::Buffer, u64)> = Vec::new();
        let mut vlayout: Vec<(u32, wgpu::VertexFormat, u64, bool)> = Vec::new();
        let vao_attribs = self.vao().attribs.clone();
        for at in &linked.p.attribs {
            let (cols, _, kind) = match &at.ty {
                glsl::Ty::Mat(c, r) => (u32::from(*c), u32::from(*r), Kind::F),
                glsl::Ty::Vec(n, k) => (1, u32::from(*n), *k),
                glsl::Ty::Scalar(k) => (1, 1, *k),
                _ => (1, 4, Kind::F),
            };
            for c in 0..cols {
                let loc = at.location + c;
                let st = vao_attribs[loc as usize];
                let shader_int = matches!(kind, Kind::I | Kind::U);
                if st.enabled {
                    if st.integer != shader_int && self.webgl2 {
                        self.err(INVALID_OPERATION);
                        return;
                    }
                    let Some(bo) = self.buffers.get(&st.buffer) else {
                        self.err(INVALID_OPERATION);
                        return;
                    };
                    let esize = if matches!(st.ty, INT_2_10_10_10_REV | UNSIGNED_INT_2_10_10_10_REV) { 4 } else { st.size * crate::context::type_size(st.ty) };
                    let stride = if st.stride == 0 { esize } else { st.stride };
                    let n = if st.divisor > 0 { (instances as u64).div_ceil(u64::from(st.divisor)) } else { max_vertex };
                    if n > 0 && u64::from(st.offset) + (n - 1) * u64::from(stride) + u64::from(esize) > bo.data.len() as u64 {
                        self.err(INVALID_OPERATION);
                        return;
                    }
                    let direct = vertex_format(st.size, st.ty, st.norm, st.integer).filter(|_| stride % 4 == 0 && st.offset.is_multiple_of(4) && (st.divisor <= 1) && (stride as usize) >= 4);
                    let per_instance = st.divisor > 0;
                    if let Some(f) = direct.filter(|f| !matches!(kind, Kind::U) || !matches!(f, wgpu::VertexFormat::Sint32 | wgpu::VertexFormat::Sint32x2 | wgpu::VertexFormat::Sint32x3 | wgpu::VertexFormat::Sint32x4)) {
                        let fits = match kind {
                            Kind::I => matches!(f, wgpu::VertexFormat::Sint8 | wgpu::VertexFormat::Sint8x2 | wgpu::VertexFormat::Sint8x4 | wgpu::VertexFormat::Sint16 | wgpu::VertexFormat::Sint16x2 | wgpu::VertexFormat::Sint16x4 | wgpu::VertexFormat::Sint32 | wgpu::VertexFormat::Sint32x2 | wgpu::VertexFormat::Sint32x3 | wgpu::VertexFormat::Sint32x4),
                            Kind::U => matches!(f, wgpu::VertexFormat::Uint8 | wgpu::VertexFormat::Uint8x2 | wgpu::VertexFormat::Uint8x4 | wgpu::VertexFormat::Uint16 | wgpu::VertexFormat::Uint16x2 | wgpu::VertexFormat::Uint16x4 | wgpu::VertexFormat::Uint32 | wgpu::VertexFormat::Uint32x2 | wgpu::VertexFormat::Uint32x3 | wgpu::VertexFormat::Uint32x4),
                            _ => true,
                        };
                        if fits {
                            let off = u64::from(st.offset);
                            let Some(buf) = self.gpu_buffer(st.buffer) else { return };
                            vbufs.push((buf, off));
                            vlayout.push((loc, f, u64::from(stride), per_instance));
                            continue;
                        }
                    }
                    // Convert on the CPU to 32-bit components.
                    let data = &self.buffers[&st.buffer].data;
                    let mut out: Vec<u8> = Vec::with_capacity(n as usize * 16);
                    let per = if st.divisor > 1 { instances as u64 } else { n };
                    for e in 0..per {
                        let src = if st.divisor > 1 { e / u64::from(st.divisor) } else { e };
                        let at_ = (u64::from(st.offset) + src * u64::from(stride)) as usize;
                        let v: [f64; 4] = match st.ty {
                            INT_2_10_10_10_REV => read_packed(data, at_, true, st.norm),
                            UNSIGNED_INT_2_10_10_10_REV => read_packed(data, at_, false, st.norm),
                            _ => {
                                let mut v = [0.0, 0.0, 0.0, 1.0];
                                for (k, c) in v.iter_mut().enumerate().take(st.size as usize) {
                                    *c = read_component(data, at_ + k * crate::context::type_size(st.ty) as usize, st.ty, st.norm);
                                }
                                v
                            }
                        };
                        for x in v {
                            match kind {
                                Kind::I => out.extend((x as i32).to_le_bytes()),
                                Kind::U => out.extend((x as u32).to_le_bytes()),
                                _ => out.extend((x as f32).to_le_bytes()),
                            }
                        }
                    }
                    if out.is_empty() {
                        out.resize(16, 0);
                    }
                    let buf = self.g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("webgl attrib"), contents: &out, usage: wgpu::BufferUsages::VERTEX });
                    let f = match kind {
                        Kind::I => wgpu::VertexFormat::Sint32x4,
                        Kind::U => wgpu::VertexFormat::Uint32x4,
                        _ => wgpu::VertexFormat::Float32x4,
                    };
                    vbufs.push((buf, 0));
                    vlayout.push((loc, f, 16, per_instance));
                } else {
                    let (gk, gv) = self.s.generic[loc as usize];
                    if self.webgl2 && ((gk != 0) != shader_int) {
                        self.err(INVALID_OPERATION);
                        return;
                    }
                    let mut out = Vec::with_capacity(16);
                    for x in gv {
                        match kind {
                            Kind::I => out.extend((x as i32).to_le_bytes()),
                            Kind::U => out.extend((x as u32).to_le_bytes()),
                            _ => out.extend((x as f32).to_le_bytes()),
                        }
                    }
                    let buf = self.g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("webgl generic"), contents: &out, usage: wgpu::BufferUsages::VERTEX });
                    let f = match kind {
                        Kind::I => wgpu::VertexFormat::Sint32x4,
                        Kind::U => wgpu::VertexFormat::Uint32x4,
                        _ => wgpu::VertexFormat::Float32x4,
                    };
                    vbufs.push((buf, 0));
                    vlayout.push((loc, f, 0, true));
                }
            }
        }
        // Bound textures, samplers and uniform blocks.
        let mut slots = Vec::new();
        let mut views = Vec::new();
        for sb in &linked.p.samplers {
            let unit = prog_unit(self, sb.slot);
            let (view, slot_kind, params) = self.sampling_view(unit, sb.sampler);
            slots.push((view_dim(sb.sampler.dim), slot_kind));
            views.push((view, params, slot_kind));
        }
        let mut blocks = Vec::new();
        for (bi, bl) in linked.p.blocks.iter().enumerate() {
            let point = self.programs[&self.s.program].block_bindings.get(bi).copied().unwrap_or(0) as usize;
            let (bid, off, size) = self.s.uniform_bindings.get(point).copied().unwrap_or((0, 0, 0));
            let Some(bo) = self.buffers.get(&bid) else {
                self.err(INVALID_OPERATION);
                return;
            };
            let avail = if size == 0 { (bo.data.len() as u64).saturating_sub(off) } else { size };
            if avail < u64::from(bl.size) || off as usize > bo.data.len() {
                self.err(INVALID_OPERATION);
                return;
            }
            let mut bytes = bo.data[off as usize..(off as usize + bl.size as usize).min(bo.data.len())].to_vec();
            bytes.resize((bl.size as usize).next_multiple_of(16).max(16), 0);
            blocks.push(self.g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("webgl block"), contents: &bytes, usage: wgpu::BufferUsages::UNIFORM }));
        }
        let layout_key = LayoutKey { slots, blocks: linked.p.blocks.len() as u32 };
        let layouts = self.layouts_for(&layout_key);
        // Uniform storage with the viewport and depth range.
        let [vx, vy, vw, vh] = self.s.viewport;
        let (tw, th) = (f64::from(target.w), f64::from(target.h));
        let vp = [f64::from(vw) / tw, f64::from(vh) / th, (f64::from(vw) + 2.0 * f64::from(vx)) / tw - 1.0, (f64::from(vh) + 2.0 * f64::from(vy)) / th - 1.0];
        let (n, f) = self.s.depth_range;
        let dr = [n, (f - n) / 2.0, 0.0, 0.0];
        let prog = self.programs.get_mut(&self.s.program).unwrap_or_else(|| unreachable!());
        let head: Vec<u8> = vp.iter().chain(dr.iter()).flat_map(|v| (*v as f32).to_le_bytes()).collect();
        let mut vs_blob = prog.vs_blob.clone();
        let mut fs_blob = prog.fs_blob.clone();
        for blob in [&mut vs_blob, &mut fs_blob] {
            if blob.len() < 32 {
                blob.resize(32, 0);
            }
            blob[..32].copy_from_slice(&head);
            let len = blob.len().next_multiple_of(16);
            blob.resize(len, 0);
        }
        let key = (self.s.program, prog.generation);
        let dev = &self.g.device;
        let ub = |b: &[u8]| dev.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("webgl uniforms"), contents: b, usage: wgpu::BufferUsages::STORAGE });
        let (vsb, fsb) = (ub(&vs_blob), ub(&fs_blob));
        let g0 = dev.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layouts.0[0],
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: vsb.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: fsb.as_entire_binding() }],
        });
        let samplers: Vec<Rc<wgpu::Sampler>> = views.iter().map(|(_, p, k)| self.wgpu_sampler(p, *k)).collect();
        let dev = &self.g.device;
        let mut entries = Vec::new();
        for (i, (v, _, _)) in views.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry { binding: 2 * i as u32, resource: wgpu::BindingResource::TextureView(v) });
            entries.push(wgpu::BindGroupEntry { binding: 2 * i as u32 + 1, resource: wgpu::BindingResource::Sampler(&samplers[i]) });
        }
        let g1 = dev.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layouts.0[1], entries: &entries });
        let entries: Vec<wgpu::BindGroupEntry<'_>> = blocks.iter().enumerate().map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect();
        let g2 = dev.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layouts.0[2], entries: &entries });
        // The pipeline.
        let pkey = self.pipe_key(key, vlayout, topology, strip, &target, &linked, layout_key);
        let pipe = self.pipeline(&pkey, &linked, &layouts.1);
        let Some(rect) = self.clip_rect(&target, true) else { return };
        self.begin_pass(&target);
        let blend = self.s.blend_color;
        let sref = self.s.stencil[0].1;
        let Some(op) = self.pass.as_mut() else { return };
        let p = &mut op.pass;
        p.set_pipeline(&pipe);
        p.set_bind_group(0, &g0, &[]);
        p.set_bind_group(1, &g1, &[]);
        p.set_bind_group(2, &g2, &[]);
        for (i, (b, off)) in vbufs.iter().enumerate() {
            p.set_vertex_buffer(i as u32, b.slice(*off..));
        }
        p.set_scissor_rect(rect.0, rect.1, rect.2, rect.3);
        p.set_blend_constant(wgpu::Color { r: blend[0], g: blend[1], b: blend[2], a: blend[3] });
        p.set_stencil_reference(sref as u32);
        match index_buffer {
            Some((b, fmt, off)) => {
                p.set_index_buffer(b.slice(off..), fmt);
                p.draw_indexed(0..draw_count, 0, 0..instances as u32);
            }
            None => p.draw(first as u32..(first + count) as u32, 0..instances as u32),
        }
        if self.s.draw_fbo == 0 {
            self.dirty = true;
        }
    }

    /// A sampled texture is also attached to the draw framebuffer.
    fn feedback_loop(&self, linked: &crate::context::Linked) -> bool {
        let Some(f) = self.fbos.get(&self.s.draw_fbo) else { return false };
        let attached: Vec<u32> = f.color.iter().chain([&f.depth, &f.stencil]).flatten().filter_map(|a| if let Attachment::Tex(id, ..) = a { Some(*id) } else { None }).collect();
        linked.p.samplers.iter().any(|sb| {
            let unit = prog_unit(self, sb.slot);
            let tid = self.s.units.get(unit).map_or(0, |u| u[dim_index(sb.sampler.dim)]);
            tid != 0 && attached.contains(&tid)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn pipe_key(&self, program: (u32, u32), vertex: Vec<(u32, wgpu::VertexFormat, u64, bool)>, topology: wgpu::PrimitiveTopology, strip: Option<wgpu::IndexFormat>, t: &Target, linked: &crate::context::Linked, layout: LayoutKey) -> PipeKey {
        let s = &self.s;
        let mut mask = u8::from(s.color_mask[0]) | u8::from(s.color_mask[1]) << 1 | u8::from(s.color_mask[2]) << 2 | u8::from(s.color_mask[3]) << 3;
        if t.key.0 == 0 && !self.attrs.alpha {
            mask &= 0b0111;
        }
        let outs: Vec<u32> = linked.p.outputs.iter().map(|o| o.0).collect();
        let colors = t
            .colors
            .iter()
            .enumerate()
            .map(|(i, c)| {
                c.as_ref().and_then(|(_, _, f)| {
                    // wgpu needs a shader output for each target.
                    if !outs.contains(&(i as u32)) {
                        return None;
                    }
                    let f32_target = matches!(f, F::Rgba32Float | F::Rg32Float | F::R32Float);
                    let blendable = s.blend && formats::sample_kind(*f) == 0 && (!f32_target || self.g.float32_blendable);
                    Some((*f, blendable.then_some([s.blend_func.0, s.blend_func.1, s.blend_func.2, s.blend_func.3, s.blend_eq.0, s.blend_eq.1]), mask))
                })
            })
            .collect();
        let depth = t.depth.as_ref().map(|(_, f)| {
            let st = &s.stencil;
            let stencil = if s.stencil_test && t.has_stencil { [1, st[0].0, st[0].3, st[0].4, st[0].5, st[1].0, st[1].3, st[1].4, st[1].5, st[0].2 & 0xff, st[0].6 & 0xff, st[1].2, st[1].6, 0] } else { [0; 14] };
            let dt = s.depth_test && t.has_depth;
            (*f, dt && s.depth_mask, if dt { s.depth_func } else { ALWAYS }, stencil)
        });
        let cull = s.cull.then_some(match s.cull_mode {
            FRONT => Some(wgpu::Face::Front),
            BACK => Some(wgpu::Face::Back),
            _ => None,
        });
        PipeKey {
            program,
            vertex,
            topology,
            strip,
            colors,
            depth,
            samples: t.samples,
            cull: cull.flatten(),
            ccw: s.front_face == CCW,
            a2c: s.sample_alpha_to_coverage && t.samples > 1,
            bias: if s.polygon_offset { (s.po_units as i32, (s.po_factor as f32).to_bits()) } else { (0, 0) },
            layout,
        }
        .with_cull_all(s.cull && s.cull_mode == FRONT_AND_BACK)
    }

    fn pipeline(&mut self, k: &PipeKey, linked: &crate::context::Linked, layout: &wgpu::PipelineLayout) -> Rc<wgpu::RenderPipeline> {
        if let Some(p) = self.pipelines.get(k) {
            return p.clone();
        }
        let attrs: Vec<[wgpu::VertexAttribute; 1]> = k.vertex.iter().map(|(loc, f, _, _)| [wgpu::VertexAttribute { format: *f, offset: 0, shader_location: *loc }]).collect();
        let buffers: Vec<wgpu::VertexBufferLayout<'_>> = k
            .vertex
            .iter()
            .zip(&attrs)
            .map(|((_, _, stride, inst), a)| wgpu::VertexBufferLayout { array_stride: *stride, step_mode: if *inst { wgpu::VertexStepMode::Instance } else { wgpu::VertexStepMode::Vertex }, attributes: a })
            .collect();
        let targets: Vec<Option<wgpu::ColorTargetState>> = k
            .colors
            .iter()
            .map(|c| {
                c.map(|(f, blend, mask)| wgpu::ColorTargetState {
                    format: f,
                    blend: blend.map(|b| wgpu::BlendState {
                        color: wgpu::BlendComponent { src_factor: blend_factor(b[0]), dst_factor: blend_factor(b[1]), operation: blend_op(b[4]) },
                        alpha: wgpu::BlendComponent { src_factor: alpha_factor(b[2]), dst_factor: alpha_factor(b[3]), operation: blend_op(b[5]) },
                    }),
                    write_mask: wgpu::ColorWrites::from_bits_truncate(u32::from(mask)),
                })
            })
            .collect();
        let depth_stencil = k.depth.map(|(f, write, func, st)| {
            let face = |o: usize| wgpu::StencilFaceState { compare: compare(st[o]), fail_op: stencil_op(st[o + 1]), depth_fail_op: stencil_op(st[o + 2]), pass_op: stencil_op(st[o + 3]) };
            wgpu::DepthStencilState {
                format: f,
                depth_write_enabled: write && f.has_depth_aspect(),
                depth_compare: if f.has_depth_aspect() { compare(func) } else { wgpu::CompareFunction::Always },
                stencil: if st[0] == 1 && f.has_stencil_aspect() { wgpu::StencilState { front: face(1), back: face(5), read_mask: st[9], write_mask: st[10] } } else { wgpu::StencilState::default() },
                bias: wgpu::DepthBiasState { constant: k.bias.0, slope_scale: f32::from_bits(k.bias.1), clamp: 0.0 },
            }
        });
        let dev = &self.g.device;
        let p = crate::gpu::timed(|| dev.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("webgl"),
            layout: Some(layout),
            vertex: wgpu::VertexState { module: &linked.vs, entry_point: Some("gl_entry"), compilation_options: Default::default(), buffers: &buffers },
            primitive: wgpu::PrimitiveState {
                topology: k.topology,
                strip_index_format: k.strip,
                // Rendering is y-flipped, which reverses winding.
                front_face: if k.ccw { wgpu::FrontFace::Cw } else { wgpu::FrontFace::Ccw },
                cull_mode: k.cull,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil,
            multisample: wgpu::MultisampleState { count: k.samples, mask: !0, alpha_to_coverage_enabled: k.a2c },
            fragment: Some(wgpu::FragmentState { module: &linked.fs, entry_point: Some("gl_entry"), compilation_options: Default::default(), targets: &targets }),
            multiview_mask: None,
            cache: None,
        }));
        let p = Rc::new(p);
        self.pipelines.insert(k.clone(), p.clone());
        p
    }

    /// The three bind group layouts and the pipeline layout for a key.
    fn layouts_for(&mut self, k: &LayoutKey) -> Rc<(Vec<wgpu::BindGroupLayout>, wgpu::PipelineLayout)> {
        if let Some(l) = self.layouts.get(k) {
            return l.clone();
        }
        let dev = &self.g.device;
        let storage = |binding, vis| wgpu::BindGroupLayoutEntry { binding, visibility: vis, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let g0 = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[storage(0, wgpu::ShaderStages::VERTEX), storage(1, wgpu::ShaderStages::FRAGMENT)] });
        let vf = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
        let mut e1 = Vec::new();
        for (i, (dim, kind)) in k.slots.iter().enumerate() {
            let (sample_type, sampler) = slot_types(*kind);
            e1.push(wgpu::BindGroupLayoutEntry { binding: 2 * i as u32, visibility: vf, ty: wgpu::BindingType::Texture { sample_type, view_dimension: *dim, multisampled: false }, count: None });
            e1.push(wgpu::BindGroupLayoutEntry { binding: 2 * i as u32 + 1, visibility: vf, ty: wgpu::BindingType::Sampler(sampler), count: None });
        }
        let g1 = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &e1 });
        let e2: Vec<wgpu::BindGroupLayoutEntry> = (0..k.blocks).map(|b| wgpu::BindGroupLayoutEntry { binding: b, visibility: vf, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None }).collect();
        let g2 = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &e2 });
        let pl = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[&g0, &g1, &g2], immediate_size: 0 });
        let l = Rc::new((vec![g0, g1, g2], pl));
        self.layouts.insert(k.clone(), l.clone());
        l
    }

    pub(crate) fn wgpu_sampler(&mut self, p: &SamplerParams, kind: u8) -> Rc<wgpu::Sampler> {
        let filterable = kind == SLOT_FLOAT || kind == SLOT_DEPTH;
        let lin = |f: u32| filterable && matches!(f, LINEAR | LINEAR_MIPMAP_NEAREST | LINEAR_MIPMAP_LINEAR);
        let mip_lin = filterable && matches!(p.min, NEAREST_MIPMAP_LINEAR | LINEAR_MIPMAP_LINEAR);
        let mipmapped = p.min != NEAREST && p.min != LINEAR;
        let (lo, hi) = if mipmapped { (p.min_lod.max(0.0), p.max_lod.clamp(0.0, 32.0).max(p.min_lod.max(0.0))) } else { (0.0, 0.0) };
        let aniso = if lin(p.min) && lin(p.mag) && mip_lin { p.aniso.clamp(1.0, 16.0) as u16 } else { 1 };
        let k = SamplerKey {
            addr: [p.wrap_s, p.wrap_t, p.wrap_r],
            filters: [u32::from(lin(p.mag)), u32::from(lin(p.min)), u32::from(mip_lin)],
            lod: (lo.to_bits(), hi.to_bits()),
            compare: (kind == SLOT_DEPTH).then_some(p.compare_func),
            aniso,
        };
        if let Some(s) = self.wgpu_samplers.get(&k) {
            return s.clone();
        }
        let addr = |w: u32| match w {
            CLAMP_TO_EDGE => wgpu::AddressMode::ClampToEdge,
            MIRRORED_REPEAT => wgpu::AddressMode::MirrorRepeat,
            _ => wgpu::AddressMode::Repeat,
        };
        let fm = |b: u32| if b == 1 { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest };
        let s = self.g.device.create_sampler(&wgpu::SamplerDescriptor {
            label: None,
            address_mode_u: addr(p.wrap_s),
            address_mode_v: addr(p.wrap_t),
            address_mode_w: addr(p.wrap_r),
            mag_filter: fm(k.filters[0]),
            min_filter: fm(k.filters[1]),
            mipmap_filter: if k.filters[2] == 1 { wgpu::MipmapFilterMode::Linear } else { wgpu::MipmapFilterMode::Nearest },
            lod_min_clamp: lo,
            lod_max_clamp: hi,
            compare: k.compare.map(compare),
            anisotropy_clamp: aniso,
            border_color: None,
        });
        let s = Rc::new(s);
        self.wgpu_samplers.insert(k, s.clone());
        s
    }

    // ---- clears ------------------------------------------------------------------

    /// `clear(mask)`, or `clearBuffer*` with `only` naming the buffer and
    /// the values.
    #[allow(clippy::too_many_lines, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub(crate) fn clear(&mut self, mask: u32, only: Option<ClearOnly>) {
        let t = match self.target() {
            Ok(t) => t,
            Err(_) => {
                self.err(INVALID_FRAMEBUFFER_OPERATION);
                return;
            }
        };
        if self.s.rasterizer_discard {
            return;
        }
        let Some(rect) = self.clip_rect(&t, false) else { return };
        let s = &self.s;
        let mut cmask = u8::from(s.color_mask[0]) | u8::from(s.color_mask[1]) << 1 | u8::from(s.color_mask[2]) << 2 | u8::from(s.color_mask[3]) << 3;
        let default_no_alpha = t.key.0 == 0 && !self.attrs.alpha;
        if default_no_alpha {
            cmask &= 0b0111;
        }
        let color = mask & COLOR_BUFFER_BIT != 0;
        let depth = mask & DEPTH_BUFFER_BIT != 0 && t.has_depth && s.depth_mask;
        let stencil = mask & STENCIL_BUFFER_BIT != 0 && t.has_stencil && s.stencil[0].6 & 0xff != 0;
        // Per colour attachment: format, sample kind, cleared.
        let colors: Vec<Option<(F, u8, bool)>> = t
            .colors
            .iter()
            .enumerate()
            .map(|(i, c)| {
                c.as_ref().map(|(_, _, f)| {
                    let k = formats::sample_kind(*f);
                    let on = color && cmask != 0 && only.as_ref().is_none_or(|o| o.drawbuffer == i as u32);
                    (*f, k, on)
                })
            })
            .collect();
        let anything = colors.iter().flatten().any(|c| c.2) || depth || stencil;
        if !anything {
            return;
        }
        let (cf, ci, cu) = match &only {
            Some(o) => (o.f, o.i, o.u),
            None => (s.clear_color.map(|v| v as f32), [0; 4], [0; 4]),
        };
        let mut cf = cf;
        if default_no_alpha {
            cf[3] = 1.0;
        }
        let depth_value = only.as_ref().and_then(|o| o.depth).unwrap_or(s.clear_depth) as f32;
        let stencil_value = only.as_ref().and_then(|o| o.stencil).unwrap_or(s.clear_stencil);
        let key = ClearKey { colors: colors.clone(), depth: t.depth.as_ref().map(|(_, f)| (*f, depth, stencil, s.stencil[0].6 & 0xff)), samples: t.samples };
        let pipe = self.clear_pipeline(&key, cmask);
        let mut u = Vec::with_capacity(64);
        u.extend(cf.iter().flat_map(|v| v.to_le_bytes()));
        u.extend(ci.iter().flat_map(|v| v.to_le_bytes()));
        u.extend(cu.iter().flat_map(|v| v.to_le_bytes()));
        u.extend(depth_value.to_le_bytes());
        u.resize(64, 0);
        let buf = self.g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("webgl clear"), contents: &u, usage: wgpu::BufferUsages::UNIFORM });
        let bg = self.g.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &pipe.get_bind_group_layout(0), entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }] });
        self.begin_pass(&t);
        let Some(op) = self.pass.as_mut() else { return };
        op.pass.set_pipeline(&pipe);
        op.pass.set_bind_group(0, &bg, &[]);
        op.pass.set_scissor_rect(rect.0, rect.1, rect.2, rect.3);
        op.pass.set_stencil_reference(stencil_value as u32);
        op.pass.draw(0..3, 0..1);
        if t.key.0 == 0 {
            self.dirty = true;
        }
    }

    fn clear_pipeline(&mut self, k: &ClearKey, cmask: u8) -> Rc<wgpu::RenderPipeline> {
        let mut key = k.clone();
        // The colour mask is part of the key through each target's state.
        for c in key.colors.iter_mut().flatten() {
            if c.2 {
                c.1 |= cmask << 4;
            }
        }
        if let Some(p) = self.clear_pipes.get(&key) {
            return p.clone();
        }
        let mut src = String::from("struct C { f: vec4<f32>, i: vec4<i32>, u: vec4<u32>, d: f32 }\n@group(0) @binding(0) var<uniform> c: C;\n@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {\n  let p = vec2<f32>(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0);\n  return vec4<f32>(p, c.d, 1.0);\n}\nstruct O {\n");
        let mut body = String::new();
        let mut targets = Vec::new();
        for (i, c) in k.colors.iter().enumerate() {
            match c {
                Some((f, kind, on)) => {
                    let (ty, val) = match kind & 3 {
                        1 => ("vec4<i32>", "c.i"),
                        2 => ("vec4<u32>", "c.u"),
                        _ => ("vec4<f32>", "c.f"),
                    };
                    src.push_str(&format!("  @location({i}) o{i}: {ty},\n"));
                    body.push_str(&format!("  o.o{i} = {val};\n"));
                    targets.push(Some(wgpu::ColorTargetState { format: *f, blend: None, write_mask: if *on { wgpu::ColorWrites::from_bits_truncate(u32::from(cmask)) } else { wgpu::ColorWrites::empty() } }));
                }
                None => targets.push(None),
            }
        }
        if targets.iter().all(Option::is_none) {
            src.push_str("  @location(0) unused: vec4<f32>,\n");
            body.push_str("  o.unused = vec4<f32>(0.0);\n");
        }
        src.push_str(&format!("}}\n@fragment fn fs() -> O {{\n  var o: O;\n{body}  return o;\n}}\n"));
        let dev = &self.g.device;
        let m = crate::gpu::timed(|| dev.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("webgl clear"), source: wgpu::ShaderSource::Wgsl(src.into()) }));
        let depth_stencil = k.depth.map(|(f, d, s, wm)| {
            let face = wgpu::StencilFaceState { compare: wgpu::CompareFunction::Always, fail_op: wgpu::StencilOperation::Replace, depth_fail_op: wgpu::StencilOperation::Replace, pass_op: wgpu::StencilOperation::Replace };
            wgpu::DepthStencilState {
                format: f,
                depth_write_enabled: d,
                depth_compare: wgpu::CompareFunction::Always,
                stencil: if s { wgpu::StencilState { front: face, back: face, read_mask: 0xff, write_mask: wm } } else { wgpu::StencilState::default() },
                bias: wgpu::DepthBiasState::default(),
            }
        });
        if targets.iter().all(Option::is_none) {
            targets.clear();
        }
        let p = crate::gpu::timed(|| dev.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("webgl clear"),
            layout: None,
            vertex: wgpu::VertexState { module: &m, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil,
            multisample: wgpu::MultisampleState { count: k.samples, mask: !0, alpha_to_coverage_enabled: false },
            fragment: Some(wgpu::FragmentState { module: &m, entry_point: Some("fs"), compilation_options: Default::default(), targets: &targets }),
            multiview_mask: None,
            cache: None,
        }));
        let p = Rc::new(p);
        self.clear_pipes.insert(key, p.clone());
        p
    }

    /// `clearBufferfv/iv/uiv/fi`.
    #[allow(clippy::cast_possible_truncation)]
    pub(crate) fn clear_buffer(&mut self, buffer: u32, drawbuffer: u32, kind: &str, vals: Option<&Value>, depth: f64, stencil: i32) {
        let v: Vec<f64> = match vals {
            Some(Value::Arr(a)) => a.iter().map(Value::num).collect(),
            _ => Vec::new(),
        };
        let mut o = ClearOnly { drawbuffer, f: [0.0; 4], i: [0; 4], u: [0; 4], depth: None, stencil: None };
        let get = |k: usize| v.get(k).copied().unwrap_or(0.0);
        match (buffer, kind) {
            (COLOR, "f" | "i" | "ui") => {
                if drawbuffer >= 8 || v.len() < 4 {
                    self.err(INVALID_VALUE);
                    return;
                }
                o.f = [0, 1, 2, 3].map(|k| get(k) as f32);
                o.i = [0, 1, 2, 3].map(|k| get(k) as i32);
                #[allow(clippy::cast_sign_loss)]
                {
                    o.u = [0, 1, 2, 3].map(|k| get(k) as u32);
                }
                self.clear(COLOR_BUFFER_BIT, Some(o));
            }
            (DEPTH, "f") => {
                o.depth = Some(get(0));
                self.clear(DEPTH_BUFFER_BIT, Some(o));
            }
            (STENCIL, "i") => {
                o.stencil = Some(get(0) as i32);
                self.clear(STENCIL_BUFFER_BIT, Some(o));
            }
            (DEPTH_STENCIL, "fi") => {
                o.depth = Some(depth);
                o.stencil = Some(stencil);
                self.clear(DEPTH_BUFFER_BIT | STENCIL_BUFFER_BIT, Some(o));
            }
            (COLOR | DEPTH | STENCIL | DEPTH_STENCIL, _) => self.err(INVALID_OPERATION),
            _ => self.err(INVALID_ENUM),
        }
    }

    pub(crate) fn draw_buffers(&mut self, list: &[u32]) {
        if self.s.draw_fbo == 0 {
            if list.len() != 1 || !matches!(list[0], BACK | NONE) {
                self.err(INVALID_OPERATION);
                return;
            }
            self.s.default_draw_buffer = list[0];
            return;
        }
        if list.len() > 8 {
            self.err(INVALID_VALUE);
            return;
        }
        for (i, b) in list.iter().enumerate() {
            if *b != NONE && *b != COLOR_ATTACHMENT0 + i as u32 {
                self.err(INVALID_OPERATION);
                return;
            }
        }
        if let Some(f) = self.fbos.get_mut(&self.s.draw_fbo) {
            f.draw_buffers = [NONE; 8];
            for (i, b) in list.iter().enumerate() {
                f.draw_buffers[i] = *b;
            }
        }
    }
}

/// What `clearBuffer*` clears.
pub(crate) struct ClearOnly {
    pub drawbuffer: u32,
    pub f: [f32; 4],
    pub i: [i32; 4],
    pub u: [u32; 4],
    pub depth: Option<f64>,
    pub stencil: Option<i32>,
}

impl PipeKey {
    fn with_cull_all(mut self, all: bool) -> Self {
        if all {
            // FRONT_AND_BACK culls every polygon: nothing is drawn but
            // points and lines. Discard all colour, depth and stencil
            // writes for triangles by culling both faces in two halves is
            // not possible in wgpu; use a scissor-free empty mask instead.
            if matches!(self.topology, wgpu::PrimitiveTopology::TriangleList | wgpu::PrimitiveTopology::TriangleStrip) {
                for c in self.colors.iter_mut().flatten() {
                    c.2 = 0;
                }
                if let Some(d) = &mut self.depth {
                    d.1 = false;
                    d.3 = [0; 14];
                }
            }
        }
        self
    }
}

fn alpha_factor(f: u32) -> wgpu::BlendFactor {
    use wgpu::BlendFactor as B;
    match f {
        SRC_COLOR => B::SrcAlpha,
        ONE_MINUS_SRC_COLOR => B::OneMinusSrcAlpha,
        DST_COLOR => B::DstAlpha,
        ONE_MINUS_DST_COLOR => B::OneMinusDstAlpha,
        SRC_ALPHA_SATURATE => B::One,
        _ => blend_factor(f),
    }
}

pub(crate) const SLOT_FLOAT: u8 = 0;
pub(crate) const SLOT_UNFILTERABLE: u8 = 1;
pub(crate) const SLOT_SINT: u8 = 2;
pub(crate) const SLOT_UINT: u8 = 3;
pub(crate) const SLOT_DEPTH: u8 = 4;

fn slot_types(kind: u8) -> (wgpu::TextureSampleType, wgpu::SamplerBindingType) {
    match kind {
        SLOT_UNFILTERABLE => (wgpu::TextureSampleType::Float { filterable: false }, wgpu::SamplerBindingType::NonFiltering),
        SLOT_SINT => (wgpu::TextureSampleType::Sint, wgpu::SamplerBindingType::NonFiltering),
        SLOT_UINT => (wgpu::TextureSampleType::Uint, wgpu::SamplerBindingType::NonFiltering),
        SLOT_DEPTH => (wgpu::TextureSampleType::Depth, wgpu::SamplerBindingType::Comparison),
        _ => (wgpu::TextureSampleType::Float { filterable: true }, wgpu::SamplerBindingType::Filtering),
    }
}

pub(crate) fn view_dim(d: glsl::Dim) -> wgpu::TextureViewDimension {
    match d {
        glsl::Dim::D2 => wgpu::TextureViewDimension::D2,
        glsl::Dim::D3 => wgpu::TextureViewDimension::D3,
        glsl::Dim::Cube => wgpu::TextureViewDimension::Cube,
        glsl::Dim::D2Array => wgpu::TextureViewDimension::D2Array,
    }
}

/// Index into a unit's bindings: 2D, cube, 3D, 2D array.
pub(crate) fn dim_index(d: glsl::Dim) -> usize {
    match d {
        glsl::Dim::D2 => 0,
        glsl::Dim::Cube => 1,
        glsl::Dim::D3 => 2,
        glsl::Dim::D2Array => 3,
    }
}

/// The texture unit a program's sampler slot reads.
fn prog_unit(c: &Context, slot: u32) -> usize {
    c.programs.get(&c.s.program).and_then(|p| p.units.get(slot as usize)).map_or(0, |u| usize::try_from(*u).unwrap_or(0))
}

/// A cube texture's attachment layer is its face.
fn layer_face(target: u32, layer: u32) -> usize {
    if target == TEXTURE_CUBE_MAP { layer as usize } else { 0 }
}

fn bytemuck_u32(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}
