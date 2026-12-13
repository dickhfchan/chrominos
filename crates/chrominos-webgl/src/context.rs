//! A WebGL context: GL objects and state on wgpu (ADR-0056).
//!
//! The JavaScript side (`webgl.js` in chrominos-js) calls [`Context::call`]
//! with the GL function's name and its arguments (objects as ids, binary
//! data as Latin-1 strings). Errors are recorded for `getError`, as GL
//! does. Rendering is y-flipped so texel rows are GL window rows; the
//! default framebuffer is flipped back when presented.

use crate::consts::*;
use crate::formats::{self, Ext, Format};
use crate::glsl;
use crate::gpu::{Gpu, gpu};
use std::collections::HashMap;
use std::rc::Rc;
use wgpu::TextureFormat as F;

/// A value crossing to and from script.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Undefined,
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Value>),
}

impl Value {
    pub(crate) fn num(&self) -> f64 {
        match self {
            Value::Num(n) => *n,
            Value::Bool(b) => f64::from(u8::from(*b)),
            Value::Str(s) => s.parse().unwrap_or(0.0),
            _ => 0.0,
        }
    }
    /// Binary data sent as a Latin-1 string.
    pub(crate) fn bytes(&self) -> Option<Vec<u8>> {
        match self {
            #[allow(clippy::cast_possible_truncation)]
            Value::Str(s) => Some(s.chars().map(|c| c as u32 as u8).collect()),
            _ => None,
        }
    }
}

/// Bytes as a Latin-1 string for script.
#[must_use]
pub fn latin1(b: &[u8]) -> Value {
    Value::Str(b.iter().map(|&c| char::from(c)).collect())
}

fn f32s(v: &[f64]) -> Value {
    let mut a = vec![Value::Str("F".into())];
    a.extend(v.iter().map(|x| Value::Num(*x)));
    Value::Arr(a)
}

fn i32s(v: &[i64]) -> Value {
    let mut a = vec![Value::Str("I".into())];
    #[allow(clippy::cast_precision_loss)]
    a.extend(v.iter().map(|x| Value::Num(*x as f64)));
    Value::Arr(a)
}

fn obj(kind: &str, id: u32) -> Value {
    if id == 0 { Value::Null } else { Value::Arr(vec![Value::Str("o".into()), Value::Str(kind.into()), Value::Num(f64::from(id))]) }
}

/// The context's creation attributes.
#[derive(Clone, Copy, Debug)]
#[allow(clippy::struct_excessive_bools)]
pub struct Attrs {
    pub alpha: bool,
    pub depth: bool,
    pub stencil: bool,
    pub antialias: bool,
    pub premultiplied: bool,
    pub preserve: bool,
}

pub(crate) struct BufferObj {
    pub data: Vec<u8>,
    pub gpu: Option<wgpu::Buffer>,
    pub synced: bool,
    /// 0 never bound, 1 element array, 2 other (WebGL §5.1).
    pub kind: u8,
    pub usage: u32,
    pub deleted: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Level {
    pub w: u32,
    pub h: u32,
    pub d: u32,
    pub fmt: Format,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SamplerParams {
    pub min: u32,
    pub mag: u32,
    pub wrap_s: u32,
    pub wrap_t: u32,
    pub wrap_r: u32,
    pub min_lod: f32,
    pub max_lod: f32,
    pub compare_mode: u32,
    pub compare_func: u32,
    pub aniso: f32,
}

impl Default for SamplerParams {
    fn default() -> Self {
        SamplerParams {
            min: NEAREST_MIPMAP_LINEAR,
            mag: LINEAR,
            wrap_s: REPEAT,
            wrap_t: REPEAT,
            wrap_r: REPEAT,
            min_lod: -1000.0,
            max_lod: 1000.0,
            compare_mode: NONE,
            compare_func: LEQUAL,
            aniso: 1.0,
        }
    }
}

pub(crate) struct GpuTex {
    pub tex: wgpu::Texture,
    pub fmt: F,
    pub w: u32,
    pub h: u32,
    pub layers: u32,
    pub mips: u32,
}

pub(crate) struct TexObj {
    pub target: u32,
    /// `[face or 0][level]`.
    pub levels: Vec<Vec<Option<Level>>>,
    pub immutable: Option<u32>,
    pub p: SamplerParams,
    pub base_level: u32,
    pub max_level: u32,
    pub gpu: Option<GpuTex>,
    pub deleted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Attachment {
    /// A texture, its level and its face (cube) or layer.
    Tex(u32, u32, u32),
    Rb(u32),
}

#[derive(Default)]
pub(crate) struct FboObj {
    pub color: [Option<Attachment>; 8],
    pub depth: Option<Attachment>,
    pub stencil: Option<Attachment>,
    pub draw_buffers: [u32; 8],
    pub read_buffer: u32,
    pub deleted: bool,
    pub bound: bool,
}

pub(crate) struct RbObj {
    pub fmt: Option<Format>,
    pub w: u32,
    pub h: u32,
    pub samples: u32,
    pub tex: Option<wgpu::Texture>,
    pub deleted: bool,
    pub bound: bool,
}

pub(crate) struct ShaderObj {
    pub ty: u32,
    pub src: String,
    pub compiled: Option<Rc<glsl::Shader>>,
    pub log: String,
    pub status: bool,
    pub deleted: bool,
}

pub(crate) struct Linked {
    pub p: glsl::Program,
    pub vs: wgpu::ShaderModule,
    pub fs: wgpu::ShaderModule,
}

pub(crate) struct ProgObj {
    pub shaders: Vec<u32>,
    pub linked: Option<Rc<Linked>>,
    pub log: String,
    pub status: bool,
    pub validated: bool,
    pub bound: HashMap<String, u32>,
    pub generation: u32,
    pub deleted: bool,
    pub vs_blob: Vec<u8>,
    pub fs_blob: Vec<u8>,
    pub units: Vec<i32>,
    /// Uniform locations handed out: (uniform index, element).
    pub locations: Vec<(usize, u32)>,
    /// Uniform block bindings.
    pub block_bindings: Vec<u32>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct AttribState {
    pub enabled: bool,
    pub size: u32,
    pub ty: u32,
    pub norm: bool,
    pub integer: bool,
    pub stride: u32,
    pub offset: u32,
    pub buffer: u32,
    pub divisor: u32,
}

impl Default for AttribState {
    fn default() -> Self {
        AttribState { enabled: false, size: 4, ty: FLOAT, norm: false, integer: false, stride: 0, offset: 0, buffer: 0, divisor: 0 }
    }
}

#[derive(Clone)]
pub(crate) struct Vao {
    pub attribs: Vec<AttribState>,
    pub element: u32,
    pub deleted: bool,
    pub bound: bool,
}

impl Vao {
    fn new() -> Self {
        Vao { attribs: vec![AttribState::default(); 16], element: 0, deleted: false, bound: false }
    }
}

#[allow(clippy::struct_excessive_bools)]
pub(crate) struct State {
    pub active_texture: u32,
    /// Per unit: 2D, cube, 3D, 2D array.
    pub units: Vec<[u32; 4]>,
    pub sampler_units: Vec<u32>,
    pub array_buffer: u32,
    pub copy_read: u32,
    pub copy_write: u32,
    pub pixel_pack: u32,
    pub pixel_unpack: u32,
    pub uniform_buffer: u32,
    pub tf_buffer: u32,
    pub uniform_bindings: Vec<(u32, u64, u64)>,
    pub draw_fbo: u32,
    pub read_fbo: u32,
    pub renderbuffer: u32,
    pub vao: u32,
    pub program: u32,
    pub blend: bool,
    pub blend_color: [f64; 4],
    pub blend_eq: (u32, u32),
    pub blend_func: (u32, u32, u32, u32),
    pub clear_color: [f64; 4],
    pub clear_depth: f64,
    pub clear_stencil: i32,
    pub color_mask: [bool; 4],
    pub cull: bool,
    pub cull_mode: u32,
    pub front_face: u32,
    pub depth_test: bool,
    pub depth_func: u32,
    pub depth_mask: bool,
    pub depth_range: (f64, f64),
    pub dither: bool,
    pub polygon_offset: bool,
    pub po_factor: f64,
    pub po_units: f64,
    pub sample_alpha_to_coverage: bool,
    pub sample_coverage: bool,
    pub sample_coverage_value: f64,
    pub sample_coverage_invert: bool,
    pub scissor_test: bool,
    pub scissor: [i32; 4],
    pub viewport: [i32; 4],
    pub stencil_test: bool,
    /// Front and back: func, ref, value mask, fail, zfail, zpass, writemask.
    pub stencil: [(u32, i32, u32, u32, u32, u32, u32); 2],
    pub line_width: f64,
    pub rasterizer_discard: bool,
    pub pack_alignment: u32,
    pub unpack_alignment: u32,
    pub unpack_flip_y: bool,
    pub unpack_premultiply: bool,
    pub unpack_colorspace: u32,
    pub pack_row_length: u32,
    pub pack_skip_pixels: u32,
    pub pack_skip_rows: u32,
    pub unpack_row_length: u32,
    pub unpack_image_height: u32,
    pub unpack_skip_pixels: u32,
    pub unpack_skip_rows: u32,
    pub unpack_skip_images: u32,
    pub generate_mipmap_hint: u32,
    pub derivative_hint: u32,
    /// Per generic attribute: kind (0 float, 1 int, 2 uint) and value.
    pub generic: Vec<(u8, [f64; 4])>,
    pub default_draw_buffer: u32,
    pub default_read_buffer: u32,
}

/// The default framebuffer's textures.
pub(crate) struct DefaultFb {
    pub color: wgpu::Texture,
    pub msaa: Option<wgpu::Texture>,
    pub depth: Option<wgpu::Texture>,
}

/// A WebGL context.
pub struct Context {
    pub(crate) g: &'static Gpu,
    pub(crate) webgl2: bool,
    pub(crate) attrs: Attrs,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) fb: DefaultFb,
    pub(crate) next: u32,
    pub(crate) buffers: HashMap<u32, BufferObj>,
    pub(crate) shaders: HashMap<u32, ShaderObj>,
    pub(crate) programs: HashMap<u32, ProgObj>,
    pub(crate) textures: HashMap<u32, TexObj>,
    pub(crate) fbos: HashMap<u32, FboObj>,
    pub(crate) rbs: HashMap<u32, RbObj>,
    pub(crate) vaos: HashMap<u32, Vao>,
    pub(crate) default_vao: Vao,
    pub(crate) samplers: HashMap<u32, (SamplerParams, bool)>,
    pub(crate) queries: HashMap<u32, (u32, bool)>,
    pub(crate) active_queries: HashMap<u32, u32>,
    pub(crate) s: State,
    pub(crate) errors: Vec<u32>,
    pub(crate) ext: Ext,
    pub(crate) pipelines: HashMap<crate::draw::PipeKey, Rc<wgpu::RenderPipeline>>,
    pub(crate) layouts: HashMap<crate::draw::LayoutKey, Rc<(Vec<wgpu::BindGroupLayout>, wgpu::PipelineLayout)>>,
    pub(crate) wgpu_samplers: HashMap<crate::draw::SamplerKey, Rc<wgpu::Sampler>>,
    pub(crate) dummies: HashMap<(wgpu::TextureViewDimension, u8), Rc<wgpu::Texture>>,
    pub(crate) clear_pipes: HashMap<crate::draw::ClearKey, Rc<wgpu::RenderPipeline>>,
    /// The default framebuffer was drawn since it was last presented.
    pub(crate) dirty: bool,
    /// The drawing buffer is cleared before its next use (presented
    /// without `preserveDrawingBuffer`).
    pub(crate) pending_clear: bool,
    /// Bumped whenever an attachment's image may have changed identity.
    pub(crate) epoch: u64,
    /// Bumped when the drawing buffer is reallocated.
    pub(crate) fb_gen: u64,
    pub(crate) enc: Option<wgpu::CommandEncoder>,
    pub(crate) pass: Option<crate::draw::OpenPass>,
}

const MAX_ATTRIBS: u32 = 16;
const TEX_LIMIT: u32 = 16384;

impl Context {
    /// A context with a `width`×`height` drawing buffer, or `None` without
    /// a GPU.
    #[must_use]
    pub fn new(webgl2: bool, attrs: Attrs, width: u32, height: u32) -> Option<Self> {
        let g = gpu()?;
        let (width, height) = (width.clamp(1, TEX_LIMIT), height.clamp(1, TEX_LIMIT));
        let fb = Self::make_fb(g, &attrs, width, height);
        let stencil_default = (ALWAYS, 0, 0xffff_ffff, KEEP, KEEP, KEEP, 0xffff_ffff);
        let s = State {
            active_texture: 0,
            units: vec![[0; 4]; 32],
            sampler_units: vec![0; 32],
            array_buffer: 0,
            copy_read: 0,
            copy_write: 0,
            pixel_pack: 0,
            pixel_unpack: 0,
            uniform_buffer: 0,
            tf_buffer: 0,
            uniform_bindings: vec![(0, 0, 0); 32],
            draw_fbo: 0,
            read_fbo: 0,
            renderbuffer: 0,
            vao: 0,
            program: 0,
            blend: false,
            blend_color: [0.0; 4],
            blend_eq: (FUNC_ADD, FUNC_ADD),
            blend_func: (ONE, ZERO, ONE, ZERO),
            clear_color: [0.0; 4],
            clear_depth: 1.0,
            clear_stencil: 0,
            color_mask: [true; 4],
            cull: false,
            cull_mode: BACK,
            front_face: CCW,
            depth_test: false,
            depth_func: LESS,
            depth_mask: true,
            depth_range: (0.0, 1.0),
            dither: true,
            polygon_offset: false,
            po_factor: 0.0,
            po_units: 0.0,
            sample_alpha_to_coverage: false,
            sample_coverage: false,
            sample_coverage_value: 1.0,
            sample_coverage_invert: false,
            scissor_test: false,
            scissor: [0, 0, width as i32, height as i32],
            viewport: [0, 0, width as i32, height as i32],
            stencil_test: false,
            stencil: [stencil_default; 2],
            line_width: 1.0,
            rasterizer_discard: false,
            pack_alignment: 4,
            unpack_alignment: 4,
            unpack_flip_y: false,
            unpack_premultiply: false,
            unpack_colorspace: BROWSER_DEFAULT_WEBGL,
            pack_row_length: 0,
            pack_skip_pixels: 0,
            pack_skip_rows: 0,
            unpack_row_length: 0,
            unpack_image_height: 0,
            unpack_skip_pixels: 0,
            unpack_skip_rows: 0,
            unpack_skip_images: 0,
            generate_mipmap_hint: DONT_CARE,
            derivative_hint: DONT_CARE,
            generic: vec![(0, [0.0, 0.0, 0.0, 1.0]); 16],
            default_draw_buffer: BACK,
            default_read_buffer: BACK,
        };
        let mut ctx = Context {
            g,
            webgl2,
            attrs,
            width,
            height,
            fb,
            next: 1,
            buffers: HashMap::new(),
            shaders: HashMap::new(),
            programs: HashMap::new(),
            textures: HashMap::new(),
            fbos: HashMap::new(),
            rbs: HashMap::new(),
            vaos: HashMap::new(),
            default_vao: Vao::new(),
            samplers: HashMap::new(),
            queries: HashMap::new(),
            active_queries: HashMap::new(),
            s,
            errors: Vec::new(),
            ext: Ext::default(),
            pipelines: HashMap::new(),
            layouts: HashMap::new(),
            wgpu_samplers: HashMap::new(),
            dummies: HashMap::new(),
            clear_pipes: HashMap::new(),
            dirty: true,
            pending_clear: true,
            epoch: 0,
            fb_gen: 0,
            enc: None,
            pass: None,
        };
        if webgl2 {
            ctx.ext.element_index_uint = true;
            ctx.ext.instanced = true;
            ctx.ext.vao = true;
            ctx.ext.draw_buffers = true;
            ctx.ext.blend_minmax = true;
            ctx.ext.texture_float = true;
            ctx.ext.depth_texture = true;
            ctx.ext.half_float_linear = true;
        }
        Some(ctx)
    }

    fn make_fb(g: &Gpu, attrs: &Attrs, w: u32, h: u32) -> DefaultFb {
        let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let samples = if attrs.antialias { 4 } else { 1 };
        let tex = |label, format, samples, usage| g.device.create_texture(&wgpu::TextureDescriptor { label: Some(label), size, mip_level_count: 1, sample_count: samples, dimension: wgpu::TextureDimension::D2, format, usage, view_formats: &[] });
        let color = tex("webgl color", F::Rgba8Unorm, 1, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        let msaa = (samples > 1).then(|| tex("webgl msaa", F::Rgba8Unorm, samples, wgpu::TextureUsages::RENDER_ATTACHMENT));
        let depth = (attrs.depth || attrs.stencil).then(|| tex("webgl depth", F::Depth24PlusStencil8, samples, wgpu::TextureUsages::RENDER_ATTACHMENT));
        DefaultFb { color, msaa, depth }
    }

    /// Resizes the drawing buffer (the canvas's size changed): a new,
    /// cleared buffer; the viewport and scissor are left as they are.
    pub fn resize(&mut self, width: u32, height: u32) {
        let (width, height) = (width.clamp(1, TEX_LIMIT), height.clamp(1, TEX_LIMIT));
        self.flush_gpu();
        self.width = width;
        self.height = height;
        self.fb_gen += 1;
        self.fb = Self::make_fb(self.g, &self.attrs, width, height);
        self.pending_clear = true;
        self.dirty = true;
    }

    /// The drawing buffer's size.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The adapter's name, for `WEBGL_debug_renderer_info`.
    #[must_use]
    pub fn renderer(&self) -> String {
        self.g.info.name.clone()
    }

    pub(crate) fn err(&mut self, code: u32) {
        if !self.errors.contains(&code) {
            self.errors.push(code);
        }
    }

    fn id(&mut self) -> u32 {
        self.next_id()
    }

    /// Whether the default framebuffer changed since it was presented.
    #[must_use]
    pub fn needs_present(&self) -> bool {
        self.dirty
    }

    /// The drawing buffer for the page to paint: premultiplied RGBA, top
    /// row first. Without `preserveDrawingBuffer`, the buffer is cleared
    /// before it is next used.
    pub fn present(&mut self) -> Option<(u32, u32, Vec<u8>)> {
        if !self.dirty {
            return None;
        }
        let px = self.snapshot();
        self.dirty = false;
        if !self.attrs.preserve {
            self.pending_clear = true;
        }
        Some(px)
    }

    /// The drawing buffer as it is now (`toDataURL`, `drawImage`):
    /// premultiplied RGBA, top row first.
    pub fn snapshot(&mut self) -> (u32, u32, Vec<u8>) {
        self.flush_gpu();
        let (w, h) = (self.width, self.height);
        if self.pending_clear {
            let a = if self.attrs.alpha { 0 } else { 255 };
            let mut v = vec![0u8; (w * h * 4) as usize];
            for p in v.as_chunks_mut::<4>().0 {
                p[3] = a;
            }
            return (w, h, v);
        }
        let rows = self.read_texture(&self.fb.color.clone(), F::Rgba8Unorm, 0, 0, 0, 0, w, h);
        let mut out = Vec::with_capacity(rows.len());
        for y in (0..h as usize).rev() {
            out.extend_from_slice(&rows[y * w as usize * 4..(y + 1) * w as usize * 4]);
        }
        for p in out.as_chunks_mut::<4>().0 {
            if !self.attrs.alpha {
                p[3] = 255;
            } else if !self.attrs.premultiplied {
                let a = u16::from(p[3]);
                for c in &mut p[..3] {
                    *c = u8::try_from((u16::from(*c) * a + 127) / 255).unwrap_or(255);
                }
            } else {
                // Premultiplied colour can't exceed its alpha.
                let a = p[3];
                for c in &mut p[..3] {
                    *c = (*c).min(a);
                }
            }
        }
        (w, h, out)
    }

    /// Reads texels of a texture: tightly packed rows from `y` up.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn read_texture(&self, tex: &wgpu::Texture, fmt: F, mip: u32, layer: u32, x: u32, y: u32, w: u32, h: u32) -> Vec<u8> {
        let bpp = formats::texel_size(fmt);
        let row = w * bpp;
        let padded = row.div_ceil(256) * 256;
        let size = u64::from(padded) * u64::from(h.max(1));
        let buf = self.g.device.create_buffer(&wgpu::BufferDescriptor { label: Some("webgl readback"), size, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut enc = self.g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: tex, mip_level: mip, origin: wgpu::Origin3d { x, y, z: layer }, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.g.queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.g.device.poll(wgpu::PollType::wait_indefinitely());
        let data = slice.get_mapped_range();
        let mut out = Vec::with_capacity((row * h) as usize);
        for r in 0..h as usize {
            let s = r * padded as usize;
            out.extend_from_slice(&data[s..s + row as usize]);
        }
        drop(data);
        buf.unmap();
        out
    }

    // ---- dispatch -----------------------------------------------------------------

    /// Runs one GL call.
    #[allow(clippy::too_many_lines, clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_possible_wrap)]
    pub fn call(&mut self, op: &str, a: &[Value]) -> Value {
        let n = |i: usize| a.get(i).map_or(0.0, Value::num);
        let u = |i: usize| {
            let v = n(i);
            if v < 0.0 { u32::MAX } else { v as u32 }
        };
        let i = |i: usize| n(i) as i32;
        let b = |i: usize| a.get(i).is_some_and(|v| matches!(v, Value::Bool(true)) || matches!(v, Value::Num(x) if *x != 0.0));
        let s = |i: usize| match a.get(i) {
            Some(Value::Str(s)) => s.clone(),
            _ => String::new(),
        };
        match op {
            "unmasked" => {
                // WEBGL_debug_renderer_info: this engine and the adapter.
                let info = &self.g.info;
                let vendor = if info.name.starts_with("Apple") { "Apple".to_owned() } else { format!("0x{:04x}", info.vendor) };
                Value::Arr(vec![Value::Str(format!("Chrominos ({vendor})")), Value::Str(format!("wgpu ({:?}, {})", info.backend, info.name))])
            }
            "float32Blendable" => Value::Bool(self.g.float32_blendable),
            "synthError" => {
                self.err(u(0));
                Value::Undefined
            }
            "getError" => {
                if self.errors.is_empty() {
                    Value::Num(0.0)
                } else {
                    Value::Num(f64::from(self.errors.remove(0)))
                }
            }
            "enableExtension" => {
                match s(0).as_str() {
                    "OES_texture_float" => self.ext.texture_float = true,
                    "OES_texture_half_float" => self.ext.texture_half_float = true,
                    "WEBGL_depth_texture" => self.ext.depth_texture = true,
                    "EXT_sRGB" => self.ext.srgb = true,
                    "WEBGL_color_buffer_float" | "EXT_color_buffer_float" => self.ext.color_buffer_float = true,
                    "EXT_color_buffer_half_float" => self.ext.color_buffer_half_float = true,
                    "OES_element_index_uint" => self.ext.element_index_uint = true,
                    "OES_texture_float_linear" => self.ext.float_linear = true,
                    "OES_texture_half_float_linear" => self.ext.half_float_linear = true,
                    "EXT_texture_filter_anisotropic" => self.ext.anisotropic = true,
                    "ANGLE_instanced_arrays" => self.ext.instanced = true,
                    "OES_vertex_array_object" => self.ext.vao = true,
                    "WEBGL_draw_buffers" => self.ext.draw_buffers = true,
                    "EXT_blend_minmax" => self.ext.blend_minmax = true,
                    "EXT_frag_depth" => self.ext.frag_depth = true,
                    "OES_standard_derivatives" => self.ext.derivatives = true,
                    "EXT_shader_texture_lod" => self.ext.lod = true,
                    _ => {}
                }
                Value::Undefined
            }
            // ---- state ----
            "enable" | "disable" => {
                let on = op == "enable";
                let cap = u(0);
                match cap {
                    BLEND => self.s.blend = on,
                    CULL_FACE => self.s.cull = on,
                    DEPTH_TEST => self.s.depth_test = on,
                    DITHER => self.s.dither = on,
                    POLYGON_OFFSET_FILL => self.s.polygon_offset = on,
                    SAMPLE_ALPHA_TO_COVERAGE => self.s.sample_alpha_to_coverage = on,
                    SAMPLE_COVERAGE => self.s.sample_coverage = on,
                    SCISSOR_TEST => self.s.scissor_test = on,
                    STENCIL_TEST => self.s.stencil_test = on,
                    RASTERIZER_DISCARD if self.webgl2 => self.s.rasterizer_discard = on,
                    _ => self.err(INVALID_ENUM),
                }
                Value::Undefined
            }
            "isEnabled" => Value::Bool(match u(0) {
                BLEND => self.s.blend,
                CULL_FACE => self.s.cull,
                DEPTH_TEST => self.s.depth_test,
                DITHER => self.s.dither,
                POLYGON_OFFSET_FILL => self.s.polygon_offset,
                SAMPLE_ALPHA_TO_COVERAGE => self.s.sample_alpha_to_coverage,
                SAMPLE_COVERAGE => self.s.sample_coverage,
                SCISSOR_TEST => self.s.scissor_test,
                STENCIL_TEST => self.s.stencil_test,
                RASTERIZER_DISCARD if self.webgl2 => self.s.rasterizer_discard,
                _ => {
                    self.err(INVALID_ENUM);
                    false
                }
            }),
            "activeTexture" => {
                let t = u(0).wrapping_sub(TEXTURE0);
                if t >= 32 {
                    self.err(INVALID_ENUM);
                } else {
                    self.s.active_texture = t;
                }
                Value::Undefined
            }
            "blendColor" => {
                self.s.blend_color = [n(0), n(1), n(2), n(3)].map(|v| v.clamp(0.0, 1.0));
                Value::Undefined
            }
            "blendEquation" | "blendEquationSeparate" => {
                let (rgb, al) = if op == "blendEquation" { (u(0), u(0)) } else { (u(0), u(1)) };
                let ok = |m: u32, s: &Self| matches!(m, FUNC_ADD | FUNC_SUBTRACT | FUNC_REVERSE_SUBTRACT) || (matches!(m, MIN | MAX) && s.ext.blend_minmax);
                if ok(rgb, self) && ok(al, self) {
                    self.s.blend_eq = (rgb, al);
                } else {
                    self.err(INVALID_ENUM);
                }
                Value::Undefined
            }
            "blendFunc" | "blendFuncSeparate" => {
                let f = if op == "blendFunc" { (u(0), u(1), u(0), u(1)) } else { (u(0), u(1), u(2), u(3)) };
                let valid = |x: u32, dst: bool| {
                    matches!(x, ZERO | ONE | SRC_COLOR | ONE_MINUS_SRC_COLOR | DST_COLOR | ONE_MINUS_DST_COLOR | SRC_ALPHA | ONE_MINUS_SRC_ALPHA | DST_ALPHA | ONE_MINUS_DST_ALPHA | CONSTANT_COLOR | ONE_MINUS_CONSTANT_COLOR | CONSTANT_ALPHA | ONE_MINUS_CONSTANT_ALPHA)
                        || (x == SRC_ALPHA_SATURATE && (!dst || self.webgl2))
                };
                if !(valid(f.0, false) && valid(f.1, true) && valid(f.2, false) && valid(f.3, true)) {
                    self.err(INVALID_ENUM);
                } else {
                    // WebGL §6.13: constant colour and constant alpha can't
                    // be used together.
                    let cc = |x: u32| matches!(x, CONSTANT_COLOR | ONE_MINUS_CONSTANT_COLOR);
                    let ca = |x: u32| matches!(x, CONSTANT_ALPHA | ONE_MINUS_CONSTANT_ALPHA);
                    if (cc(f.0) && ca(f.1)) || (ca(f.0) && cc(f.1)) {
                        self.err(INVALID_OPERATION);
                    } else {
                        self.s.blend_func = f;
                    }
                }
                Value::Undefined
            }
            "clearColor" => {
                self.s.clear_color = [n(0), n(1), n(2), n(3)];
                if !self.webgl2 || true {
                    self.s.clear_color = self.s.clear_color.map(|v| v.clamp(0.0, 1.0));
                }
                Value::Undefined
            }
            "clearDepth" => {
                self.s.clear_depth = n(0).clamp(0.0, 1.0);
                Value::Undefined
            }
            "clearStencil" => {
                self.s.clear_stencil = i(0);
                Value::Undefined
            }
            "colorMask" => {
                self.s.color_mask = [b(0), b(1), b(2), b(3)];
                Value::Undefined
            }
            "cullFace" => {
                if matches!(u(0), FRONT | BACK | FRONT_AND_BACK) {
                    self.s.cull_mode = u(0);
                } else {
                    self.err(INVALID_ENUM);
                }
                Value::Undefined
            }
            "frontFace" => {
                if matches!(u(0), CW | CCW) {
                    self.s.front_face = u(0);
                } else {
                    self.err(INVALID_ENUM);
                }
                Value::Undefined
            }
            "depthFunc" => {
                if (NEVER..=ALWAYS).contains(&u(0)) {
                    self.s.depth_func = u(0);
                } else {
                    self.err(INVALID_ENUM);
                }
                Value::Undefined
            }
            "depthMask" => {
                self.s.depth_mask = b(0);
                Value::Undefined
            }
            "depthRange" => {
                let (z, f) = (n(0).clamp(0.0, 1.0), n(1).clamp(0.0, 1.0));
                if z > f {
                    self.err(INVALID_OPERATION);
                } else {
                    self.s.depth_range = (z, f);
                }
                Value::Undefined
            }
            "hint" => {
                match u(0) {
                    GENERATE_MIPMAP_HINT if matches!(u(1), FASTEST | NICEST | DONT_CARE) => self.s.generate_mipmap_hint = u(1),
                    FRAGMENT_SHADER_DERIVATIVE_HINT if (self.webgl2 || self.ext.derivatives) && matches!(u(1), FASTEST | NICEST | DONT_CARE) => self.s.derivative_hint = u(1),
                    _ => self.err(INVALID_ENUM),
                }
                Value::Undefined
            }
            "lineWidth" => {
                if n(0) <= 0.0 || n(0).is_nan() {
                    self.err(INVALID_VALUE);
                } else {
                    self.s.line_width = n(0);
                }
                Value::Undefined
            }
            "polygonOffset" => {
                self.s.po_factor = n(0);
                self.s.po_units = n(1);
                Value::Undefined
            }
            "sampleCoverage" => {
                self.s.sample_coverage_value = n(0).clamp(0.0, 1.0);
                self.s.sample_coverage_invert = b(1);
                Value::Undefined
            }
            "scissor" | "viewport" => {
                if i(2) < 0 || i(3) < 0 {
                    self.err(INVALID_VALUE);
                } else if op == "scissor" {
                    self.s.scissor = [i(0), i(1), i(2), i(3)];
                } else {
                    self.s.viewport = [i(0), i(1), i(2).min(TEX_LIMIT as i32), i(3).min(TEX_LIMIT as i32)];
                }
                Value::Undefined
            }
            "stencilFunc" | "stencilFuncSeparate" => {
                let (faces, k) = if op == "stencilFunc" { (FRONT_AND_BACK, 0) } else { (u(0), 1) };
                let (func, r, mask) = (u(k), i(k + 1), u(k + 1 + 1));
                if !(NEVER..=ALWAYS).contains(&func) || !matches!(faces, FRONT | BACK | FRONT_AND_BACK) {
                    self.err(INVALID_ENUM);
                } else {
                    for f in self.faces(faces) {
                        let st = &mut self.s.stencil[f];
                        st.0 = func;
                        st.1 = r;
                        st.2 = mask;
                    }
                }
                Value::Undefined
            }
            "stencilMask" | "stencilMaskSeparate" => {
                let (faces, m) = if op == "stencilMask" { (FRONT_AND_BACK, u(0)) } else { (u(0), u(1)) };
                for f in self.faces(faces) {
                    self.s.stencil[f].6 = m;
                }
                Value::Undefined
            }
            "stencilOp" | "stencilOpSeparate" => {
                let (faces, k) = if op == "stencilOp" { (FRONT_AND_BACK, 0) } else { (u(0), 1) };
                let ops = [u(k), u(k + 1), u(k + 2)];
                if !ops.iter().all(|o| matches!(*o, ZERO | KEEP | REPLACE | INCR | DECR | INVERT | INCR_WRAP | DECR_WRAP)) {
                    self.err(INVALID_ENUM);
                } else {
                    for f in self.faces(faces) {
                        let st = &mut self.s.stencil[f];
                        st.3 = ops[0];
                        st.4 = ops[1];
                        st.5 = ops[2];
                    }
                }
                Value::Undefined
            }
            "pixelStorei" => {
                let v = i(1);
                match u(0) {
                    PACK_ALIGNMENT | UNPACK_ALIGNMENT => {
                        if matches!(v, 1 | 2 | 4 | 8) {
                            if u(0) == PACK_ALIGNMENT {
                                self.s.pack_alignment = v as u32;
                            } else {
                                self.s.unpack_alignment = v as u32;
                            }
                        } else {
                            self.err(INVALID_VALUE);
                        }
                    }
                    UNPACK_FLIP_Y_WEBGL => self.s.unpack_flip_y = v != 0,
                    UNPACK_PREMULTIPLY_ALPHA_WEBGL => self.s.unpack_premultiply = v != 0,
                    UNPACK_COLORSPACE_CONVERSION_WEBGL => {
                        if matches!(v as u32, NONE | BROWSER_DEFAULT_WEBGL) {
                            self.s.unpack_colorspace = v as u32;
                        } else {
                            self.err(INVALID_ENUM);
                        }
                    }
                    p if self.webgl2 && v < 0 && matches!(p, PACK_ROW_LENGTH | PACK_SKIP_PIXELS | PACK_SKIP_ROWS | UNPACK_ROW_LENGTH | UNPACK_IMAGE_HEIGHT | UNPACK_SKIP_PIXELS | UNPACK_SKIP_ROWS | UNPACK_SKIP_IMAGES) => self.err(INVALID_VALUE),
                    PACK_ROW_LENGTH if self.webgl2 => self.s.pack_row_length = v as u32,
                    PACK_SKIP_PIXELS if self.webgl2 => self.s.pack_skip_pixels = v as u32,
                    PACK_SKIP_ROWS if self.webgl2 => self.s.pack_skip_rows = v as u32,
                    UNPACK_ROW_LENGTH if self.webgl2 => self.s.unpack_row_length = v as u32,
                    UNPACK_IMAGE_HEIGHT if self.webgl2 => self.s.unpack_image_height = v as u32,
                    UNPACK_SKIP_PIXELS if self.webgl2 => self.s.unpack_skip_pixels = v as u32,
                    UNPACK_SKIP_ROWS if self.webgl2 => self.s.unpack_skip_rows = v as u32,
                    UNPACK_SKIP_IMAGES if self.webgl2 => self.s.unpack_skip_images = v as u32,
                    _ => self.err(INVALID_ENUM),
                }
                Value::Undefined
            }
            "getParameter" => self.get_parameter(u(0)),
            "getIndexedParameter" => self.get_indexed(u(0), u(1)),
            // ---- buffers ----
            "createBuffer" => {
                let id = self.id();
                self.buffers.insert(id, BufferObj { data: Vec::new(), gpu: None, synced: true, kind: 0, usage: STATIC_DRAW, deleted: false });
                Value::Num(f64::from(id))
            }
            "deleteBuffer" => {
                let id = u(0);
                if let Some(bo) = self.buffers.get_mut(&id) {
                    bo.deleted = true;
                    bo.gpu = None;
                    for t in [&mut self.s.array_buffer, &mut self.s.copy_read, &mut self.s.copy_write, &mut self.s.uniform_buffer, &mut self.s.pixel_pack, &mut self.s.pixel_unpack, &mut self.s.tf_buffer] {
                        if *t == id {
                            *t = 0;
                        }
                    }
                    let vao = self.vao_mut();
                    if vao.element == id {
                        vao.element = 0;
                    }
                    for at in &mut vao.attribs {
                        if at.buffer == id {
                            at.buffer = 0;
                        }
                    }
                    for ub in &mut self.s.uniform_bindings {
                        if ub.0 == id {
                            *ub = (0, 0, 0);
                        }
                    }
                }
                Value::Undefined
            }
            "isBuffer" => Value::Bool(self.buffers.get(&u(0)).is_some_and(|b| !b.deleted && b.kind != 0)),
            "bindBuffer" => {
                self.bind_buffer(u(0), u(1));
                Value::Undefined
            }
            "bindBufferBase" | "bindBufferRange" => {
                let (target, index, id) = (u(0), u(1), u(2));
                let (off, size) = if op == "bindBufferRange" { (n(3) as u64, n(4) as u64) } else { (0, 0) };
                if target != UNIFORM_BUFFER {
                    if target == TRANSFORM_FEEDBACK_BUFFER {
                        self.s.tf_buffer = id;
                    } else {
                        self.err(INVALID_ENUM);
                    }
                    return Value::Undefined;
                }
                if index >= 32 {
                    self.err(INVALID_VALUE);
                    return Value::Undefined;
                }
                if op == "bindBufferRange" && id != 0 && (size == 0 || off % 16 != 0) {
                    self.err(INVALID_VALUE);
                    return Value::Undefined;
                }
                if id != 0 && !self.check_buffer_kind(id, target) {
                    return Value::Undefined;
                }
                self.s.uniform_bindings[index as usize] = (id, off, size);
                self.s.uniform_buffer = id;
                Value::Undefined
            }
            "bufferData" => {
                let (target, usage) = (u(0), u(2));
                let Some(id) = self.buffer_target(target) else { return Value::Undefined };
                if !matches!(usage, STREAM_DRAW | STATIC_DRAW | DYNAMIC_DRAW) && !(self.webgl2 && matches!(usage, STREAM_READ | STREAM_COPY | STATIC_READ | STATIC_COPY | DYNAMIC_READ | DYNAMIC_COPY)) {
                    self.err(INVALID_ENUM);
                    return Value::Undefined;
                }
                let data = match a.get(1) {
                    Some(Value::Num(size)) => {
                        if *size < 0.0 {
                            self.err(INVALID_VALUE);
                            return Value::Undefined;
                        }
                        vec![0u8; *size as usize]
                    }
                    Some(v @ Value::Str(_)) => v.bytes().unwrap_or_default(),
                    _ => {
                        self.err(INVALID_VALUE);
                        return Value::Undefined;
                    }
                };
                if let Some(bo) = self.buffers.get_mut(&id) {
                    bo.data = data;
                    bo.usage = usage;
                    bo.gpu = None;
                    bo.synced = false;
                }
                Value::Undefined
            }
            "bufferSubData" => {
                let Some(id) = self.buffer_target(u(0)) else { return Value::Undefined };
                let off = n(1);
                let data = a.get(2).and_then(Value::bytes).unwrap_or_default();
                let Some(bo) = self.buffers.get_mut(&id) else { return Value::Undefined };
                if off < 0.0 || off as usize + data.len() > bo.data.len() {
                    self.err(INVALID_VALUE);
                    return Value::Undefined;
                }
                let off = off as usize;
                bo.data[off..off + data.len()].copy_from_slice(&data);
                let pending = bo.gpu.is_some() && (self.enc.is_some() || self.pass.is_some());
                if pending {
                    self.flush_gpu();
                }
                let Some(bo) = self.buffers.get_mut(&id) else { return Value::Undefined };
                if let Some(gb) = &bo.gpu {
                    // Upload now (4-byte aligned) so draws already
                    // submitted keep the old contents.
                    let start = off & !3;
                    let end = (off + data.len()).next_multiple_of(4).min(bo.data.len().next_multiple_of(4));
                    let mut chunk = bo.data[start..end.min(bo.data.len())].to_vec();
                    chunk.resize(end - start, 0);
                    if !chunk.is_empty() {
                        self.g.queue.write_buffer(gb, start as u64, &chunk);
                    }
                }
                Value::Undefined
            }
            "getBufferSubData" => {
                let Some(id) = self.buffer_target(u(0)) else { return Value::Null };
                let (off, len) = (n(1) as usize, n(2) as usize);
                let Some(bo) = self.buffers.get(&id) else { return Value::Null };
                if off + len > bo.data.len() {
                    self.err(INVALID_VALUE);
                    return Value::Null;
                }
                latin1(&bo.data[off..off + len])
            }
            "copyBufferSubData" => {
                let (Some(r), Some(w)) = (self.buffer_target(u(0)), self.buffer_target(u(1))) else { return Value::Undefined };
                let (ro, wo, size) = (n(2) as usize, n(3) as usize, n(4) as usize);
                let src = self.buffers.get(&r).map(|b| b.data.clone()).unwrap_or_default();
                let Some(dst) = self.buffers.get_mut(&w) else { return Value::Undefined };
                if ro + size > src.len() || wo + size > dst.data.len() || (r == w && ro < wo + size && wo < ro + size) {
                    self.err(INVALID_VALUE);
                    return Value::Undefined;
                }
                dst.data[wo..wo + size].copy_from_slice(&src[ro..ro + size]);
                dst.gpu = None;
                Value::Undefined
            }
            "getBufferParameter" => {
                let Some(id) = self.buffer_target(u(0)) else { return Value::Null };
                let bo = &self.buffers[&id];
                match u(1) {
                    BUFFER_SIZE => Value::Num(bo.data.len() as f64),
                    BUFFER_USAGE => Value::Num(f64::from(bo.usage)),
                    _ => {
                        self.err(INVALID_ENUM);
                        Value::Null
                    }
                }
            }
            // ---- shaders and programs ----
            "createShader" => {
                let ty = u(0);
                if ty != VERTEX_SHADER && ty != FRAGMENT_SHADER {
                    self.err(INVALID_ENUM);
                    return Value::Null;
                }
                let id = self.id();
                self.shaders.insert(id, ShaderObj { ty, src: String::new(), compiled: None, log: String::new(), status: false, deleted: false });
                Value::Num(f64::from(id))
            }
            "shaderSource" => {
                if let Some(sh) = self.shaders.get_mut(&u(0)) {
                    sh.src = s(1);
                }
                Value::Undefined
            }
            "compileShader" => {
                let webgl2 = self.webgl2;
                if let Some(sh) = self.shaders.get_mut(&u(0)) {
                    let stage = if sh.ty == VERTEX_SHADER { glsl::Stage::Vertex } else { glsl::Stage::Fragment };
                    match glsl::compile(&sh.src, stage, webgl2) {
                        Ok(c) => {
                            sh.compiled = Some(Rc::new(c));
                            sh.status = true;
                            sh.log = String::new();
                        }
                        Err(log) => {
                            sh.compiled = None;
                            sh.status = false;
                            sh.log = log;
                        }
                    }
                }
                Value::Undefined
            }
            "getShaderParameter" => {
                let Some(sh) = self.shaders.get(&u(0)) else { return Value::Null };
                match u(1) {
                    SHADER_TYPE => Value::Num(f64::from(sh.ty)),
                    DELETE_STATUS => Value::Bool(sh.deleted),
                    COMPILE_STATUS => Value::Bool(sh.status),
                    _ => {
                        self.err(INVALID_ENUM);
                        Value::Null
                    }
                }
            }
            "getShaderInfoLog" => Value::Str(self.shaders.get(&u(0)).map_or(String::new(), |s| s.log.clone())),
            "getShaderSource" => Value::Str(self.shaders.get(&u(0)).map_or(String::new(), |s| s.src.clone())),
            "deleteShader" => {
                if let Some(sh) = self.shaders.get_mut(&u(0)) {
                    sh.deleted = true;
                }
                Value::Undefined
            }
            "isShader" => Value::Bool(self.shaders.get(&u(0)).is_some_and(|s| !s.deleted)),
            "createProgram" => {
                let id = self.id();
                self.programs.insert(
                    id,
                    ProgObj { shaders: Vec::new(), linked: None, log: String::new(), status: false, validated: false, bound: HashMap::new(), generation: 0, deleted: false, vs_blob: Vec::new(), fs_blob: Vec::new(), units: Vec::new(), locations: Vec::new(), block_bindings: Vec::new() },
                );
                Value::Num(f64::from(id))
            }
            "attachShader" => {
                let (p, sid) = (u(0), u(1));
                let Some(ty) = self.shaders.get(&sid).map(|s| s.ty) else { return Value::Undefined };
                let shaders = &self.shaders;
                let Some(prog) = self.programs.get_mut(&p) else { return Value::Undefined };
                if prog.shaders.contains(&sid) || prog.shaders.iter().any(|x| shaders.get(x).is_some_and(|s| s.ty == ty)) {
                    self.err(INVALID_OPERATION);
                } else {
                    prog.shaders.push(sid);
                }
                Value::Undefined
            }
            "detachShader" => {
                let (p, sid) = (u(0), u(1));
                if let Some(prog) = self.programs.get_mut(&p) {
                    if prog.shaders.contains(&sid) {
                        prog.shaders.retain(|x| *x != sid);
                    } else {
                        self.err(INVALID_OPERATION);
                    }
                }
                Value::Undefined
            }
            "getAttachedShaders" => Value::Arr(self.programs.get(&u(0)).map_or(Vec::new(), |p| p.shaders.iter().map(|s| Value::Num(f64::from(*s))).collect())),
            "bindAttribLocation" => {
                if u(1) >= MAX_ATTRIBS {
                    self.err(INVALID_VALUE);
                } else if s(2).starts_with("gl_") || s(2).starts_with("webgl_") || s(2).starts_with("_webgl_") {
                    self.err(INVALID_OPERATION);
                } else if let Some(p) = self.programs.get_mut(&u(0)) {
                    p.bound.insert(s(2), u(1));
                }
                Value::Undefined
            }
            "linkProgram" => {
                self.link(u(0));
                Value::Undefined
            }
            "useProgram" => {
                let p = u(0);
                if p != 0 && !self.programs.get(&p).is_some_and(|x| x.status) {
                    self.err(INVALID_OPERATION);
                } else {
                    self.s.program = p;
                }
                Value::Undefined
            }
            "validateProgram" => {
                if let Some(p) = self.programs.get_mut(&u(0)) {
                    p.validated = p.status;
                }
                Value::Undefined
            }
            "deleteProgram" => {
                if let Some(p) = self.programs.get_mut(&u(0)) {
                    p.deleted = true;
                }
                Value::Undefined
            }
            "isProgram" => Value::Bool(self.programs.get(&u(0)).is_some_and(|p| !p.deleted)),
            "getProgramParameter" => self.program_parameter(u(0), u(1)),
            "getProgramInfoLog" => Value::Str(self.programs.get(&u(0)).map_or(String::new(), |p| p.log.clone())),
            "getAttribLocation" => {
                let name = s(1);
                let loc = self.programs.get(&u(0)).and_then(|p| p.linked.as_ref()).and_then(|l| l.p.attribs.iter().find(|x| x.name == name)).map_or(-1.0, |x| f64::from(x.location));
                Value::Num(loc)
            }
            "getActiveAttrib" => {
                let Some(l) = self.programs.get(&u(0)).and_then(|p| p.linked.clone()) else { return Value::Null };
                match l.p.attribs.get(u(1) as usize) {
                    Some(at) => Value::Arr(vec![Value::Num(1.0), Value::Num(f64::from(gl_type(&at.ty))), Value::Str(at.name.clone())]),
                    None => {
                        self.err(INVALID_VALUE);
                        Value::Null
                    }
                }
            }
            "getActiveUniform" => {
                let Some(l) = self.programs.get(&u(0)).and_then(|p| p.linked.clone()) else { return Value::Null };
                match l.p.uniforms.get(u(1) as usize) {
                    Some(un) => Value::Arr(vec![Value::Num(f64::from(un.count)), Value::Num(f64::from(gl_type(&un.ty))), Value::Str(un.name.clone())]),
                    None => {
                        self.err(INVALID_VALUE);
                        Value::Null
                    }
                }
            }
            "getUniformLocation" => self.uniform_location(u(0), &s(1)),
            "uniform" => {
                // uniform(program, location, kind, columns, rows, values)
                self.set_uniform(u(0), u(1), &s(2), u(3), u(4), a.get(5));
                Value::Undefined
            }
            "getUniform" => self.get_uniform(u(0), u(1)),
            "getFragDataLocation" => {
                let name = s(1);
                Value::Num(self.programs.get(&u(0)).and_then(|p| p.linked.as_ref()).and_then(|l| l.p.output_names.iter().find(|(n, _)| *n == name)).map_or(-1.0, |(_, l)| f64::from(*l)))
            }
            "getUniformBlockIndex" => {
                let name = s(1);
                Value::Num(self.programs.get(&u(0)).and_then(|p| p.linked.as_ref()).and_then(|l| l.p.blocks.iter().position(|b| b.name == name)).map_or(f64::from(INVALID_INDEX), |i| i as f64))
            }
            "uniformBlockBinding" => {
                let (bi, binding) = (u(1) as usize, u(2));
                if let Some(p) = self.programs.get_mut(&u(0)) {
                    if bi < p.block_bindings.len() && binding < 32 {
                        p.block_bindings[bi] = binding;
                    } else {
                        self.err(INVALID_VALUE);
                    }
                }
                Value::Undefined
            }
            "getActiveUniformBlockParameter" => {
                let Some(p) = self.programs.get(&u(0)) else { return Value::Null };
                let Some(l) = p.linked.clone() else { return Value::Null };
                let bi = u(1) as usize;
                let Some(bl) = l.p.blocks.get(bi) else {
                    self.err(INVALID_VALUE);
                    return Value::Null;
                };
                let members: Vec<i64> = l.p.uniforms.iter().enumerate().filter(|(_, x)| x.block.is_some_and(|b| b.0 as usize == bi)).map(|(i, _)| i as i64).collect();
                match u(2) {
                    UNIFORM_BLOCK_BINDING => Value::Num(f64::from(p.block_bindings[bi])),
                    UNIFORM_BLOCK_DATA_SIZE => Value::Num(f64::from(bl.size)),
                    UNIFORM_BLOCK_ACTIVE_UNIFORMS => Value::Num(members.len() as f64),
                    UNIFORM_BLOCK_ACTIVE_UNIFORM_INDICES => {
                        let mut v = vec![Value::Str("U".into())];
                        v.extend(members.iter().map(|m| Value::Num(*m as f64)));
                        Value::Arr(v)
                    }
                    UNIFORM_BLOCK_REFERENCED_BY_VERTEX_SHADER => Value::Bool(bl.vs),
                    UNIFORM_BLOCK_REFERENCED_BY_FRAGMENT_SHADER => Value::Bool(bl.fs),
                    _ => {
                        self.err(INVALID_ENUM);
                        Value::Null
                    }
                }
            }
            "getActiveUniformBlockName" => Value::Str(self.programs.get(&u(0)).and_then(|p| p.linked.as_ref()).and_then(|l| l.p.blocks.get(u(1) as usize)).map_or(String::new(), |b| b.name.clone())),
            "getUniformIndices" => {
                let Some(l) = self.programs.get(&u(0)).and_then(|p| p.linked.clone()) else { return Value::Null };
                let names = match a.get(1) {
                    Some(Value::Arr(v)) => v.clone(),
                    _ => Vec::new(),
                };
                Value::Arr(
                    names
                        .iter()
                        .map(|nm| {
                            let nm = match nm {
                                Value::Str(s) => s.clone(),
                                _ => String::new(),
                            };
                            Value::Num(l.p.uniforms.iter().position(|x| x.name == nm || x.base == nm).map_or(f64::from(INVALID_INDEX), |i| i as f64))
                        })
                        .collect(),
                )
            }
            "getActiveUniforms" => {
                let Some(l) = self.programs.get(&u(0)).and_then(|p| p.linked.clone()) else { return Value::Null };
                let idx: Vec<usize> = match a.get(1) {
                    Some(Value::Arr(v)) => v.iter().map(|x| x.num() as usize).collect(),
                    _ => Vec::new(),
                };
                let pname = u(2);
                let mut out = Vec::new();
                for i in idx {
                    let Some(un) = l.p.uniforms.get(i) else {
                        self.err(INVALID_VALUE);
                        return Value::Null;
                    };
                    out.push(match pname {
                        UNIFORM_TYPE => Value::Num(f64::from(gl_type(&un.ty))),
                        UNIFORM_SIZE => Value::Num(f64::from(un.count)),
                        UNIFORM_BLOCK_INDEX => Value::Num(un.block.map_or(-1.0, |b| f64::from(b.0))),
                        UNIFORM_OFFSET => Value::Num(un.block.map_or(-1.0, |b| f64::from(b.1))),
                        UNIFORM_ARRAY_STRIDE => Value::Num(un.block.map_or(-1.0, |b| if un.count > 1 { f64::from(b.2) } else { 0.0 })),
                        UNIFORM_MATRIX_STRIDE => Value::Num(match (un.block, &un.ty) {
                            (Some(_), glsl::Ty::Mat(..)) => 16.0,
                            (Some(_), _) => 0.0,
                            _ => -1.0,
                        }),
                        UNIFORM_IS_ROW_MAJOR => Value::Bool(false),
                        _ => {
                            self.err(INVALID_ENUM);
                            return Value::Null;
                        }
                    });
                }
                Value::Arr(out)
            }
            // ---- vertex attributes ----
            "enableVertexAttribArray" | "disableVertexAttribArray" => {
                if u(0) >= MAX_ATTRIBS {
                    self.err(INVALID_VALUE);
                } else {
                    let on = op == "enableVertexAttribArray";
                    self.vao_mut().attribs[u(0) as usize].enabled = on;
                }
                Value::Undefined
            }
            "vertexAttribPointer" | "vertexAttribIPointer" => {
                let integer = op == "vertexAttribIPointer";
                let (idx, size, ty) = (u(0), u(1), u(2));
                let (norm, stride, off) = if integer { (false, i(3), n(4)) } else { (b(3), i(4), n(5)) };
                if idx >= MAX_ATTRIBS || !(1..=4).contains(&size) || !(0..=255).contains(&stride) || off < 0.0 {
                    self.err(INVALID_VALUE);
                    return Value::Undefined;
                }
                let valid = if integer {
                    matches!(ty, BYTE | UNSIGNED_BYTE | SHORT | UNSIGNED_SHORT | INT | UNSIGNED_INT)
                } else {
                    matches!(ty, BYTE | UNSIGNED_BYTE | SHORT | UNSIGNED_SHORT | FLOAT) || (self.webgl2 && matches!(ty, INT | UNSIGNED_INT | HALF_FLOAT | INT_2_10_10_10_REV | UNSIGNED_INT_2_10_10_10_REV))
                };
                if !valid {
                    self.err(INVALID_ENUM);
                    return Value::Undefined;
                }
                let tsize = type_size(ty);
                let off = off as u32;
                if !off.is_multiple_of(tsize) || !(stride as u32).is_multiple_of(tsize) {
                    self.err(INVALID_OPERATION);
                    return Value::Undefined;
                }
                let buffer = self.s.array_buffer;
                if buffer == 0 && off != 0 {
                    self.err(INVALID_OPERATION);
                    return Value::Undefined;
                }
                let at = &mut self.vao_mut().attribs[idx as usize];
                *at = AttribState { enabled: at.enabled, size, ty, norm, integer, stride: stride as u32, offset: off, buffer, divisor: at.divisor };
                Value::Undefined
            }
            "vertexAttribDivisor" => {
                if u(0) >= MAX_ATTRIBS {
                    self.err(INVALID_VALUE);
                } else {
                    self.vao_mut().attribs[u(0) as usize].divisor = u(1);
                }
                Value::Undefined
            }
            "vertexAttrib" => {
                // vertexAttrib(index, kind, x, y, z, w)
                if u(0) >= MAX_ATTRIBS {
                    self.err(INVALID_VALUE);
                } else {
                    self.s.generic[u(0) as usize] = (u(1) as u8, [n(2), n(3), n(4), n(5)]);
                }
                Value::Undefined
            }
            "getVertexAttrib" => {
                let idx = u(0);
                if idx >= MAX_ATTRIBS {
                    self.err(INVALID_VALUE);
                    return Value::Null;
                }
                let at = self.vao().attribs[idx as usize];
                match u(1) {
                    VERTEX_ATTRIB_ARRAY_BUFFER_BINDING => obj("buffer", at.buffer),
                    VERTEX_ATTRIB_ARRAY_ENABLED => Value::Bool(at.enabled),
                    VERTEX_ATTRIB_ARRAY_SIZE => Value::Num(f64::from(at.size)),
                    VERTEX_ATTRIB_ARRAY_STRIDE => Value::Num(f64::from(at.stride)),
                    VERTEX_ATTRIB_ARRAY_TYPE => Value::Num(f64::from(at.ty)),
                    VERTEX_ATTRIB_ARRAY_NORMALIZED => Value::Bool(at.norm),
                    VERTEX_ATTRIB_ARRAY_INTEGER if self.webgl2 => Value::Bool(at.integer),
                    VERTEX_ATTRIB_ARRAY_DIVISOR if self.webgl2 || self.ext.instanced => Value::Num(f64::from(at.divisor)),
                    CURRENT_VERTEX_ATTRIB => {
                        let (k, v) = self.s.generic[idx as usize];
                        let mut out = vec![Value::Str(["F", "I", "U"][k as usize].into())];
                        out.extend(v.iter().map(|x| Value::Num(*x)));
                        Value::Arr(out)
                    }
                    _ => {
                        self.err(INVALID_ENUM);
                        Value::Null
                    }
                }
            }
            "getVertexAttribOffset" => {
                if u(0) >= MAX_ATTRIBS {
                    self.err(INVALID_VALUE);
                    return Value::Num(0.0);
                }
                if u(1) != VERTEX_ATTRIB_ARRAY_POINTER {
                    self.err(INVALID_ENUM);
                    return Value::Num(0.0);
                }
                Value::Num(f64::from(self.vao().attribs[u(0) as usize].offset))
            }
            "createVertexArray" => {
                let id = self.id();
                self.vaos.insert(id, Vao::new());
                Value::Num(f64::from(id))
            }
            "deleteVertexArray" => {
                if let Some(v) = self.vaos.get_mut(&u(0)) {
                    v.deleted = true;
                    if self.s.vao == u(0) {
                        self.s.vao = 0;
                    }
                }
                Value::Undefined
            }
            "isVertexArray" => Value::Bool(self.vaos.get(&u(0)).is_some_and(|v| !v.deleted && v.bound)),
            "bindVertexArray" => {
                let id = u(0);
                if id != 0 && !self.vaos.get(&id).is_some_and(|v| !v.deleted) {
                    self.err(INVALID_OPERATION);
                } else {
                    if let Some(v) = self.vaos.get_mut(&id) {
                        v.bound = true;
                    }
                    self.s.vao = id;
                }
                Value::Undefined
            }
            // ---- drawing ----
            "drawArrays" => {
                self.draw(u(0), i(1), i(2), None, 1);
                Value::Undefined
            }
            "drawArraysInstanced" => {
                self.draw(u(0), i(1), i(2), None, i(3));
                Value::Undefined
            }
            "drawElements" => {
                self.draw(u(0), 0, i(1), Some((u(2), n(3))), 1);
                Value::Undefined
            }
            "drawElementsInstanced" => {
                self.draw(u(0), 0, i(1), Some((u(2), n(3))), i(4));
                Value::Undefined
            }
            "drawRangeElements" => {
                if i(2) < i(1) {
                    self.err(INVALID_VALUE);
                    return Value::Undefined;
                }
                self.draw(u(0), 0, i(3), Some((u(4), n(5))), 1);
                Value::Undefined
            }
            "clear" => {
                let mask = u(0);
                if mask & !(COLOR_BUFFER_BIT | DEPTH_BUFFER_BIT | STENCIL_BUFFER_BIT) != 0 {
                    self.err(INVALID_VALUE);
                } else {
                    self.clear(mask, None);
                }
                Value::Undefined
            }
            "clearBuffer" => {
                // clearBuffer(buffer, drawbuffer, kind, values | depth, stencil)
                self.clear_buffer(u(0), u(1), &s(2), a.get(3), n(4), i(5));
                Value::Undefined
            }
            "drawBuffers" => {
                let list: Vec<u32> = match a.first() {
                    Some(Value::Arr(v)) => v.iter().map(|x| x.num() as u32).collect(),
                    _ => Vec::new(),
                };
                self.draw_buffers(&list);
                Value::Undefined
            }
            "readBuffer" => {
                let src = u(0);
                if self.s.read_fbo == 0 {
                    if matches!(src, BACK | NONE) {
                        self.s.default_read_buffer = src;
                    } else {
                        self.err(INVALID_OPERATION);
                    }
                } else if src == NONE || (COLOR_ATTACHMENT0..COLOR_ATTACHMENT0 + 8).contains(&src) {
                    if let Some(f) = self.fbos.get_mut(&self.s.read_fbo) {
                        f.read_buffer = src;
                    }
                } else {
                    self.err(INVALID_ENUM);
                }
                Value::Undefined
            }
            "finish" | "flush" => Value::Undefined,
            "readPixels" => self.read_pixels(i(0), i(1), i(2), i(3), u(4), u(5)),
            // ---- textures, framebuffers, renderbuffers ----
            _ => self.call_tex(op, a),
        }
    }

    fn faces(&self, f: u32) -> Vec<usize> {
        match f {
            FRONT => vec![0],
            BACK => vec![1],
            _ => vec![0, 1],
        }
    }

    pub(crate) fn vao(&self) -> &Vao {
        if self.s.vao == 0 { &self.default_vao } else { self.vaos.get(&self.s.vao).unwrap_or(&self.default_vao) }
    }

    pub(crate) fn vao_mut(&mut self) -> &mut Vao {
        if self.s.vao == 0 || !self.vaos.contains_key(&self.s.vao) {
            &mut self.default_vao
        } else {
            self.vaos.get_mut(&self.s.vao).unwrap_or_else(|| unreachable!())
        }
    }

    /// WebGL forbids a buffer used for indices from serving other targets
    /// and the reverse (WebGL §5.1).
    fn check_buffer_kind(&mut self, id: u32, target: u32) -> bool {
        let want = if target == ELEMENT_ARRAY_BUFFER { 1 } else { 2 };
        let Some(bo) = self.buffers.get_mut(&id) else {
            self.err(INVALID_OPERATION);
            return false;
        };
        if bo.deleted {
            self.err(INVALID_OPERATION);
            return false;
        }
        if bo.kind == 0 {
            bo.kind = want;
        } else if bo.kind != want {
            self.err(INVALID_OPERATION);
            return false;
        }
        true
    }

    fn bind_buffer(&mut self, target: u32, id: u32) {
        let valid = matches!(target, ARRAY_BUFFER | ELEMENT_ARRAY_BUFFER) || (self.webgl2 && matches!(target, COPY_READ_BUFFER | COPY_WRITE_BUFFER | PIXEL_PACK_BUFFER | PIXEL_UNPACK_BUFFER | UNIFORM_BUFFER | TRANSFORM_FEEDBACK_BUFFER));
        if !valid {
            self.err(INVALID_ENUM);
            return;
        }
        if id != 0 && !self.check_buffer_kind(id, target) {
            return;
        }
        match target {
            ARRAY_BUFFER => self.s.array_buffer = id,
            ELEMENT_ARRAY_BUFFER => self.vao_mut().element = id,
            COPY_READ_BUFFER => self.s.copy_read = id,
            COPY_WRITE_BUFFER => self.s.copy_write = id,
            PIXEL_PACK_BUFFER => self.s.pixel_pack = id,
            PIXEL_UNPACK_BUFFER => self.s.pixel_unpack = id,
            UNIFORM_BUFFER => self.s.uniform_buffer = id,
            _ => self.s.tf_buffer = id,
        }
    }

    /// The buffer bound to `target`, or the error.
    fn buffer_target(&mut self, target: u32) -> Option<u32> {
        let id = match target {
            ARRAY_BUFFER => self.s.array_buffer,
            ELEMENT_ARRAY_BUFFER => self.vao().element,
            COPY_READ_BUFFER if self.webgl2 => self.s.copy_read,
            COPY_WRITE_BUFFER if self.webgl2 => self.s.copy_write,
            PIXEL_PACK_BUFFER if self.webgl2 => self.s.pixel_pack,
            PIXEL_UNPACK_BUFFER if self.webgl2 => self.s.pixel_unpack,
            UNIFORM_BUFFER if self.webgl2 => self.s.uniform_buffer,
            TRANSFORM_FEEDBACK_BUFFER if self.webgl2 => self.s.tf_buffer,
            _ => {
                self.err(INVALID_ENUM);
                return None;
            }
        };
        if id == 0 {
            self.err(INVALID_OPERATION);
            return None;
        }
        Some(id)
    }

    /// Varying vectors a program may use: the device's inter-stage limit,
    /// at most Chrome's 30.
    fn varying_vectors(&self) -> u32 {
        (self.g.device.limits().max_inter_stage_shader_components / 4).min(30)
    }

    /// The GPU copy of a buffer, uploaded if it changed.
    pub(crate) fn gpu_buffer(&mut self, id: u32) -> Option<wgpu::Buffer> {
        let bo = self.buffers.get_mut(&id)?;
        if bo.gpu.is_none() {
            // Padded by the largest stride: GL needs only the last vertex's
            // attribute to fit, Metal a whole stride (or it reads zeros).
            let mut data = bo.data.clone();
            data.resize(data.len().next_multiple_of(4) + 256, 0);
            use wgpu::util::DeviceExt;
            bo.gpu = Some(self.g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("webgl buffer"),
                contents: &data,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::INDEX | wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            }));
            bo.synced = true;
        }
        bo.gpu.clone()
    }

    // ---- programs ----------------------------------------------------------------

    fn link(&mut self, pid: u32) {
        let Some(p) = self.programs.get(&pid) else { return };
        let shaders: Vec<(u32, Option<Rc<glsl::Shader>>)> = p.shaders.iter().filter_map(|s| self.shaders.get(s).map(|x| (x.ty, x.compiled.clone()))).collect();
        let vs = shaders.iter().find(|s| s.0 == VERTEX_SHADER).and_then(|s| s.1.clone());
        let fs = shaders.iter().find(|s| s.0 == FRAGMENT_SHADER).and_then(|s| s.1.clone());
        let bound = p.bound.clone();
        let result = match (vs, fs) {
            (Some(v), Some(f)) => glsl::link(&v, &f, &bound, MAX_ATTRIBS),
            (None, _) if !shaders.iter().any(|s| s.0 == VERTEX_SHADER) => Err("ERROR: Missing vertex shader.\n".into()),
            (_, None) if !shaders.iter().any(|s| s.0 == FRAGMENT_SHADER) => Err("ERROR: Missing fragment shader.\n".into()),
            _ => Err("ERROR: One or more attached shaders not successfully compiled\n".into()),
        };
        let device = &self.g.device;
        let p = self.programs.get_mut(&pid).unwrap_or_else(|| unreachable!());
        p.generation += 1;
        match result {
            Ok(prog) => {
                let module = |label: &str, src: &str| crate::gpu::timed(|| device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(src.into()) }));
                let vs = module("webgl vertex", &prog.vs_wgsl);
                let fs = module("webgl fragment", &prog.fs_wgsl);
                p.vs_blob = vec![0; prog.vs_size as usize];
                p.fs_blob = vec![0; prog.fs_size as usize];
                p.units = vec![0; prog.samplers.len()];
                p.locations.clear();
                p.block_bindings = vec![0; prog.blocks.len()];
                p.linked = Some(Rc::new(Linked { p: prog, vs, fs }));
                p.status = true;
                p.log = String::new();
            }
            Err(log) => {
                p.linked = None;
                p.status = false;
                p.log = log;
            }
        }
        if self.s.program == pid && !self.programs[&pid].status {
            // The current executable stays until another is used; here
            // drawing with it errors.
        }
    }

    fn program_parameter(&mut self, pid: u32, pname: u32) -> Value {
        let Some(p) = self.programs.get(&pid) else { return Value::Null };
        let l = p.linked.clone();
        match pname {
            DELETE_STATUS => Value::Bool(p.deleted),
            LINK_STATUS => Value::Bool(p.status),
            VALIDATE_STATUS => Value::Bool(p.validated),
            ATTACHED_SHADERS => Value::Num(p.shaders.len() as f64),
            ACTIVE_ATTRIBUTES => Value::Num(l.map_or(0, |l| l.p.attribs.len()) as f64),
            ACTIVE_UNIFORMS => Value::Num(l.map_or(0, |l| l.p.uniforms.len()) as f64),
            ACTIVE_UNIFORM_BLOCKS if self.webgl2 => Value::Num(l.map_or(0, |l| l.p.blocks.len()) as f64),
            TRANSFORM_FEEDBACK_BUFFER_MODE if self.webgl2 => Value::Num(f64::from(SEPARATE_ATTRIBS)),
            TRANSFORM_FEEDBACK_VARYINGS if self.webgl2 => Value::Num(0.0),
            _ => {
                self.err(INVALID_ENUM);
                Value::Null
            }
        }
    }

    fn uniform_location(&mut self, pid: u32, name: &str) -> Value {
        let Some(p) = self.programs.get_mut(&pid) else { return Value::Null };
        let Some(l) = p.linked.clone() else {
            self.err(INVALID_OPERATION);
            return Value::Null;
        };
        // `name`, `name[0]` or `name[k]`.
        let (base, idx) = match name.strip_suffix(']').and_then(|s| s.rsplit_once('[')) {
            Some((b, k)) => match k.parse::<u32>() {
                Ok(k) => (b, Some(k)),
                Err(_) => return Value::Null,
            },
            None => (name, None),
        };
        let found = l.p.uniforms.iter().position(|u| u.block.is_none() && (u.name == name || (u.base == base && (idx.is_some() || u.count > 1 || u.name == base)) && idx.is_none_or(|k| k < u.count)));
        let Some(ui) = found else { return Value::Null };
        let un = &l.p.uniforms[ui];
        let elem = if un.name == name && idx.is_some() && un.count == 1 { 0 } else { idx.unwrap_or(0) };
        if un.count == 1 && idx.is_some_and(|k| k > 0) {
            return Value::Null;
        }
        let key = (ui, elem);
        let li = match p.locations.iter().position(|x| *x == key) {
            Some(i) => i,
            None => {
                p.locations.push(key);
                p.locations.len() - 1
            }
        };
        Value::Arr(vec![Value::Num(f64::from(pid)), Value::Num(li as f64), Value::Num(f64::from(p.generation))])
    }

    /// Writes uniform values. `kind` is "f", "i", "ui" or "m" (matrix,
    /// with `cols`×`rows`); `vals` an array of numbers.
    #[allow(clippy::too_many_lines, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn set_uniform(&mut self, pid: u32, loc: u32, kind: &str, cols: u32, rows: u32, vals: Option<&Value>) {
        if pid != self.s.program || pid == 0 {
            self.err(INVALID_OPERATION);
            return;
        }
        let Some(p) = self.programs.get_mut(&pid) else { return };
        let Some(l) = p.linked.clone() else { return };
        let Some(&(ui, elem)) = p.locations.get(loc as usize) else {
            self.errors.push(INVALID_OPERATION);
            return;
        };
        let un = &l.p.uniforms[ui];
        let vals: Vec<f64> = match vals {
            Some(Value::Arr(v)) => v.iter().map(Value::num).collect(),
            _ => Vec::new(),
        };
        use glsl::{Kind as K, Ty};
        // The uniform's components per element, and whether `kind` fits.
        let (comps, ok, scalar_kind) = match &un.ty {
            Ty::Scalar(k) => (1, kind_fits(kind, *k, cols == 1), *k),
            Ty::Vec(n, k) => (u32::from(*n), kind_fits(kind, *k, cols == u32::from(*n)), *k),
            Ty::Mat(c, r) => (u32::from(*c) * u32::from(*r), kind == "m" && cols == u32::from(*c) && rows == u32::from(*r), K::F),
            Ty::Sampler(_) => (1, kind == "i" && cols == 1, K::I),
            _ => (0, false, K::F),
        };
        if !ok {
            self.err(INVALID_OPERATION);
            return;
        }
        if vals.is_empty() || !(vals.len() as u32).is_multiple_of(comps) {
            self.err(INVALID_VALUE);
            return;
        }
        let count = vals.len() as u32 / comps;
        if count > 1 && un.count == 1 {
            self.err(INVALID_OPERATION);
            return;
        }
        let count = count.min(un.count - elem);
        if let Some(slot) = un.sampler {
            let v = vals[0] as i32;
            if !(0..32).contains(&v) {
                self.err(INVALID_VALUE);
                return;
            }
            p.units[slot as usize] = v;
            return;
        }
        let write = |blob: &mut Vec<u8>, slot: glsl::Slot| {
            for e in 0..count {
                let base = (slot.offset + (elem + e) * slot.stride) as usize;
                let src = &vals[(e * comps) as usize..((e + 1) * comps) as usize];
                match &un.ty {
                    Ty::Mat(c, r) => {
                        // Columns padded to vec4 for 3- and 4-row matrices.
                        let col_stride = if *r == 2 { 8 } else { 16 };
                        for ci in 0..u32::from(*c) {
                            for ri in 0..u32::from(*r) {
                                let v = src[(ci * u32::from(*r) + ri) as usize] as f32;
                                let at = base + (ci * col_stride + ri * 4) as usize;
                                if at + 4 <= blob.len() {
                                    blob[at..at + 4].copy_from_slice(&v.to_le_bytes());
                                }
                            }
                        }
                    }
                    _ => {
                        for (k, v) in src.iter().enumerate() {
                            let bytes = match scalar_kind {
                                K::F => (*v as f32).to_le_bytes(),
                                K::I => (*v as i32).to_le_bytes(),
                                K::U => (*v as u32).to_le_bytes(),
                                K::B => u32::from(*v != 0.0).to_le_bytes(),
                            };
                            let at = base + k * 4;
                            if at + 4 <= blob.len() {
                                blob[at..at + 4].copy_from_slice(&bytes);
                            }
                        }
                    }
                }
            }
        };
        if let Some(s) = un.vs {
            write(&mut p.vs_blob, s);
        }
        if let Some(s) = un.fs {
            write(&mut p.fs_blob, s);
        }
    }

    #[allow(clippy::cast_possible_truncation)]
    fn get_uniform(&mut self, pid: u32, loc: u32) -> Value {
        let Some(p) = self.programs.get(&pid) else { return Value::Null };
        let Some(l) = p.linked.clone() else {
            self.err(INVALID_OPERATION);
            return Value::Null;
        };
        let Some(&(ui, elem)) = p.locations.get(loc as usize) else {
            self.err(INVALID_OPERATION);
            return Value::Null;
        };
        let un = &l.p.uniforms[ui];
        if let Some(slot) = un.sampler {
            return Value::Num(f64::from(p.units[slot as usize]));
        }
        let (blob, slot) = match (un.vs, un.fs) {
            (Some(s), _) => (&p.vs_blob, s),
            (_, Some(s)) => (&p.fs_blob, s),
            _ => return Value::Null,
        };
        let base = (slot.offset + elem * slot.stride) as usize;
        let rd = |at: usize| blob.get(at..at + 4).map_or([0u8; 4], |b| [b[0], b[1], b[2], b[3]]);
        use glsl::{Kind as K, Ty};
        let comp = |k: K, at: usize| -> Value {
            let b = rd(at);
            match k {
                K::F => Value::Num(f64::from(f32::from_le_bytes(b))),
                K::I => Value::Num(f64::from(i32::from_le_bytes(b))),
                K::U => Value::Num(f64::from(u32::from_le_bytes(b))),
                K::B => Value::Bool(u32::from_le_bytes(b) != 0),
            }
        };
        match &un.ty {
            Ty::Scalar(k) => comp(*k, base),
            Ty::Vec(n, k) => {
                let tag = match k {
                    K::F => "F",
                    K::I => "I",
                    K::U => "U",
                    K::B => "B",
                };
                let mut v = vec![Value::Str(tag.into())];
                v.extend((0..usize::from(*n)).map(|i| comp(*k, base + i * 4)));
                Value::Arr(v)
            }
            Ty::Mat(c, r) => {
                let col_stride = if *r == 2 { 8 } else { 16 };
                let mut v = vec![Value::Str("F".into())];
                for ci in 0..usize::from(*c) {
                    for ri in 0..usize::from(*r) {
                        v.push(comp(K::F, base + ci * col_stride + ri * 4));
                    }
                }
                Value::Arr(v)
            }
            _ => Value::Null,
        }
    }

    // ---- getParameter -------------------------------------------------------------

    #[allow(clippy::too_many_lines, clippy::cast_lossless)]
    fn get_parameter(&mut self, p: u32) -> Value {
        let s = &self.s;
        let unit = s.units[s.active_texture as usize];
        let num = |v: f64| Value::Num(v);
        let w2 = self.webgl2;
        let depth_bits = if self.s.draw_fbo == 0 { if self.attrs.depth { 24.0 } else { 0.0 } } else { 24.0 };
        let stencil_bits = if self.s.draw_fbo == 0 { if self.attrs.stencil { 8.0 } else { 0.0 } } else { 8.0 };
        
        match p {
            ACTIVE_TEXTURE => num(f64::from(TEXTURE0 + s.active_texture)),
            ALIASED_LINE_WIDTH_RANGE => f32s(&[1.0, 1.0]),
            ALIASED_POINT_SIZE_RANGE => f32s(&[1.0, 511.0]),
            RED_BITS | GREEN_BITS | BLUE_BITS => num(8.0),
            ALPHA_BITS => num(if s.draw_fbo == 0 && !self.attrs.alpha { 0.0 } else { 8.0 }),
            DEPTH_BITS => num(depth_bits),
            STENCIL_BITS => num(stencil_bits),
            ARRAY_BUFFER_BINDING => obj("buffer", s.array_buffer),
            ELEMENT_ARRAY_BUFFER_BINDING => obj("buffer", self.vao().element),
            BLEND => Value::Bool(s.blend),
            BLEND_COLOR => f32s(&s.blend_color),
            BLEND_DST_ALPHA => num(f64::from(s.blend_func.3)),
            BLEND_DST_RGB => num(f64::from(s.blend_func.1)),
            BLEND_SRC_ALPHA => num(f64::from(s.blend_func.2)),
            BLEND_SRC_RGB => num(f64::from(s.blend_func.0)),
            BLEND_EQUATION_RGB => num(f64::from(s.blend_eq.0)),
            BLEND_EQUATION_ALPHA => num(f64::from(s.blend_eq.1)),
            COLOR_CLEAR_VALUE => f32s(&s.clear_color),
            COLOR_WRITEMASK => Value::Arr(s.color_mask.iter().map(|b| Value::Bool(*b)).collect()),
            COMPRESSED_TEXTURE_FORMATS => Value::Arr(vec![Value::Str("U".into())]),
            CULL_FACE => Value::Bool(s.cull),
            CULL_FACE_MODE => num(f64::from(s.cull_mode)),
            CURRENT_PROGRAM => obj("program", s.program),
            DEPTH_CLEAR_VALUE => num(s.clear_depth),
            DEPTH_FUNC => num(f64::from(s.depth_func)),
            DEPTH_RANGE => f32s(&[s.depth_range.0, s.depth_range.1]),
            DEPTH_TEST => Value::Bool(s.depth_test),
            DEPTH_WRITEMASK => Value::Bool(s.depth_mask),
            DITHER => Value::Bool(s.dither),
            FRAMEBUFFER_BINDING => obj("framebuffer", s.draw_fbo),
            FRONT_FACE => num(f64::from(s.front_face)),
            GENERATE_MIPMAP_HINT => num(f64::from(s.generate_mipmap_hint)),
            IMPLEMENTATION_COLOR_READ_FORMAT => num(f64::from(RGBA)),
            IMPLEMENTATION_COLOR_READ_TYPE => num(f64::from(UNSIGNED_BYTE)),
            LINE_WIDTH => num(s.line_width),
            MAX_COMBINED_TEXTURE_IMAGE_UNITS => num(32.0),
            MAX_CUBE_MAP_TEXTURE_SIZE | MAX_RENDERBUFFER_SIZE | MAX_TEXTURE_SIZE => num(f64::from(TEX_LIMIT)),
            MAX_FRAGMENT_UNIFORM_VECTORS | MAX_VERTEX_UNIFORM_VECTORS => num(1024.0),
            MAX_TEXTURE_IMAGE_UNITS | MAX_VERTEX_TEXTURE_IMAGE_UNITS => num(16.0),
            // The device's inter-stage limit, at most Chrome's 30 vectors.
            MAX_VARYING_VECTORS => num(f64::from(self.varying_vectors())),
            MAX_VERTEX_ATTRIBS => num(f64::from(MAX_ATTRIBS)),
            MAX_VIEWPORT_DIMS => i32s(&[i64::from(TEX_LIMIT), i64::from(TEX_LIMIT)]),
            PACK_ALIGNMENT => num(f64::from(s.pack_alignment)),
            UNPACK_ALIGNMENT => num(f64::from(s.unpack_alignment)),
            POLYGON_OFFSET_FACTOR => num(s.po_factor),
            POLYGON_OFFSET_FILL => Value::Bool(s.polygon_offset),
            POLYGON_OFFSET_UNITS => num(s.po_units),
            RENDERBUFFER_BINDING => obj("renderbuffer", s.renderbuffer),
            RENDERER => Value::Str("WebKit WebGL".into()),
            VENDOR => Value::Str("WebKit".into()),
            VERSION => Value::Str(if w2 { "WebGL 2.0 (OpenGL ES 3.0 Chromium)" } else { "WebGL 1.0 (OpenGL ES 2.0 Chromium)" }.into()),
            SHADING_LANGUAGE_VERSION => Value::Str(if w2 { "WebGL GLSL ES 3.00 (OpenGL ES GLSL ES 3.0 Chromium)" } else { "WebGL GLSL ES 1.0 (OpenGL ES GLSL ES 1.0 Chromium)" }.into()),
            SAMPLES => num(if s.draw_fbo == 0 && self.attrs.antialias { 4.0 } else { 0.0 }),
            SAMPLE_BUFFERS => num(if s.draw_fbo == 0 && self.attrs.antialias { 1.0 } else { 0.0 }),
            SAMPLE_ALPHA_TO_COVERAGE => Value::Bool(s.sample_alpha_to_coverage),
            SAMPLE_COVERAGE => Value::Bool(s.sample_coverage),
            SAMPLE_COVERAGE_INVERT => Value::Bool(s.sample_coverage_invert),
            SAMPLE_COVERAGE_VALUE => num(s.sample_coverage_value),
            SCISSOR_BOX => i32s(&s.scissor.map(i64::from)),
            SCISSOR_TEST => Value::Bool(s.scissor_test),
            VIEWPORT => i32s(&s.viewport.map(i64::from)),
            STENCIL_TEST => Value::Bool(s.stencil_test),
            STENCIL_CLEAR_VALUE => num(f64::from(s.clear_stencil)),
            STENCIL_FUNC => num(f64::from(s.stencil[0].0)),
            STENCIL_REF => num(f64::from(s.stencil[0].1)),
            STENCIL_VALUE_MASK => num(f64::from(s.stencil[0].2)),
            STENCIL_FAIL => num(f64::from(s.stencil[0].3)),
            STENCIL_PASS_DEPTH_FAIL => num(f64::from(s.stencil[0].4)),
            STENCIL_PASS_DEPTH_PASS => num(f64::from(s.stencil[0].5)),
            STENCIL_WRITEMASK => num(f64::from(s.stencil[0].6)),
            STENCIL_BACK_FUNC => num(f64::from(s.stencil[1].0)),
            STENCIL_BACK_REF => num(f64::from(s.stencil[1].1)),
            STENCIL_BACK_VALUE_MASK => num(f64::from(s.stencil[1].2)),
            STENCIL_BACK_FAIL => num(f64::from(s.stencil[1].3)),
            STENCIL_BACK_PASS_DEPTH_FAIL => num(f64::from(s.stencil[1].4)),
            STENCIL_BACK_PASS_DEPTH_PASS => num(f64::from(s.stencil[1].5)),
            STENCIL_BACK_WRITEMASK => num(f64::from(s.stencil[1].6)),
            SUBPIXEL_BITS => num(4.0),
            TEXTURE_BINDING_2D => obj("texture", unit[0]),
            TEXTURE_BINDING_CUBE_MAP => obj("texture", unit[1]),
            UNPACK_FLIP_Y_WEBGL => Value::Bool(s.unpack_flip_y),
            UNPACK_PREMULTIPLY_ALPHA_WEBGL => Value::Bool(s.unpack_premultiply),
            UNPACK_COLORSPACE_CONVERSION_WEBGL => num(f64::from(s.unpack_colorspace)),
            VERTEX_ARRAY_BINDING if w2 || self.ext.vao => obj("vertexArray", s.vao),
            MAX_DRAW_BUFFERS | MAX_COLOR_ATTACHMENTS if w2 || self.ext.draw_buffers => num(8.0),
            p if (DRAW_BUFFER0..DRAW_BUFFER0 + 8).contains(&p) && (w2 || self.ext.draw_buffers) => {
                let k = (p - DRAW_BUFFER0) as usize;
                if s.draw_fbo == 0 {
                    // Chrome reports BACK for every draw buffer of the default
                    // framebuffer (the GL spec has NONE past the first).
                    num(f64::from(if k == 0 { s.default_draw_buffer } else { BACK }))
                } else {
                    num(f64::from(self.fbos.get(&s.draw_fbo).map_or(NONE, |f| f.draw_buffers[k])))
                }
            }
            MAX_TEXTURE_MAX_ANISOTROPY_EXT if self.ext.anisotropic => num(16.0),
            FRAGMENT_SHADER_DERIVATIVE_HINT if w2 || self.ext.derivatives => num(f64::from(s.derivative_hint)),
            _ if !w2 => {
                self.err(INVALID_ENUM);
                Value::Null
            }
            COPY_READ_BUFFER_BINDING => obj("buffer", s.copy_read),
            COPY_WRITE_BUFFER_BINDING => obj("buffer", s.copy_write),
            READ_FRAMEBUFFER_BINDING => obj("framebuffer", s.read_fbo),
            MAX_3D_TEXTURE_SIZE | MAX_ARRAY_TEXTURE_LAYERS => num(2048.0),
            MAX_CLIENT_WAIT_TIMEOUT_WEBGL | MAX_SERVER_WAIT_TIMEOUT => num(0.0),
            MAX_COMBINED_FRAGMENT_UNIFORM_COMPONENTS | MAX_COMBINED_VERTEX_UNIFORM_COMPONENTS => num(69632.0),
            MAX_COMBINED_UNIFORM_BLOCKS | MAX_UNIFORM_BUFFER_BINDINGS => num(32.0),
            MAX_ELEMENTS_INDICES | MAX_ELEMENTS_VERTICES => num(2_147_483_647.0),
            MAX_ELEMENT_INDEX => num(4_294_967_294.0),
            MAX_FRAGMENT_INPUT_COMPONENTS | MAX_VARYING_COMPONENTS | MAX_VERTEX_OUTPUT_COMPONENTS => num(f64::from(self.varying_vectors() * 4)),
            MAX_FRAGMENT_UNIFORM_BLOCKS | MAX_VERTEX_UNIFORM_BLOCKS => num(16.0),
            MAX_FRAGMENT_UNIFORM_COMPONENTS | MAX_VERTEX_UNIFORM_COMPONENTS => num(4096.0),
            MAX_PROGRAM_TEXEL_OFFSET => num(7.0),
            MIN_PROGRAM_TEXEL_OFFSET => num(-8.0),
            MAX_SAMPLES => num(4.0),
            MAX_TEXTURE_LOD_BIAS => num(15.0),
            MAX_TRANSFORM_FEEDBACK_INTERLEAVED_COMPONENTS => num(128.0),
            MAX_TRANSFORM_FEEDBACK_SEPARATE_ATTRIBS | MAX_TRANSFORM_FEEDBACK_SEPARATE_COMPONENTS => num(4.0),
            MAX_UNIFORM_BLOCK_SIZE => num(16384.0),
            PACK_ROW_LENGTH => num(f64::from(s.pack_row_length)),
            PACK_SKIP_PIXELS => num(f64::from(s.pack_skip_pixels)),
            PACK_SKIP_ROWS => num(f64::from(s.pack_skip_rows)),
            UNPACK_ROW_LENGTH => num(f64::from(s.unpack_row_length)),
            UNPACK_IMAGE_HEIGHT => num(f64::from(s.unpack_image_height)),
            UNPACK_SKIP_PIXELS => num(f64::from(s.unpack_skip_pixels)),
            UNPACK_SKIP_ROWS => num(f64::from(s.unpack_skip_rows)),
            UNPACK_SKIP_IMAGES => num(f64::from(s.unpack_skip_images)),
            PIXEL_PACK_BUFFER_BINDING => obj("buffer", s.pixel_pack),
            PIXEL_UNPACK_BUFFER_BINDING => obj("buffer", s.pixel_unpack),
            RASTERIZER_DISCARD => Value::Bool(s.rasterizer_discard),
            READ_BUFFER => {
                if s.read_fbo == 0 {
                    num(f64::from(s.default_read_buffer))
                } else {
                    num(f64::from(self.fbos.get(&s.read_fbo).map_or(NONE, |f| f.read_buffer)))
                }
            }
            SAMPLER_BINDING => obj("sampler", s.sampler_units[s.active_texture as usize]),
            TEXTURE_BINDING_2D_ARRAY => obj("texture", unit[3]),
            TEXTURE_BINDING_3D => obj("texture", unit[2]),
            TRANSFORM_FEEDBACK_ACTIVE | TRANSFORM_FEEDBACK_PAUSED => Value::Bool(false),
            TRANSFORM_FEEDBACK_BINDING => Value::Null,
            TRANSFORM_FEEDBACK_BUFFER_BINDING => obj("buffer", s.tf_buffer),
            UNIFORM_BUFFER_BINDING => obj("buffer", s.uniform_buffer),
            UNIFORM_BUFFER_OFFSET_ALIGNMENT => num(16.0),
            _ => {
                self.err(INVALID_ENUM);
                Value::Null
            }
        }
    }

    fn get_indexed(&mut self, target: u32, index: u32) -> Value {
        if !self.webgl2 {
            self.err(INVALID_ENUM);
            return Value::Null;
        }
        if index >= 32 {
            self.err(INVALID_VALUE);
            return Value::Null;
        }
        #[allow(clippy::cast_precision_loss)]
        let b = self.s.uniform_bindings[index as usize];
        match target {
            UNIFORM_BUFFER_BINDING => obj("buffer", b.0),
            UNIFORM_BUFFER_START => Value::Num(b.1 as f64),
            UNIFORM_BUFFER_SIZE => Value::Num(b.2 as f64),
            TRANSFORM_FEEDBACK_BUFFER_BINDING => Value::Null,
            _ => {
                self.err(INVALID_ENUM);
                Value::Null
            }
        }
    }
}

/// Whether a `uniform*` call of `kind` sets a uniform of scalar kind `k`.
fn kind_fits(kind: &str, k: glsl::Kind, count_ok: bool) -> bool {
    use glsl::Kind as K;
    count_ok
        && match kind {
            "f" => matches!(k, K::F | K::B),
            "i" => matches!(k, K::I | K::B),
            "ui" => matches!(k, K::U | K::B),
            _ => false,
        }
}

/// A GLSL type's GL enum (`getActiveUniform`'s `type`).
#[must_use]
pub fn gl_type(t: &glsl::Ty) -> u32 {
    use glsl::{Dim, Kind as K, Ty};
    match t {
        Ty::Scalar(K::F) => FLOAT,
        Ty::Scalar(K::I) => INT,
        Ty::Scalar(K::U) => UNSIGNED_INT,
        Ty::Scalar(K::B) => BOOL,
        Ty::Vec(2, K::F) => FLOAT_VEC2,
        Ty::Vec(3, K::F) => FLOAT_VEC3,
        Ty::Vec(_, K::F) => FLOAT_VEC4,
        Ty::Vec(2, K::I) => INT_VEC2,
        Ty::Vec(3, K::I) => INT_VEC3,
        Ty::Vec(_, K::I) => INT_VEC4,
        Ty::Vec(2, K::U) => UNSIGNED_INT_VEC2,
        Ty::Vec(3, K::U) => UNSIGNED_INT_VEC3,
        Ty::Vec(_, K::U) => UNSIGNED_INT_VEC4,
        Ty::Vec(2, K::B) => BOOL_VEC2,
        Ty::Vec(3, K::B) => BOOL_VEC3,
        Ty::Vec(_, K::B) => BOOL_VEC4,
        Ty::Mat(2, 2) => FLOAT_MAT2,
        Ty::Mat(3, 3) => FLOAT_MAT3,
        Ty::Mat(4, 4) => FLOAT_MAT4,
        Ty::Mat(2, 3) => FLOAT_MAT2x3,
        Ty::Mat(2, 4) => FLOAT_MAT2x4,
        Ty::Mat(3, 2) => FLOAT_MAT3x2,
        Ty::Mat(3, 4) => FLOAT_MAT3x4,
        Ty::Mat(4, 2) => FLOAT_MAT4x2,
        Ty::Mat(_, _) => FLOAT_MAT4x3,
        Ty::Sampler(s) => match (s.dim, s.kind, s.shadow) {
            (Dim::D2, K::F, false) => SAMPLER_2D,
            (Dim::Cube, K::F, false) => SAMPLER_CUBE,
            (Dim::D3, K::F, _) => SAMPLER_3D,
            (Dim::D2Array, K::F, false) => SAMPLER_2D_ARRAY,
            (Dim::D2, _, true) => SAMPLER_2D_SHADOW,
            (Dim::Cube, _, true) => SAMPLER_CUBE_SHADOW,
            (Dim::D2Array, _, true) => SAMPLER_2D_ARRAY_SHADOW,
            (Dim::D2, K::I, _) => INT_SAMPLER_2D,
            (Dim::D3, K::I, _) => INT_SAMPLER_3D,
            (Dim::Cube, K::I, _) => INT_SAMPLER_CUBE,
            (Dim::D2Array, K::I, _) => INT_SAMPLER_2D_ARRAY,
            (Dim::D2, _, _) => UNSIGNED_INT_SAMPLER_2D,
            (Dim::D3, _, _) => UNSIGNED_INT_SAMPLER_3D,
            (Dim::Cube, _, _) => UNSIGNED_INT_SAMPLER_CUBE,
            (Dim::D2Array, _, _) => UNSIGNED_INT_SAMPLER_2D_ARRAY,
        },
        _ => 0,
    }
}

/// Bytes of a vertex attribute component type.
#[must_use]
pub fn type_size(ty: u32) -> u32 {
    match ty {
        BYTE | UNSIGNED_BYTE => 1,
        SHORT | UNSIGNED_SHORT | HALF_FLOAT => 2,
        _ => 4,
    }
}
