//! WebGPU (W3C WebGPU) on wgpu (ADR-0057).
//!
//! A [`Session`] holds one page's adapters, devices and every object made
//! from them, by id. The script host calls [`Session::call`] with an
//! operation name and JSON arguments: descriptors arrive as JSON with
//! object references replaced by ids, bytes as Latin-1 strings. Render and
//! compute passes are recorded by the script side and replayed here when
//! they end, so no wgpu pass outlives a call.
//!
//! Errors follow WebGPU: descriptors with values outside an enum are
//! `TypeError`s (returned as `Err`), everything wgpu validates becomes a
//! `GPUValidationError` routed to the device's innermost matching error
//! scope, or else reported as uncaptured (`take_errors`).

mod names;

use serde_json::{Value as J, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub use names::{feature_names, format, format_name};

/// Time spent creating adapters, devices, shader modules and pipelines,
/// which the script host leaves out of script time (Chrome does this
/// work in its GPU process).
pub fn setup_time() -> Duration {
    Duration::from_nanos(SETUP.load(std::sync::atomic::Ordering::Relaxed))
}
static SETUP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn timed<T>(f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let r = f();
    SETUP.fetch_add(u64::try_from(t.elapsed().as_nanos()).unwrap_or(u64::MAX), std::sync::atomic::Ordering::Relaxed);
    r
}

/// An error of a device: `validation`, `out-of-memory` or `internal`.
#[derive(Clone, Debug)]
struct GpuError {
    kind: &'static str,
    message: String,
}

struct Device {
    device: wgpu::Device,
    queue: wgpu::Queue,
    sink: Arc<Mutex<Vec<GpuError>>>,
    /// Error scopes, innermost last: filter and the first error caught.
    scopes: Vec<(&'static str, Option<GpuError>)>,
    lost: bool,
}

struct Buffer {
    buffer: wgpu::Buffer,
    device: u32,
    size: u64,
    usage: wgpu::BufferUsages,
    /// The mapped range (offset, size) and whether it's for writing.
    mapped: Option<(u64, u64, bool)>,
    destroyed: bool,
}

struct Texture {
    texture: wgpu::Texture,
    device: u32,
}

struct Encoder {
    encoder: Option<wgpu::CommandEncoder>,
    device: u32,
    /// A pass failed validation: `finish` gives an invalid command buffer.
    invalid: Option<String>,
}

enum Obj {
    Adapter(wgpu::Adapter),
    Device(Device),
    Buffer(Buffer),
    Texture(Texture),
    View(wgpu::TextureView),
    Sampler(wgpu::Sampler),
    Shader(wgpu::ShaderModule),
    BindGroupLayout(wgpu::BindGroupLayout),
    PipelineLayout(wgpu::PipelineLayout),
    BindGroup(wgpu::BindGroup),
    RenderPipeline(wgpu::RenderPipeline),
    ComputePipeline(wgpu::ComputePipeline),
    Encoder(Encoder),
    CommandBuffer(Option<wgpu::CommandBuffer>),
    QuerySet(wgpu::QuerySet),
}

/// A configured `GPUCanvasContext`.
struct CanvasCfg {
    device: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
    opaque: bool,
    view_formats: Vec<wgpu::TextureFormat>,
    /// The current texture, until it's presented.
    current: Option<u32>,
}

/// One page's WebGPU objects.
#[derive(Default)]
pub struct Session {
    instance: Option<wgpu::Instance>,
    objs: HashMap<u32, Obj>,
    next: u32,
    canvases: HashMap<usize, CanvasCfg>,
    /// Uncaptured errors: device id, kind, message.
    uncaptured: Vec<(u32, &'static str, String)>,
}

type R = Result<J, String>;

fn type_error(msg: impl std::fmt::Display) -> String {
    format!("TypeError: {msg}")
}

fn enum_error(prop: &str, dict: &str, v: &str, ty: &str) -> String {
    type_error(format!("Failed to read the '{prop}' property from '{dict}': The provided value '{v}' is not a valid enum value of type {ty}."))
}

/// Latin-1 text (the script side's byte strings) to bytes.
pub fn bytes_of(s: &str) -> Vec<u8> {
    s.chars().map(|c| c as u32 as u8).collect()
}

/// Bytes to Latin-1 text.
pub fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| char::from(c)).collect()
}

fn n(v: &J, k: &str, d: f64) -> f64 {
    v.get(k).and_then(J::as_f64).unwrap_or(d)
}
fn u(v: &J, k: &str, d: u32) -> u32 {
    v.get(k).and_then(J::as_f64).map_or(d, |x| x as u32)
}
fn u64_(v: &J, k: &str, d: u64) -> u64 {
    v.get(k).and_then(J::as_f64).map_or(d, |x| x as u64)
}
fn s<'a>(v: &'a J, k: &str) -> Option<&'a str> {
    v.get(k).and_then(J::as_str)
}
fn b(v: &J, k: &str, d: bool) -> bool {
    v.get(k).and_then(J::as_bool).unwrap_or(d)
}
fn id(v: &J) -> u32 {
    v.as_f64().map_or(0, |x| x as u32)
}
fn arg(a: &[J], i: usize) -> &J {
    a.get(i).unwrap_or(&J::Null)
}
fn label(v: &J) -> Option<&str> {
    s(v, "label").filter(|l| !l.is_empty())
}

/// An enum member of a descriptor, its default when absent.
fn en<T: Copy>(v: &J, prop: &str, dict: &str, ty: &str, d: T, f: impl Fn(&str) -> Option<T>) -> Result<T, String> {
    match v.get(prop) {
        None | Some(J::Null) => Ok(d),
        Some(x) => {
            let t = x.as_str().map_or_else(|| x.to_string(), str::to_owned);
            f(&t).ok_or_else(|| enum_error(prop, dict, &t, ty))
        }
    }
}

fn compare(s: &str) -> Option<wgpu::CompareFunction> {
    use wgpu::CompareFunction as C;
    Some(match s {
        "never" => C::Never,
        "less" => C::Less,
        "equal" => C::Equal,
        "less-equal" => C::LessEqual,
        "greater" => C::Greater,
        "not-equal" => C::NotEqual,
        "greater-equal" => C::GreaterEqual,
        "always" => C::Always,
        _ => return None,
    })
}

fn extent(v: &J) -> wgpu::Extent3d {
    // The script side normalises GPUExtent3D to [w, h, d].
    let a = |i: usize, d: u32| v.get(i).and_then(J::as_f64).map_or(d, |x| x as u32);
    wgpu::Extent3d { width: a(0, 1), height: a(1, 1), depth_or_array_layers: a(2, 1) }
}

fn origin(v: Option<&J>) -> wgpu::Origin3d {
    let a = |i: usize| v.and_then(|v| v.get(i)).and_then(J::as_f64).map_or(0, |x| x as u32);
    wgpu::Origin3d { x: a(0), y: a(1), z: a(2) }
}

fn aspect(v: &J, dict: &str) -> Result<wgpu::TextureAspect, String> {
    en(v, "aspect", dict, "GPUTextureAspect", wgpu::TextureAspect::All, |s| match s {
        "all" => Some(wgpu::TextureAspect::All),
        "stencil-only" => Some(wgpu::TextureAspect::StencilOnly),
        "depth-only" => Some(wgpu::TextureAspect::DepthOnly),
        _ => None,
    })
}

fn view_dimension(s: &str) -> Option<wgpu::TextureViewDimension> {
    use wgpu::TextureViewDimension as D;
    Some(match s {
        "1d" => D::D1,
        "2d" => D::D2,
        "2d-array" => D::D2Array,
        "cube" => D::Cube,
        "cube-array" => D::CubeArray,
        "3d" => D::D3,
        _ => return None,
    })
}

fn kind_of(e: &wgpu::Error) -> GpuError {
    match e {
        wgpu::Error::OutOfMemory { .. } => GpuError { kind: "out-of-memory", message: "Out of memory".into() },
        wgpu::Error::Validation { description, .. } => GpuError { kind: "validation", message: description.clone() },
        wgpu::Error::Internal { description, .. } => GpuError { kind: "internal", message: description.clone() },
    }
}

impl Session {
    /// A new, empty session.
    pub fn new() -> Self {
        Self { next: 1, ..Self::default() }
    }

    fn add(&mut self, o: Obj) -> u32 {
        let id = self.next.max(1);
        self.next = id + 1;
        self.objs.insert(id, o);
        id
    }

    fn device(&self, id: u32) -> Result<&Device, String> {
        match self.objs.get(&id) {
            Some(Obj::Device(d)) => Ok(d),
            _ => Err(type_error("not a GPUDevice")),
        }
    }

    /// Records an error of our own (where wgpu would panic) on a device.
    fn fail(&self, dev: u32, message: impl Into<String>) {
        if let Ok(d) = self.device(dev) {
            d.sink.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(GpuError { kind: "validation", message: message.into() });
        }
    }

    /// Hands each device's new errors to its innermost matching scope, or
    /// keeps them as uncaptured.
    fn route(&mut self) {
        for (&did, o) in &mut self.objs {
            let Obj::Device(d) = o else { continue };
            let errs: Vec<GpuError> = std::mem::take(&mut *d.sink.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
            for e in errs {
                match d.scopes.iter_mut().rev().find(|(f, _)| *f == e.kind) {
                    Some((_, slot)) => {
                        if slot.is_none() {
                            *slot = Some(e);
                        }
                    }
                    None if !d.lost => self.uncaptured.push((did, e.kind, e.message)),
                    None => {}
                }
            }
        }
    }

    /// Uncaptured errors since the last call: `[device, kind, message]`.
    pub fn take_errors(&mut self) -> Vec<(u32, &'static str, String)> {
        self.route();
        std::mem::take(&mut self.uncaptured)
    }

    /// Whether a canvas has a frame to present.
    pub fn has_frames(&self) -> bool {
        self.canvases.values().any(|c| c.current.is_some())
    }

    /// Canvases with a frame to present.
    pub fn frames(&self) -> Vec<usize> {
        self.canvases.iter().filter(|(_, c)| c.current.is_some()).map(|(n, _)| *n).collect()
    }

    /// Presents a canvas's current texture: its pixels as premultiplied
    /// RGBA, top row first. The texture is destroyed (WebGPU §21.2.5).
    pub fn present(&mut self, node: usize) -> Option<(u32, u32, Vec<u8>)> {
        let cfg = self.canvases.get_mut(&node)?;
        let tid = cfg.current.take()?;
        let opaque = cfg.opaque;
        let Some(Obj::Texture(t)) = self.objs.remove(&tid) else { return None };
        let Ok(d) = self.device(t.device) else { return None };
        let (w, h) = (t.texture.width(), t.texture.height());
        let px = read_texture(&d.device, &d.queue, &t.texture, w, h, opaque);
        t.texture.destroy();
        px.map(|p| (w, h, p))
    }

    /// Runs an operation (see the module docs). `Err` holds a script
    /// exception as "Name: message".
    pub fn call(&mut self, op: &str, a: &[J]) -> R {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.dispatch(op, a)));
        self.route();
        match r {
            Ok(r) => r,
            Err(p) => {
                let msg = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_owned())).unwrap_or_default();
                Err(format!("OperationError: {msg}"))
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn dispatch(&mut self, op: &str, a: &[J]) -> R {
        match op {
            "requestAdapter" => self.request_adapter(arg(a, 0)),
            "requestDevice" => self.request_device(id(arg(a, 0)), arg(a, 1)),
            // The script's wrapper was collected: forget the id. wgpu keeps
            // the object alive while bind groups and commands use it.
            "drop" => {
                self.objs.remove(&id(arg(a, 0)));
                Ok(J::Null)
            }
            "takeErrors" => {
                let errs = self.take_errors();
                Ok(J::Array(errs.into_iter().map(|(d, k, m)| json!([d, k, m])).collect()))
            }
            "deviceDestroy" => {
                if let Some(Obj::Device(d)) = self.objs.get_mut(&id(arg(a, 0))) {
                    d.lost = true;
                    d.device.destroy();
                }
                Ok(J::Null)
            }
            "pushErrorScope" => {
                let filter = match arg(a, 1).as_str() {
                    Some("validation") => "validation",
                    Some("out-of-memory") => "out-of-memory",
                    Some("internal") => "internal",
                    Some(v) => return Err(type_error(format!("The provided value '{v}' is not a valid enum value of type GPUErrorFilter."))),
                    None => return Err(type_error("1 argument required, but only 0 present.")),
                };
                if let Some(Obj::Device(d)) = self.objs.get_mut(&id(arg(a, 0))) {
                    d.scopes.push((filter, None));
                }
                Ok(J::Null)
            }
            "popErrorScope" => {
                self.route();
                let Some(Obj::Device(d)) = self.objs.get_mut(&id(arg(a, 0))) else { return Ok(J::Null) };
                if d.lost {
                    return Ok(J::Null);
                }
                match d.scopes.pop() {
                    None => Err("OperationError: No error scopes to pop.".into()),
                    Some((_, None)) => Ok(J::Null),
                    Some((_, Some(e))) => Ok(json!([e.kind, e.message])),
                }
            }
            "createBuffer" => self.create_buffer(id(arg(a, 0)), arg(a, 1)),
            "bufferMap" => self.buffer_map(id(arg(a, 0)), u(&json!({"m": arg(a, 1)}), "m", 0), arg(a, 2).as_f64().unwrap_or(0.0) as u64, arg(a, 3).as_f64().map(|x| x as u64)),
            "bufferRange" => {
                let (bid, off, size) = (id(arg(a, 0)), arg(a, 1).as_f64().unwrap_or(0.0) as u64, arg(a, 2).as_f64().unwrap_or(0.0) as u64);
                let Some(Obj::Buffer(b)) = self.objs.get(&bid) else { return Ok(J::Null) };
                let Some((mo, ms, _)) = b.mapped else { return Err("OperationError: The buffer is not mapped.".into()) };
                if off < mo || off + size > mo + ms || off % 8 != 0 || size % 4 != 0 {
                    return Err("OperationError: getMappedRange failed: the range is not within the mapped range.".into());
                }
                if size == 0 {
                    return Ok(J::String(String::new()));
                }
                let view = b.buffer.slice(off..off + size).get_mapped_range();
                Ok(J::String(latin1(&view)))
            }
            "bufferUnmap" => {
                let bid = id(arg(a, 0));
                let Some(Obj::Buffer(b)) = self.objs.get_mut(&bid) else { return Ok(J::Null) };
                let Some((_, _, write)) = b.mapped.take() else { return Ok(J::Null) };
                if write {
                    for w in arg(a, 1).as_array().map_or(&[][..], Vec::as_slice) {
                        let (off, data) = (w.get(0).and_then(J::as_f64).unwrap_or(0.0) as u64, bytes_of(w.get(1).and_then(J::as_str).unwrap_or("")));
                        if !data.is_empty() && off + data.len() as u64 <= b.size {
                            b.buffer.slice(off..off + data.len() as u64).get_mapped_range_mut().copy_from_slice(&data);
                        }
                    }
                }
                if !b.destroyed {
                    b.buffer.unmap();
                }
                Ok(J::Null)
            }
            "bufferDestroy" => {
                if let Some(Obj::Buffer(b)) = self.objs.get_mut(&id(arg(a, 0))) {
                    b.mapped = None;
                    b.destroyed = true;
                    b.buffer.destroy();
                }
                Ok(J::Null)
            }
            "createTexture" => self.create_texture(id(arg(a, 0)), arg(a, 1)),
            "textureDestroy" => {
                if let Some(Obj::Texture(t)) = self.objs.get(&id(arg(a, 0))) {
                    t.texture.destroy();
                }
                Ok(J::Null)
            }
            "createView" => self.create_view(id(arg(a, 0)), arg(a, 1)),
            "createSampler" => self.create_sampler(id(arg(a, 0)), arg(a, 1)),
            "createShaderModule" => self.create_shader(id(arg(a, 0)), arg(a, 1)),
            "createBindGroupLayout" => self.create_bgl(id(arg(a, 0)), arg(a, 1)),
            "createPipelineLayout" => {
                let d = self.device(id(arg(a, 0)))?;
                let desc = arg(a, 1);
                let mut layouts = Vec::new();
                for l in desc.get("bindGroupLayouts").and_then(J::as_array).map_or(&[][..], Vec::as_slice) {
                    match self.objs.get(&id(l)) {
                        Some(Obj::BindGroupLayout(x)) => layouts.push(Some(x)),
                        _ => layouts.push(None),
                    }
                }
                let device = d.device.clone();
                let layouts: Vec<&wgpu::BindGroupLayout> = layouts.into_iter().flatten().collect();
                let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: label(desc), bind_group_layouts: &layouts, immediate_size: 0 });
                Ok(self.add(Obj::PipelineLayout(pl)).into())
            }
            "createBindGroup" => self.create_bind_group(id(arg(a, 0)), arg(a, 1)),
            "createRenderPipeline" => self.create_render_pipeline(id(arg(a, 0)), arg(a, 1), b(&json!({"x": arg(a, 2)}), "x", false)),
            "createComputePipeline" => self.create_compute_pipeline(id(arg(a, 0)), arg(a, 1), b(&json!({"x": arg(a, 2)}), "x", false)),
            "getBindGroupLayout" => {
                let i = u(&json!({"i": arg(a, 1)}), "i", 0);
                let l = match self.objs.get(&id(arg(a, 0))) {
                    Some(Obj::RenderPipeline(p)) if i < 4 => p.get_bind_group_layout(i),
                    Some(Obj::ComputePipeline(p)) if i < 4 => p.get_bind_group_layout(i),
                    _ => return Err("OperationError: Invalid group index.".into()),
                };
                Ok(self.add(Obj::BindGroupLayout(l)).into())
            }
            "createCommandEncoder" => {
                let did = id(arg(a, 0));
                let d = self.device(did)?;
                let e = d.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: label(arg(a, 1)) });
                Ok(self.add(Obj::Encoder(Encoder { encoder: Some(e), device: did, invalid: None })).into())
            }
            "copyBufferToBuffer" => {
                let (src, so, dst, dof, size) = (id(arg(a, 1)), arg(a, 2).as_f64().unwrap_or(0.0) as u64, id(arg(a, 3)), arg(a, 4).as_f64().unwrap_or(0.0) as u64, arg(a, 5).as_f64().map(|x| x as u64));
                let (Some(sb), Some(db)) = (self.buffer(src), self.buffer(dst)) else { return self.encoder_fail(id(arg(a, 0)), "Invalid buffer.") };
                let size = size.unwrap_or_else(|| sb.size().saturating_sub(so));
                self.with_encoder(id(arg(a, 0)), |e| e.copy_buffer_to_buffer(&sb, so, &db, dof, size));
                Ok(J::Null)
            }
            "clearBuffer" => {
                let (bid, off) = (id(arg(a, 1)), arg(a, 2).as_f64().unwrap_or(0.0) as u64);
                let size = arg(a, 3).as_f64().map(|x| x as u64);
                let Some(buf) = self.buffer(bid) else { return self.encoder_fail(id(arg(a, 0)), "Invalid buffer.") };
                self.with_encoder(id(arg(a, 0)), |e| e.clear_buffer(&buf, off, size));
                Ok(J::Null)
            }
            "copyBufferToTexture" | "copyTextureToBuffer" | "copyTextureToTexture" => self.copy(op, id(arg(a, 0)), arg(a, 1), arg(a, 2), arg(a, 3)),
            "renderPass" => self.render_pass(id(arg(a, 0)), arg(a, 1), arg(a, 2)),
            "computePass" => self.compute_pass(id(arg(a, 0)), arg(a, 1), arg(a, 2)),
            "resolveQuerySet" => {
                let (qs, first, count, dst, off) = (id(arg(a, 1)), u(&json!({"x": arg(a, 2)}), "x", 0), u(&json!({"x": arg(a, 3)}), "x", 0), id(arg(a, 4)), arg(a, 5).as_f64().unwrap_or(0.0) as u64);
                let q = match self.objs.get(&qs) {
                    Some(Obj::QuerySet(q)) => q.clone(),
                    _ => return self.encoder_fail(id(arg(a, 0)), "Invalid query set."),
                };
                let Some(buf) = self.buffer(dst) else { return self.encoder_fail(id(arg(a, 0)), "Invalid buffer.") };
                self.with_encoder(id(arg(a, 0)), |e| e.resolve_query_set(&q, first..first + count, &buf, off));
                Ok(J::Null)
            }
            "pushDebugGroup" | "popDebugGroup" | "insertDebugMarker" => {
                let l = arg(a, 1).as_str().unwrap_or("").to_owned();
                self.with_encoder(id(arg(a, 0)), |e| match op {
                    "pushDebugGroup" => e.push_debug_group(&l),
                    "popDebugGroup" => e.pop_debug_group(),
                    _ => e.insert_debug_marker(&l),
                });
                Ok(J::Null)
            }
            "finish" => {
                let eid = id(arg(a, 0));
                let Some(Obj::Encoder(e)) = self.objs.get_mut(&eid) else { return Ok(J::Null) };
                let did = e.device;
                let invalid = e.invalid.take();
                let cb = e.encoder.take().map(wgpu::CommandEncoder::finish);
                if let Some(m) = &invalid {
                    self.fail(did, m.clone());
                }
                let cb = if invalid.is_some() { None } else { cb };
                if cb.is_none() && invalid.is_none() {
                    self.fail(did, "The command encoder has already finished.");
                }
                Ok(self.add(Obj::CommandBuffer(cb)).into())
            }
            "submit" => {
                let did = id(arg(a, 0));
                let mut cbs = Vec::new();
                let mut bad = false;
                for c in arg(a, 1).as_array().map_or(&[][..], Vec::as_slice) {
                    match self.objs.get_mut(&id(c)) {
                        Some(Obj::CommandBuffer(cb)) => match cb.take() {
                            Some(cb) => cbs.push(cb),
                            None => bad = true,
                        },
                        _ => bad = true,
                    }
                }
                // Buffers still mapped can't be used.
                if bad {
                    self.fail(did, "Submitted an invalid or already submitted command buffer.");
                    return Ok(J::Null);
                }
                let d = self.device(did)?;
                d.queue.submit(cbs);
                Ok(J::Null)
            }
            "writeBuffer" => {
                let bid = id(arg(a, 0));
                let off = arg(a, 1).as_f64().unwrap_or(0.0) as u64;
                let data = bytes_of(arg(a, 2).as_str().unwrap_or(""));
                let Some(Obj::Buffer(bo)) = self.objs.get(&bid) else { return Ok(J::Null) };
                let (did, size) = (bo.device, bo.size);
                if !off.is_multiple_of(4) || !data.len().is_multiple_of(4) || off + data.len() as u64 > size {
                    self.fail(did, format!("writeBuffer: offset {off} and size {} are not aligned to 4 or exceed the buffer's size {size}.", data.len()));
                    return Ok(J::Null);
                }
                let buf = bo.buffer.clone();
                let d = self.device(did)?;
                d.queue.write_buffer(&buf, off, &data);
                Ok(J::Null)
            }
            "writeTexture" => {
                let dest = arg(a, 0);
                let data = bytes_of(arg(a, 1).as_str().unwrap_or(""));
                let layout = arg(a, 2);
                let size = extent(arg(a, 3));
                let Some(Obj::Texture(t)) = self.objs.get(&id(dest.get("texture").unwrap_or(&J::Null))) else { return Ok(J::Null) };
                let (tex, did) = (t.texture.clone(), t.device);
                let asp = aspect(dest, "GPUTexelCopyTextureInfo")?;
                let d = self.device(did)?;
                d.queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: u(dest, "mipLevel", 0), origin: origin(dest.get("origin")), aspect: asp },
                    &data,
                    wgpu::TexelCopyBufferLayout { offset: u64_(layout, "offset", 0), bytes_per_row: layout.get("bytesPerRow").and_then(J::as_f64).map(|x| x as u32), rows_per_image: layout.get("rowsPerImage").and_then(J::as_f64).map(|x| x as u32) },
                    size,
                );
                Ok(J::Null)
            }
            "onSubmittedWorkDone" => {
                let d = self.device(id(arg(a, 0)))?;
                let _ = d.device.poll(wgpu::PollType::wait_indefinitely());
                Ok(J::Null)
            }
            "createQuerySet" => {
                let d = self.device(id(arg(a, 0)))?;
                let desc = arg(a, 1);
                let ty = match s(desc, "type") {
                    Some("occlusion") => wgpu::QueryType::Occlusion,
                    Some("timestamp") => wgpu::QueryType::Timestamp,
                    Some(v) => return Err(enum_error("type", "GPUQuerySetDescriptor", v, "GPUQueryType")),
                    None => return Err(type_error("Failed to read the 'type' property from 'GPUQuerySetDescriptor': Required member is undefined.")),
                };
                let q = d.device.create_query_set(&wgpu::QuerySetDescriptor { label: label(desc), ty, count: u(desc, "count", 0) });
                Ok(self.add(Obj::QuerySet(q)).into())
            }
            "configure" => self.configure(arg(a, 0).as_f64().unwrap_or(0.0) as usize, arg(a, 1)),
            "unconfigure" => {
                let node = arg(a, 0).as_f64().unwrap_or(0.0) as usize;
                if let Some(c) = self.canvases.remove(&node)
                    && let Some(Obj::Texture(t)) = c.current.and_then(|t| self.objs.remove(&t))
                {
                    t.texture.destroy();
                }
                Ok(J::Null)
            }
            "currentTexture" => {
                let node = arg(a, 0).as_f64().unwrap_or(0.0) as usize;
                let (w, h) = (u(&json!({"x": arg(a, 1)}), "x", 300).max(1), u(&json!({"x": arg(a, 2)}), "x", 150).max(1));
                let Some(c) = self.canvases.get(&node) else { return Err("InvalidStateError: The context is not configured.".into()) };
                if let Some(t) = c.current {
                    return Ok(t.into());
                }
                let (did, format, usage, vf) = (c.device, c.format, c.usage, c.view_formats.clone());
                let d = self.device(did)?;
                let texture = d.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("canvas"),
                    size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: usage | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &vf,
                });
                let tid = self.add(Obj::Texture(Texture { texture, device: did }));
                if let Some(c) = self.canvases.get_mut(&node) {
                    c.current = Some(tid);
                }
                Ok(tid.into())
            }
            "writeTextureRgba" => self.write_rgba(arg(a, 0), arg(a, 1), arg(a, 2), arg(a, 3), arg(a, 4)),
            _ => Err(type_error(format!("unknown WebGPU operation {op}"))),
        }
    }

    fn buffer(&self, id: u32) -> Option<wgpu::Buffer> {
        match self.objs.get(&id) {
            Some(Obj::Buffer(b)) => Some(b.buffer.clone()),
            _ => None,
        }
    }

    fn with_encoder(&mut self, eid: u32, f: impl FnOnce(&mut wgpu::CommandEncoder)) {
        if let Some(Obj::Encoder(e)) = self.objs.get_mut(&eid)
            && let Some(enc) = e.encoder.as_mut()
        {
            f(enc);
        }
    }

    fn encoder_fail(&mut self, eid: u32, m: &str) -> R {
        if let Some(Obj::Encoder(e)) = self.objs.get_mut(&eid) {
            e.invalid.get_or_insert_with(|| m.to_owned());
        }
        Ok(J::Null)
    }

    fn request_adapter(&mut self, opts: &J) -> R {
        let instance = self.instance.get_or_insert_with(|| timed(|| wgpu::Instance::new(&wgpu::InstanceDescriptor::from_env_or_default()))).clone();
        let power = match s(opts, "powerPreference") {
            Some("low-power") => wgpu::PowerPreference::LowPower,
            _ => wgpu::PowerPreference::HighPerformance,
        };
        let Ok(adapter) = timed(|| pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: power, ..Default::default() }))) else {
            return Ok(J::Null);
        };
        let info = adapter.get_info();
        let limits = names::exposed_limits(&adapter.limits());
        let lim: serde_json::Map<String, J> = names::LIMITS.iter().filter_map(|k| names::limit(&limits, k).map(|v| ((*k).to_owned(), json!(v)))).collect();
        // Apple GPUs run 32-wide SIMD groups, as Chrome reports; wgpu gives
        // Metal's allowed range.
        let (sub_min, sub_max) = if info.backend == wgpu::Backend::Metal { (32, 32) } else { (info.subgroup_min_size, info.subgroup_max_size) };
        let vendor = match info.vendor {
            // Metal reports no PCI vendor id.
            0x106b => "apple",
            0 if info.backend == wgpu::Backend::Metal => "apple",
            0x10de => "nvidia",
            0x1002 => "amd",
            0x8086 => "intel",
            0x13b5 => "arm",
            0x5143 => "qualcomm",
            _ => "",
        };
        let architecture = match info.backend {
            wgpu::Backend::Metal => "metal-3",
            _ => "",
        };
        let id = self.add(Obj::Adapter(adapter.clone()));
        Ok(json!({
            "id": id,
            "features": names::feature_names(adapter.features()),
            "limits": lim,
            "info": {"vendor": vendor, "architecture": architecture, "device": "", "description": "", "subgroupMinSize": sub_min, "subgroupMaxSize": sub_max, "isFallbackAdapter": false},
        }))
    }

    fn request_device(&mut self, aid: u32, desc: &J) -> R {
        let Some(Obj::Adapter(adapter)) = self.objs.get(&aid) else { return Err("OperationError: The adapter is invalid.".into()) };
        let adapter = adapter.clone();
        let mut features = wgpu::Features::empty();
        for f in desc.get("requiredFeatures").and_then(J::as_array).map_or(&[][..], Vec::as_slice) {
            let name = f.as_str().unwrap_or("");
            if !names::FEATURE_NAMES.contains(&name) {
                return Err(type_error(format!("Failed to execute 'requestDevice' on 'GPUAdapter': Failed to read the 'requiredFeatures' property from 'GPUDeviceDescriptor': The provided value '{name}' is not a valid enum value of type GPUFeatureName.")));
            }
            if name == "core-features-and-limits" {
                continue;
            }
            match names::FEATURES.iter().find(|(n, _)| *n == name) {
                Some((_, x)) if adapter.features().contains(*x) => features |= *x,
                _ => return Err(type_error(format!("Failed to execute 'requestDevice' on 'GPUAdapter': Unsupported feature: {name}"))),
            }
        }
        let adapter_limits = names::exposed_limits(&adapter.limits());
        let mut limits = names::default_limits(&adapter_limits);
        if let Some(req) = desc.get("requiredLimits").and_then(J::as_object) {
            for (k, v) in req {
                let Some(v) = v.as_f64() else { continue };
                let Some(max) = names::limit(&adapter_limits, k) else {
                    return Err(format!("OperationError: The limit \"{k}\" is not recognized."));
                };
                let better_low = k.starts_with("min");
                if (better_low && v < max) || (!better_low && v > max) {
                    return Err(format!("OperationError: Requested limit {k} ({v}) is better than the adapter's ({max})."));
                }
                if !better_low && names::limit(&limits, k).is_some_and(|d| v < d) {
                    continue;
                }
                names::set_limit(&mut limits, k, v);
            }
        }
        let r = timed(|| {
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: label(desc),
                required_features: features,
                required_limits: limits.clone(),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::Performance,
                trace: wgpu::Trace::Off,
            }))
        });
        let (device, queue) = r.map_err(|e| format!("OperationError: {e}"))?;
        let sink: Arc<Mutex<Vec<GpuError>>> = Arc::default();
        let s2 = Arc::clone(&sink);
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| s2.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(kind_of(&e))));
        let lim: serde_json::Map<String, J> = names::LIMITS.iter().filter_map(|k| names::limit(&limits, k).map(|v| ((*k).to_owned(), json!(v)))).collect();
        let feats = names::feature_names(device.features());
        let id = self.add(Obj::Device(Device { device, queue, sink, scopes: Vec::new(), lost: false }));
        Ok(json!({"id": id, "features": feats, "limits": lim}))
    }

    fn create_buffer(&mut self, did: u32, desc: &J) -> R {
        let size = u64_(desc, "size", 0);
        let usage = wgpu::BufferUsages::from_bits_truncate(u(desc, "usage", 0));
        let mapped = b(desc, "mappedAtCreation", false);
        if mapped && !size.is_multiple_of(4) {
            return Err(format!("RangeError: Failed to execute 'createBuffer' on 'GPUDevice': createBuffer failed, size ({size}) is too large for the implementation when mappedAtCreation == true"));
        }
        let d = self.device(did)?;
        let buffer = d.device.create_buffer(&wgpu::BufferDescriptor { label: label(desc), size, usage, mapped_at_creation: mapped });
        let id = self.add(Obj::Buffer(Buffer { buffer, device: did, size, usage, mapped: mapped.then_some((0, size, true)), destroyed: false }));
        Ok(id.into())
    }

    fn buffer_map(&mut self, bid: u32, mode: u32, off: u64, size: Option<u64>) -> R {
        let Some(Obj::Buffer(bo)) = self.objs.get(&bid) else { return Err("OperationError: Invalid buffer.".into()) };
        let size = size.unwrap_or_else(|| bo.size.saturating_sub(off));
        let (did, buffer) = (bo.device, bo.buffer.clone());
        let write = mode & 2 != 0;
        let read = mode & 1 != 0;
        let ok_usage = (read && bo.usage.contains(wgpu::BufferUsages::MAP_READ)) || (write && bo.usage.contains(wgpu::BufferUsages::MAP_WRITE));
        if bo.destroyed || bo.mapped.is_some() || read == write || !ok_usage || !off.is_multiple_of(8) || !size.is_multiple_of(4) || off + size > bo.size {
            let why = if bo.mapped.is_some() { "The buffer is already mapped." } else if bo.destroyed { "The buffer is destroyed." } else { "mapAsync: invalid mode, usage or range." };
            self.fail(did, why);
            return Err(format!("OperationError: {why}"));
        }
        let done: Arc<Mutex<Option<bool>>> = Arc::default();
        let d2 = Arc::clone(&done);
        let m = if write { wgpu::MapMode::Write } else { wgpu::MapMode::Read };
        if size > 0 {
            buffer.slice(off..off + size).map_async(m, move |r| *d2.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(r.is_ok()));
            let d = self.device(did)?;
            let _ = d.device.poll(wgpu::PollType::wait_indefinitely());
            if *done.lock().unwrap_or_else(std::sync::PoisonError::into_inner) != Some(true) {
                return Err("OperationError: Failed to map the buffer.".into());
            }
        }
        if let Some(Obj::Buffer(bo)) = self.objs.get_mut(&bid) {
            bo.mapped = Some((off, size, write));
        }
        Ok(J::Null)
    }

    fn create_texture(&mut self, did: u32, desc: &J) -> R {
        const D: &str = "GPUTextureDescriptor";
        let Some(fs) = s(desc, "format") else { return Err(type_error(format!("Failed to read the 'format' property from '{D}': Required member is undefined."))) };
        let fmt = names::format(fs).ok_or_else(|| enum_error("format", D, fs, "GPUTextureFormat"))?;
        let dim = en(desc, "dimension", D, "GPUTextureDimension", wgpu::TextureDimension::D2, |s| match s {
            "1d" => Some(wgpu::TextureDimension::D1),
            "2d" => Some(wgpu::TextureDimension::D2),
            "3d" => Some(wgpu::TextureDimension::D3),
            _ => None,
        })?;
        let mut vf = Vec::new();
        for f in desc.get("viewFormats").and_then(J::as_array).map_or(&[][..], Vec::as_slice) {
            let x = f.as_str().unwrap_or("");
            vf.push(names::format(x).ok_or_else(|| enum_error("viewFormats", D, x, "GPUTextureFormat"))?);
        }
        let d = self.device(did)?;
        let texture = d.device.create_texture(&wgpu::TextureDescriptor {
            label: label(desc),
            size: extent(desc.get("size").unwrap_or(&J::Null)),
            mip_level_count: u(desc, "mipLevelCount", 1),
            sample_count: u(desc, "sampleCount", 1),
            dimension: dim,
            format: fmt,
            usage: wgpu::TextureUsages::from_bits_truncate(u(desc, "usage", 0)),
            view_formats: &vf,
        });
        Ok(self.add(Obj::Texture(Texture { texture, device: did })).into())
    }

    fn create_view(&mut self, tid: u32, desc: &J) -> R {
        const D: &str = "GPUTextureViewDescriptor";
        let Some(Obj::Texture(t)) = self.objs.get(&tid) else { return Err("OperationError: Invalid texture.".into()) };
        let format = match s(desc, "format") {
            Some(f) => Some(names::format(f).ok_or_else(|| enum_error("format", D, f, "GPUTextureFormat"))?),
            None => None,
        };
        let dimension = match s(desc, "dimension") {
            Some(x) => Some(view_dimension(x).ok_or_else(|| enum_error("dimension", D, x, "GPUTextureViewDimension"))?),
            None => None,
        };
        let v = t.texture.create_view(&wgpu::TextureViewDescriptor {
            label: label(desc),
            format,
            dimension,
            usage: desc.get("usage").and_then(J::as_f64).filter(|x| *x > 0.0).map(|x| wgpu::TextureUsages::from_bits_truncate(x as u32)),
            aspect: aspect(desc, D)?,
            base_mip_level: u(desc, "baseMipLevel", 0),
            mip_level_count: desc.get("mipLevelCount").and_then(J::as_f64).map(|x| x as u32),
            base_array_layer: u(desc, "baseArrayLayer", 0),
            array_layer_count: desc.get("arrayLayerCount").and_then(J::as_f64).map(|x| x as u32),
        });
        Ok(self.add(Obj::View(v)).into())
    }

    fn create_sampler(&mut self, did: u32, desc: &J) -> R {
        const D: &str = "GPUSamplerDescriptor";
        let am = |k: &str| {
            en(desc, k, D, "GPUAddressMode", wgpu::AddressMode::ClampToEdge, |s| match s {
                "clamp-to-edge" => Some(wgpu::AddressMode::ClampToEdge),
                "repeat" => Some(wgpu::AddressMode::Repeat),
                "mirror-repeat" => Some(wgpu::AddressMode::MirrorRepeat),
                _ => None,
            })
        };
        let fm = |k: &str, ty: &str| {
            en(desc, k, D, ty, wgpu::FilterMode::Nearest, |s| match s {
                "nearest" => Some(wgpu::FilterMode::Nearest),
                "linear" => Some(wgpu::FilterMode::Linear),
                _ => None,
            })
        };
        let compare = match s(desc, "compare") {
            Some(c) => Some(compare(c).ok_or_else(|| enum_error("compare", D, c, "GPUCompareFunction"))?),
            None => None,
        };
        let mipmap_filter = en(desc, "mipmapFilter", D, "GPUMipmapFilterMode", wgpu::MipmapFilterMode::Nearest, |s| match s {
            "nearest" => Some(wgpu::MipmapFilterMode::Nearest),
            "linear" => Some(wgpu::MipmapFilterMode::Linear),
            _ => None,
        })?;
        let sd = wgpu::SamplerDescriptor {
            label: label(desc),
            address_mode_u: am("addressModeU")?,
            address_mode_v: am("addressModeV")?,
            address_mode_w: am("addressModeW")?,
            mag_filter: fm("magFilter", "GPUFilterMode")?,
            min_filter: fm("minFilter", "GPUFilterMode")?,
            mipmap_filter,
            lod_min_clamp: n(desc, "lodMinClamp", 0.0) as f32,
            lod_max_clamp: n(desc, "lodMaxClamp", 32.0) as f32,
            compare,
            anisotropy_clamp: u(desc, "maxAnisotropy", 1).clamp(1, 16) as u16,
            border_color: None,
        };
        let d = self.device(did)?;
        let smp = d.device.create_sampler(&sd);
        Ok(self.add(Obj::Sampler(smp)).into())
    }

    fn create_shader(&mut self, did: u32, desc: &J) -> R {
        let code = s(desc, "code").unwrap_or("").to_owned();
        let d = self.device(did)?;
        let device = d.device.clone();
        let m = timed(|| device.create_shader_module(wgpu::ShaderModuleDescriptor { label: label(desc), source: wgpu::ShaderSource::Wgsl(code.into()) }));
        let info = pollster::block_on(m.get_compilation_info());
        let msgs: Vec<J> = info
            .messages
            .iter()
            .map(|c| {
                let loc = c.location.unwrap_or(wgpu::SourceLocation { line_number: 0, line_position: 0, offset: 0, length: 0 });
                let ty = match c.message_type {
                    wgpu::CompilationMessageType::Error => "error",
                    wgpu::CompilationMessageType::Warning => "warning",
                    wgpu::CompilationMessageType::Info => "info",
                };
                json!([ty, c.message, loc.line_number, loc.line_position, loc.offset, loc.length])
            })
            .collect();
        let id = self.add(Obj::Shader(m));
        Ok(json!([id, msgs]))
    }

    fn create_bgl(&mut self, did: u32, desc: &J) -> R {
        const D: &str = "GPUBindGroupLayoutEntry";
        let mut entries = Vec::new();
        for e in desc.get("entries").and_then(J::as_array).map_or(&[][..], Vec::as_slice) {
            let ty = if let Some(bf) = e.get("buffer") {
                wgpu::BindingType::Buffer {
                    ty: en(bf, "type", "GPUBufferBindingLayout", "GPUBufferBindingType", wgpu::BufferBindingType::Uniform, |s| match s {
                        "uniform" => Some(wgpu::BufferBindingType::Uniform),
                        "storage" => Some(wgpu::BufferBindingType::Storage { read_only: false }),
                        "read-only-storage" => Some(wgpu::BufferBindingType::Storage { read_only: true }),
                        _ => None,
                    })?,
                    has_dynamic_offset: b(bf, "hasDynamicOffset", false),
                    min_binding_size: std::num::NonZeroU64::new(u64_(bf, "minBindingSize", 0)),
                }
            } else if let Some(sm) = e.get("sampler") {
                wgpu::BindingType::Sampler(en(sm, "type", "GPUSamplerBindingLayout", "GPUSamplerBindingType", wgpu::SamplerBindingType::Filtering, |s| match s {
                    "filtering" => Some(wgpu::SamplerBindingType::Filtering),
                    "non-filtering" => Some(wgpu::SamplerBindingType::NonFiltering),
                    "comparison" => Some(wgpu::SamplerBindingType::Comparison),
                    _ => None,
                })?)
            } else if let Some(t) = e.get("texture") {
                wgpu::BindingType::Texture {
                    sample_type: en(t, "sampleType", "GPUTextureBindingLayout", "GPUTextureSampleType", wgpu::TextureSampleType::Float { filterable: true }, |s| match s {
                        "float" => Some(wgpu::TextureSampleType::Float { filterable: true }),
                        "unfilterable-float" => Some(wgpu::TextureSampleType::Float { filterable: false }),
                        "depth" => Some(wgpu::TextureSampleType::Depth),
                        "sint" => Some(wgpu::TextureSampleType::Sint),
                        "uint" => Some(wgpu::TextureSampleType::Uint),
                        _ => None,
                    })?,
                    view_dimension: en(t, "viewDimension", "GPUTextureBindingLayout", "GPUTextureViewDimension", wgpu::TextureViewDimension::D2, view_dimension)?,
                    multisampled: b(t, "multisampled", false),
                }
            } else if let Some(t) = e.get("storageTexture") {
                let f = s(t, "format").unwrap_or("");
                wgpu::BindingType::StorageTexture {
                    access: en(t, "access", "GPUStorageTextureBindingLayout", "GPUStorageTextureAccess", wgpu::StorageTextureAccess::WriteOnly, |s| match s {
                        "write-only" => Some(wgpu::StorageTextureAccess::WriteOnly),
                        "read-only" => Some(wgpu::StorageTextureAccess::ReadOnly),
                        "read-write" => Some(wgpu::StorageTextureAccess::ReadWrite),
                        _ => None,
                    })?,
                    format: names::format(f).ok_or_else(|| enum_error("format", "GPUStorageTextureBindingLayout", f, "GPUTextureFormat"))?,
                    view_dimension: en(t, "viewDimension", "GPUStorageTextureBindingLayout", "GPUTextureViewDimension", wgpu::TextureViewDimension::D2, view_dimension)?,
                }
            } else {
                return Err(type_error(format!("Failed to read a '{D}': exactly one binding layout member is required.")));
            };
            entries.push(wgpu::BindGroupLayoutEntry { binding: u(e, "binding", 0), visibility: wgpu::ShaderStages::from_bits_truncate(u(e, "visibility", 0)), ty, count: None });
        }
        let d = self.device(did)?;
        let l = d.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: label(desc), entries: &entries });
        Ok(self.add(Obj::BindGroupLayout(l)).into())
    }

    fn create_bind_group(&mut self, did: u32, desc: &J) -> R {
        let Some(Obj::BindGroupLayout(layout)) = self.objs.get(&id(desc.get("layout").unwrap_or(&J::Null))) else {
            self.fail(did, "createBindGroup: invalid layout.");
            return Ok(J::Null);
        };
        enum Res {
            Buffer(wgpu::Buffer, u64, Option<u64>),
            Sampler(wgpu::Sampler),
            View(wgpu::TextureView),
        }
        let mut res = Vec::new();
        for e in desc.get("entries").and_then(J::as_array).map_or(&[][..], Vec::as_slice) {
            let r = e.get("resource").unwrap_or(&J::Null);
            let rid = id(r.get("id").unwrap_or(&J::Null));
            let x = match (s(r, "kind"), self.objs.get(&rid)) {
                (Some("buffer"), Some(Obj::Buffer(b))) => Res::Buffer(b.buffer.clone(), u64_(r, "offset", 0), r.get("size").and_then(J::as_f64).map(|x| x as u64)),
                (_, Some(Obj::Sampler(smp))) => Res::Sampler(smp.clone()),
                (_, Some(Obj::View(v))) => Res::View(v.clone()),
                (_, Some(Obj::Texture(t))) => Res::View(t.texture.create_view(&wgpu::TextureViewDescriptor::default())),
                _ => {
                    self.fail(did, "createBindGroup: invalid resource.");
                    return Ok(J::Null);
                }
            };
            res.push((u(e, "binding", 0), x));
        }
        let entries: Vec<wgpu::BindGroupEntry<'_>> = res
            .iter()
            .map(|(binding, r)| wgpu::BindGroupEntry {
                binding: *binding,
                resource: match r {
                    Res::Buffer(b, offset, size) => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: b, offset: *offset, size: size.and_then(std::num::NonZeroU64::new) }),
                    Res::Sampler(smp) => wgpu::BindingResource::Sampler(smp),
                    Res::View(v) => wgpu::BindingResource::TextureView(v),
                },
            })
            .collect();
        let d = self.device(did)?;
        let g = d.device.create_bind_group(&wgpu::BindGroupDescriptor { label: label(desc), layout, entries: &entries });
        Ok(self.add(Obj::BindGroup(g)).into())
    }

    fn layout_of(&self, desc: &J) -> Result<Option<wgpu::PipelineLayout>, String> {
        match desc.get("layout") {
            Some(J::String(a)) if a == "auto" => Ok(None),
            Some(v) => match self.objs.get(&id(v)) {
                Some(Obj::PipelineLayout(l)) => Ok(Some(l.clone())),
                _ => Err(type_error("Failed to read the 'layout' property: not a GPUPipelineLayout or \"auto\".")),
            },
            None => Err(type_error("Failed to read the 'layout' property from 'GPUPipelineDescriptorBase': Required member is undefined.")),
        }
    }

    fn module(&self, v: &J) -> Option<wgpu::ShaderModule> {
        match self.objs.get(&id(v.get("module")?)) {
            Some(Obj::Shader(m)) => Some(m.clone()),
            _ => None,
        }
    }

    /// Creates a pipeline; with `async_`, a validation error rejects
    /// (`GPUPipelineError`) instead of going to the error scopes.
    fn pipeline_done(&mut self, did: u32, async_: bool, o: Obj) -> R {
        if async_
            && let Ok(d) = self.device(did)
        {
            let mut errs = d.sink.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(i) = errs.iter().position(|e| e.kind == "validation") {
                let e = errs.remove(i);
                return Err(format!("GPUPipelineError: {}", e.message));
            }
        }
        Ok(self.add(o).into())
    }

    #[allow(clippy::too_many_lines)]
    fn create_render_pipeline(&mut self, did: u32, desc: &J, async_: bool) -> R {
        const D: &str = "GPURenderPipelineDescriptor";
        let layout = self.layout_of(desc)?;
        let vs = desc.get("vertex").unwrap_or(&J::Null);
        let Some(vmod) = self.module(vs) else { return Err(type_error("Failed to read the 'module' property from 'GPUProgrammableStage': Required member is undefined.")) };
        let mut buffers = Vec::new();
        let mut attrs: Vec<Vec<wgpu::VertexAttribute>> = Vec::new();
        for bl in vs.get("buffers").and_then(J::as_array).map_or(&[][..], Vec::as_slice) {
            let mut list = Vec::new();
            if !bl.is_null() {
                for at in bl.get("attributes").and_then(J::as_array).map_or(&[][..], Vec::as_slice) {
                    let f = s(at, "format").unwrap_or("");
                    let format = names::vertex_format(f).ok_or_else(|| enum_error("format", "GPUVertexAttribute", f, "GPUVertexFormat"))?;
                    list.push(wgpu::VertexAttribute { format, offset: u64_(at, "offset", 0), shader_location: u(at, "shaderLocation", 0) });
                }
            }
            attrs.push(list);
            let step = en(bl, "stepMode", "GPUVertexBufferLayout", "GPUVertexStepMode", wgpu::VertexStepMode::Vertex, |s| match s {
                "vertex" => Some(wgpu::VertexStepMode::Vertex),
                "instance" => Some(wgpu::VertexStepMode::Instance),
                _ => None,
            })?;
            buffers.push((u64_(bl, "arrayStride", 0), step));
        }
        let vbl: Vec<wgpu::VertexBufferLayout<'_>> = buffers.iter().zip(&attrs).map(|((stride, step), a)| wgpu::VertexBufferLayout { array_stride: *stride, step_mode: *step, attributes: a }).collect();
        let constants = |st: &J| -> Vec<(String, f64)> { st.get("constants").and_then(J::as_object).map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_f64()?))).collect()).unwrap_or_default() };
        let vconst = constants(vs);
        let vref: Vec<(&str, f64)> = vconst.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        let pr = desc.get("primitive").unwrap_or(&J::Null);
        const P: &str = "GPUPrimitiveState";
        let topology = en(pr, "topology", P, "GPUPrimitiveTopology", wgpu::PrimitiveTopology::TriangleList, |s| match s {
            "point-list" => Some(wgpu::PrimitiveTopology::PointList),
            "line-list" => Some(wgpu::PrimitiveTopology::LineList),
            "line-strip" => Some(wgpu::PrimitiveTopology::LineStrip),
            "triangle-list" => Some(wgpu::PrimitiveTopology::TriangleList),
            "triangle-strip" => Some(wgpu::PrimitiveTopology::TriangleStrip),
            _ => None,
        })?;
        let index_format = |s: &str| match s {
            "uint16" => Some(wgpu::IndexFormat::Uint16),
            "uint32" => Some(wgpu::IndexFormat::Uint32),
            _ => None,
        };
        let strip = match s(pr, "stripIndexFormat") {
            Some(x) => Some(index_format(x).ok_or_else(|| enum_error("stripIndexFormat", P, x, "GPUIndexFormat"))?),
            None => None,
        };
        let front_face = en(pr, "frontFace", P, "GPUFrontFace", wgpu::FrontFace::Ccw, |s| match s {
            "ccw" => Some(wgpu::FrontFace::Ccw),
            "cw" => Some(wgpu::FrontFace::Cw),
            _ => None,
        })?;
        let cull = en(pr, "cullMode", P, "GPUCullMode", None, |s| match s {
            "none" => Some(None),
            "front" => Some(Some(wgpu::Face::Front)),
            "back" => Some(Some(wgpu::Face::Back)),
            _ => None,
        })?;
        let depth_stencil = match desc.get("depthStencil").filter(|v| !v.is_null()) {
            None => None,
            Some(ds) => {
                const S: &str = "GPUDepthStencilState";
                let f = s(ds, "format").unwrap_or("");
                let format = names::format(f).ok_or_else(|| enum_error("format", S, f, "GPUTextureFormat"))?;
                let op = |v: &J, k: &str| {
                    en(v, k, "GPUStencilFaceState", "GPUStencilOperation", wgpu::StencilOperation::Keep, |s| match s {
                        "keep" => Some(wgpu::StencilOperation::Keep),
                        "zero" => Some(wgpu::StencilOperation::Zero),
                        "replace" => Some(wgpu::StencilOperation::Replace),
                        "invert" => Some(wgpu::StencilOperation::Invert),
                        "increment-clamp" => Some(wgpu::StencilOperation::IncrementClamp),
                        "decrement-clamp" => Some(wgpu::StencilOperation::DecrementClamp),
                        "increment-wrap" => Some(wgpu::StencilOperation::IncrementWrap),
                        "decrement-wrap" => Some(wgpu::StencilOperation::DecrementWrap),
                        _ => None,
                    })
                };
                let face = |k: &str| -> Result<wgpu::StencilFaceState, String> {
                    let v = ds.get(k).unwrap_or(&J::Null);
                    Ok(wgpu::StencilFaceState { compare: en(v, "compare", "GPUStencilFaceState", "GPUCompareFunction", wgpu::CompareFunction::Always, compare)?, fail_op: op(v, "failOp")?, depth_fail_op: op(v, "depthFailOp")?, pass_op: op(v, "passOp")? })
                };
                Some(wgpu::DepthStencilState {
                    format,
                    depth_write_enabled: b(ds, "depthWriteEnabled", false),
                    depth_compare: en(ds, "depthCompare", S, "GPUCompareFunction", wgpu::CompareFunction::Always, compare)?,
                    stencil: wgpu::StencilState { front: face("stencilFront")?, back: face("stencilBack")?, read_mask: u(ds, "stencilReadMask", 0xffff_ffff), write_mask: u(ds, "stencilWriteMask", 0xffff_ffff) },
                    bias: wgpu::DepthBiasState { constant: n(ds, "depthBias", 0.0) as i32, slope_scale: n(ds, "depthBiasSlopeScale", 0.0) as f32, clamp: n(ds, "depthBiasClamp", 0.0) as f32 },
                })
            }
        };
        let ms = desc.get("multisample").unwrap_or(&J::Null);
        let fs = desc.get("fragment").filter(|v| !v.is_null());
        let fmod = match fs {
            Some(f) => Some(self.module(f).ok_or_else(|| type_error("Failed to read the 'module' property from 'GPUProgrammableStage': Required member is undefined."))?),
            None => None,
        };
        let mut targets = Vec::new();
        if let Some(f) = fs {
            for t in f.get("targets").and_then(J::as_array).map_or(&[][..], Vec::as_slice) {
                if t.is_null() {
                    targets.push(None);
                    continue;
                }
                const T: &str = "GPUColorTargetState";
                let fstr = s(t, "format").unwrap_or("");
                let format = names::format(fstr).ok_or_else(|| enum_error("format", T, fstr, "GPUTextureFormat"))?;
                let comp = |v: &J| -> Result<wgpu::BlendComponent, String> {
                    let factor = |k: &str, d| {
                        en(v, k, "GPUBlendComponent", "GPUBlendFactor", d, |s| {
                            use wgpu::BlendFactor as B;
                            Some(match s {
                                "zero" => B::Zero,
                                "one" => B::One,
                                "src" => B::Src,
                                "one-minus-src" => B::OneMinusSrc,
                                "src-alpha" => B::SrcAlpha,
                                "one-minus-src-alpha" => B::OneMinusSrcAlpha,
                                "dst" => B::Dst,
                                "one-minus-dst" => B::OneMinusDst,
                                "dst-alpha" => B::DstAlpha,
                                "one-minus-dst-alpha" => B::OneMinusDstAlpha,
                                "src-alpha-saturated" => B::SrcAlphaSaturated,
                                "constant" => B::Constant,
                                "one-minus-constant" => B::OneMinusConstant,
                                "src1" => B::Src1,
                                "one-minus-src1" => B::OneMinusSrc1,
                                "src1-alpha" => B::Src1Alpha,
                                "one-minus-src1-alpha" => B::OneMinusSrc1Alpha,
                                _ => return None,
                            })
                        })
                    };
                    Ok(wgpu::BlendComponent {
                        src_factor: factor("srcFactor", wgpu::BlendFactor::One)?,
                        dst_factor: factor("dstFactor", wgpu::BlendFactor::Zero)?,
                        operation: en(v, "operation", "GPUBlendComponent", "GPUBlendOperation", wgpu::BlendOperation::Add, |s| {
                            use wgpu::BlendOperation as O;
                            Some(match s {
                                "add" => O::Add,
                                "subtract" => O::Subtract,
                                "reverse-subtract" => O::ReverseSubtract,
                                "min" => O::Min,
                                "max" => O::Max,
                                _ => return None,
                            })
                        })?,
                    })
                };
                let blend = match t.get("blend").filter(|v| !v.is_null()) {
                    Some(bl) => Some(wgpu::BlendState { color: comp(bl.get("color").unwrap_or(&J::Null))?, alpha: comp(bl.get("alpha").unwrap_or(&J::Null))? }),
                    None => None,
                };
                targets.push(Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::from_bits_truncate(u(t, "writeMask", 0xf)) }));
            }
        }
        let fconst = fs.map(constants).unwrap_or_default();
        let fref: Vec<(&str, f64)> = fconst.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        let fentry = fs.and_then(|f| s(f, "entryPoint")).map(str::to_owned);
        let ventry = s(vs, "entryPoint").map(str::to_owned);
        let d = self.device(did)?;
        let device = d.device.clone();
        let p = timed(|| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: label(desc),
                layout: layout.as_ref(),
                vertex: wgpu::VertexState { module: &vmod, entry_point: ventry.as_deref(), compilation_options: wgpu::PipelineCompilationOptions { constants: &vref, zero_initialize_workgroup_memory: true }, buffers: &vbl },
                primitive: wgpu::PrimitiveState { topology, strip_index_format: strip, front_face, cull_mode: cull, unclipped_depth: b(pr, "unclippedDepth", false), polygon_mode: wgpu::PolygonMode::Fill, conservative: false },
                depth_stencil,
                multisample: wgpu::MultisampleState { count: u(ms, "count", 1), mask: u64_(ms, "mask", 0xffff_ffff), alpha_to_coverage_enabled: b(ms, "alphaToCoverageEnabled", false) },
                fragment: fmod.as_ref().map(|m| wgpu::FragmentState { module: m, entry_point: fentry.as_deref(), compilation_options: wgpu::PipelineCompilationOptions { constants: &fref, zero_initialize_workgroup_memory: true }, targets: &targets }),
                multiview_mask: None,
                cache: None,
            })
        });
        let _ = D;
        self.pipeline_done(did, async_, Obj::RenderPipeline(p))
    }

    fn create_compute_pipeline(&mut self, did: u32, desc: &J, async_: bool) -> R {
        let layout = self.layout_of(desc)?;
        let cs = desc.get("compute").unwrap_or(&J::Null);
        let Some(m) = self.module(cs) else { return Err(type_error("Failed to read the 'module' property from 'GPUProgrammableStage': Required member is undefined.")) };
        let consts: Vec<(String, f64)> = cs.get("constants").and_then(J::as_object).map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_f64()?))).collect()).unwrap_or_default();
        let cref: Vec<(&str, f64)> = consts.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        let entry = s(cs, "entryPoint").map(str::to_owned);
        let d = self.device(did)?;
        let device = d.device.clone();
        let p = timed(|| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: label(desc),
                layout: layout.as_ref(),
                module: &m,
                entry_point: entry.as_deref(),
                compilation_options: wgpu::PipelineCompilationOptions { constants: &cref, zero_initialize_workgroup_memory: true },
                cache: None,
            })
        });
        self.pipeline_done(did, async_, Obj::ComputePipeline(p))
    }

    fn copy(&mut self, op: &str, eid: u32, src: &J, dst: &J, size: &J) -> R {
        let size = extent(size);
        let buf_info = |v: &J| -> Option<(wgpu::Buffer, wgpu::TexelCopyBufferLayout)> {
            let b = self.buffer(id(v.get("buffer")?))?;
            Some((b, wgpu::TexelCopyBufferLayout { offset: u64_(v, "offset", 0), bytes_per_row: v.get("bytesPerRow").and_then(J::as_f64).map(|x| x as u32), rows_per_image: v.get("rowsPerImage").and_then(J::as_f64).map(|x| x as u32) }))
        };
        let tex_info = |v: &J| -> Option<(wgpu::Texture, u32, wgpu::Origin3d, wgpu::TextureAspect)> {
            match self.objs.get(&id(v.get("texture")?)) {
                Some(Obj::Texture(t)) => Some((t.texture.clone(), u(v, "mipLevel", 0), origin(v.get("origin")), aspect(v, "GPUTexelCopyTextureInfo").ok()?)),
                _ => None,
            }
        };
        match op {
            "copyBufferToTexture" => {
                let (Some((b, l)), Some((t, mip, o, asp))) = (buf_info(src), tex_info(dst)) else { return self.encoder_fail(eid, "Invalid copy source or destination.") };
                self.with_encoder(eid, |e| e.copy_buffer_to_texture(wgpu::TexelCopyBufferInfo { buffer: &b, layout: l }, wgpu::TexelCopyTextureInfo { texture: &t, mip_level: mip, origin: o, aspect: asp }, size));
            }
            "copyTextureToBuffer" => {
                let (Some((t, mip, o, asp)), Some((b, l))) = (tex_info(src), buf_info(dst)) else { return self.encoder_fail(eid, "Invalid copy source or destination.") };
                self.with_encoder(eid, |e| e.copy_texture_to_buffer(wgpu::TexelCopyTextureInfo { texture: &t, mip_level: mip, origin: o, aspect: asp }, wgpu::TexelCopyBufferInfo { buffer: &b, layout: l }, size));
            }
            _ => {
                let (Some((t1, m1, o1, a1)), Some((t2, m2, o2, a2))) = (tex_info(src), tex_info(dst)) else { return self.encoder_fail(eid, "Invalid copy source or destination.") };
                self.with_encoder(eid, |e| {
                    e.copy_texture_to_texture(wgpu::TexelCopyTextureInfo { texture: &t1, mip_level: m1, origin: o1, aspect: a1 }, wgpu::TexelCopyTextureInfo { texture: &t2, mip_level: m2, origin: o2, aspect: a2 }, size);
                });
            }
        }
        Ok(J::Null)
    }

    fn view(&self, v: Option<&J>) -> Option<wgpu::TextureView> {
        match self.objs.get(&id(v?)) {
            Some(Obj::View(x)) => Some(x.clone()),
            Some(Obj::Texture(t)) => Some(t.texture.create_view(&wgpu::TextureViewDescriptor::default())),
            _ => None,
        }
    }

    #[allow(clippy::too_many_lines)]
    fn render_pass(&mut self, eid: u32, desc: &J, cmds: &J) -> R {
        enum C {
            Pipe(wgpu::RenderPipeline),
            Bind(u32, Option<wgpu::BindGroup>, Vec<u32>),
            Vertex(u32, wgpu::Buffer, u64, Option<u64>),
            Index(wgpu::Buffer, wgpu::IndexFormat, u64, Option<u64>),
            Draw(u32, u32, u32, u32),
            DrawIndexed(u32, u32, u32, i32, u32),
            Indirect(wgpu::Buffer, u64, bool),
            Viewport(f32, f32, f32, f32, f32, f32),
            Scissor(u32, u32, u32, u32),
            Blend(wgpu::Color),
            Stencil(u32),
            BeginOcclusion(u32),
            EndOcclusion,
            Push(String),
            Pop,
            Marker(String),
        }
        let mut list = Vec::new();
        let num = |c: &J, i: usize, d: f64| c.get(i).and_then(J::as_f64).unwrap_or(d);
        let mut bad: Option<String> = None;
        // Whether a pipeline is set: executeBundles clears the pass's state
        // (WebGPU §17.2.4), which webgpu.js marks with resetState.
        let mut piped = false;
        for c in cmds.as_array().map_or(&[][..], Vec::as_slice) {
            let name = c.get(0).and_then(J::as_str).unwrap_or("");
            if name == "resetState" {
                piped = false;
                continue;
            }
            if name.starts_with("draw") && !piped {
                bad.get_or_insert_with(|| format!("{name}: no pipeline is set."));
                continue;
            }
            let x = match name {
                "setPipeline" => match self.objs.get(&id(c.get(1).unwrap_or(&J::Null))) {
                    Some(Obj::RenderPipeline(p)) => {
                        piped = true;
                        C::Pipe(p.clone())
                    }
                    _ => {
                        bad.get_or_insert_with(|| "setPipeline: invalid pipeline.".into());
                        continue;
                    }
                },
                "setBindGroup" => {
                    let g = match self.objs.get(&id(c.get(2).unwrap_or(&J::Null))) {
                        Some(Obj::BindGroup(g)) => Some(g.clone()),
                        _ => None,
                    };
                    let offs = c.get(3).and_then(J::as_array).map(|a| a.iter().map(id).collect()).unwrap_or_default();
                    C::Bind(num(c, 1, 0.0) as u32, g, offs)
                }
                "setVertexBuffer" => match self.objs.get(&id(c.get(2).unwrap_or(&J::Null))) {
                    Some(Obj::Buffer(b)) => {
                        let off = num(c, 3, 0.0) as u64;
                        let size = c.get(4).and_then(J::as_f64).map(|x| x as u64);
                        if off + size.unwrap_or(0) > b.size {
                            bad.get_or_insert_with(|| format!("setVertexBuffer: offset {off} and size exceed the buffer's size {}.", b.size));
                            continue;
                        }
                        C::Vertex(num(c, 1, 0.0) as u32, b.buffer.clone(), off, size)
                    }
                    _ => continue,
                },
                "setIndexBuffer" => match self.objs.get(&id(c.get(1).unwrap_or(&J::Null))) {
                    Some(Obj::Buffer(b)) => {
                        let f = if c.get(2).and_then(J::as_str) == Some("uint16") { wgpu::IndexFormat::Uint16 } else { wgpu::IndexFormat::Uint32 };
                        let off = num(c, 3, 0.0) as u64;
                        let size = c.get(4).and_then(J::as_f64).map(|x| x as u64);
                        if off + size.unwrap_or(0) > b.size {
                            bad.get_or_insert_with(|| "setIndexBuffer: range exceeds the buffer's size.".into());
                            continue;
                        }
                        C::Index(b.buffer.clone(), f, off, size)
                    }
                    _ => continue,
                },
                "draw" => C::Draw(num(c, 1, 0.0) as u32, num(c, 2, 1.0) as u32, num(c, 3, 0.0) as u32, num(c, 4, 0.0) as u32),
                "drawIndexed" => C::DrawIndexed(num(c, 1, 0.0) as u32, num(c, 2, 1.0) as u32, num(c, 3, 0.0) as u32, num(c, 4, 0.0) as i32, num(c, 5, 0.0) as u32),
                "drawIndirect" | "drawIndexedIndirect" => match self.buffer(id(c.get(1).unwrap_or(&J::Null))) {
                    Some(b) => C::Indirect(b, num(c, 2, 0.0) as u64, name == "drawIndexedIndirect"),
                    None => continue,
                },
                "setViewport" => C::Viewport(num(c, 1, 0.0) as f32, num(c, 2, 0.0) as f32, num(c, 3, 0.0) as f32, num(c, 4, 0.0) as f32, num(c, 5, 0.0) as f32, num(c, 6, 1.0) as f32),
                "setScissorRect" => C::Scissor(num(c, 1, 0.0) as u32, num(c, 2, 0.0) as u32, num(c, 3, 0.0) as u32, num(c, 4, 0.0) as u32),
                "setBlendConstant" => C::Blend(wgpu::Color { r: num(c, 1, 0.0), g: num(c, 2, 0.0), b: num(c, 3, 0.0), a: num(c, 4, 0.0) }),
                "setStencilReference" => C::Stencil(num(c, 1, 0.0) as u32),
                "beginOcclusionQuery" => C::BeginOcclusion(num(c, 1, 0.0) as u32),
                "endOcclusionQuery" => C::EndOcclusion,
                "pushDebugGroup" => C::Push(c.get(1).and_then(J::as_str).unwrap_or("").to_owned()),
                "popDebugGroup" => C::Pop,
                "insertDebugMarker" => C::Marker(c.get(1).and_then(J::as_str).unwrap_or("").to_owned()),
                _ => continue,
            };
            list.push(x);
        }
        if let Some(m) = bad {
            return self.encoder_fail(eid, &m);
        }
        // Attachments.
        let load = |v: &J, k: &str, d: &str| -> Option<bool> {
            match s(v, k) {
                Some("clear") => Some(true),
                Some("load") => Some(false),
                None if d.is_empty() => None,
                _ => None,
            }
        };
        let mut colors = Vec::new();
        for c in desc.get("colorAttachments").and_then(J::as_array).map_or(&[][..], Vec::as_slice) {
            if c.is_null() {
                colors.push(None);
                continue;
            }
            let Some(view) = self.view(c.get("view")) else { return self.encoder_fail(eid, "beginRenderPass: invalid color attachment view.") };
            let resolve = self.view(c.get("resolveTarget"));
            let cv = c.get("clearValue");
            let ch = |i: usize| cv.and_then(|v| v.get(i)).and_then(J::as_f64).unwrap_or(0.0);
            let Some(clear) = load(c, "loadOp", "") else { return self.encoder_fail(eid, "beginRenderPass: a color attachment's loadOp is required.") };
            let store = s(c, "storeOp") != Some("discard");
            colors.push(Some((view, resolve, clear, wgpu::Color { r: ch(0), g: ch(1), b: ch(2), a: ch(3) }, store, c.get("depthSlice").and_then(J::as_f64).map(|x| x as u32))));
        }
        let ds = desc.get("depthStencilAttachment").filter(|v| !v.is_null());
        let ds_view = match ds {
            Some(d) => match self.view(d.get("view")) {
                Some(v) => Some(v),
                None => return self.encoder_fail(eid, "beginRenderPass: invalid depth-stencil view."),
            },
            None => None,
        };
        let occlusion = match desc.get("occlusionQuerySet").map(|v| self.objs.get(&id(v))) {
            Some(Some(Obj::QuerySet(q))) => Some(q.clone()),
            _ => None,
        };
        let color_atts: Vec<Option<wgpu::RenderPassColorAttachment<'_>>> = colors
            .iter()
            .map(|c| {
                c.as_ref().map(|(view, resolve, clear, color, store, slice)| wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: *slice,
                    resolve_target: resolve.as_ref(),
                    ops: wgpu::Operations { load: if *clear { wgpu::LoadOp::Clear(*color) } else { wgpu::LoadOp::Load }, store: if *store { wgpu::StoreOp::Store } else { wgpu::StoreOp::Discard } },
                })
            })
            .collect();
        let ds_att = match (ds, ds_view.as_ref()) {
            (Some(d), Some(view)) => {
                let ops = |lk: &str, sk: &str, ck: &str, ro: &str, cd: f64| -> Option<wgpu::Operations<f64>> {
                    if b(d, ro, false) {
                        return None;
                    }
                    let l = s(d, lk)?;
                    Some(wgpu::Operations { load: if l == "clear" { wgpu::LoadOp::Clear(n(d, ck, cd)) } else { wgpu::LoadOp::Load }, store: if s(d, sk) == Some("discard") { wgpu::StoreOp::Discard } else { wgpu::StoreOp::Store } })
                };
                let depth = ops("depthLoadOp", "depthStoreOp", "depthClearValue", "depthReadOnly", 0.0).map(|o| wgpu::Operations { load: match o.load { wgpu::LoadOp::Clear(v) => wgpu::LoadOp::Clear(v as f32), _ => wgpu::LoadOp::Load }, store: o.store });
                let stencil = ops("stencilLoadOp", "stencilStoreOp", "stencilClearValue", "stencilReadOnly", 0.0).map(|o| wgpu::Operations { load: match o.load { wgpu::LoadOp::Clear(v) => wgpu::LoadOp::Clear(v as u32), _ => wgpu::LoadOp::Load }, store: o.store });
                Some(wgpu::RenderPassDepthStencilAttachment { view, depth_ops: depth, stencil_ops: stencil })
            }
            _ => None,
        };
        let Some(Obj::Encoder(e)) = self.objs.get_mut(&eid) else { return Ok(J::Null) };
        let Some(enc) = e.encoder.as_mut() else { return Ok(J::Null) };
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor { label: label(desc), color_attachments: &color_atts, depth_stencil_attachment: ds_att, timestamp_writes: None, occlusion_query_set: occlusion.as_ref(), multiview_mask: None });
        for c in &list {
            match c {
                C::Pipe(p) => pass.set_pipeline(p),
                C::Bind(i, g, offs) => pass.set_bind_group(*i, g.as_ref(), offs),
                C::Vertex(slot, b, off, size) => pass.set_vertex_buffer(*slot, match size {
                    Some(sz) => b.slice(*off..*off + *sz),
                    None => b.slice(*off..),
                }),
                C::Index(b, f, off, size) => pass.set_index_buffer(
                    match size {
                        Some(sz) => b.slice(*off..*off + *sz),
                        None => b.slice(*off..),
                    },
                    *f,
                ),
                C::Draw(v, i, fv, fi) => pass.draw(*fv..*fv + *v, *fi..*fi + *i),
                C::DrawIndexed(ic, i, fi, base, finst) => pass.draw_indexed(*fi..*fi + *ic, *base, *finst..*finst + *i),
                C::Indirect(b, off, indexed) => {
                    if *indexed {
                        pass.draw_indexed_indirect(b, *off);
                    } else {
                        pass.draw_indirect(b, *off);
                    }
                }
                C::Viewport(x, y, w, h, mn, mx) => pass.set_viewport(*x, *y, *w, *h, *mn, *mx),
                C::Scissor(x, y, w, h) => pass.set_scissor_rect(*x, *y, *w, *h),
                C::Blend(c) => pass.set_blend_constant(*c),
                C::Stencil(r) => pass.set_stencil_reference(*r),
                C::BeginOcclusion(i) => pass.begin_occlusion_query(*i),
                C::EndOcclusion => pass.end_occlusion_query(),
                C::Push(l) => pass.push_debug_group(l),
                C::Pop => pass.pop_debug_group(),
                C::Marker(l) => pass.insert_debug_marker(l),
            }
        }
        drop(pass);
        Ok(J::Null)
    }

    fn compute_pass(&mut self, eid: u32, desc: &J, cmds: &J) -> R {
        enum C {
            Pipe(wgpu::ComputePipeline),
            Bind(u32, Option<wgpu::BindGroup>, Vec<u32>),
            Dispatch(u32, u32, u32),
            Indirect(wgpu::Buffer, u64),
        }
        let mut list = Vec::new();
        let num = |c: &J, i: usize, d: f64| c.get(i).and_then(J::as_f64).unwrap_or(d);
        for c in cmds.as_array().map_or(&[][..], Vec::as_slice) {
            let x = match c.get(0).and_then(J::as_str).unwrap_or("") {
                "setPipeline" => match self.objs.get(&id(c.get(1).unwrap_or(&J::Null))) {
                    Some(Obj::ComputePipeline(p)) => C::Pipe(p.clone()),
                    _ => return self.encoder_fail(eid, "setPipeline: invalid pipeline."),
                },
                "setBindGroup" => {
                    let g = match self.objs.get(&id(c.get(2).unwrap_or(&J::Null))) {
                        Some(Obj::BindGroup(g)) => Some(g.clone()),
                        _ => None,
                    };
                    let offs = c.get(3).and_then(J::as_array).map(|a| a.iter().map(id).collect()).unwrap_or_default();
                    C::Bind(num(c, 1, 0.0) as u32, g, offs)
                }
                "dispatchWorkgroups" => C::Dispatch(num(c, 1, 0.0) as u32, num(c, 2, 1.0) as u32, num(c, 3, 1.0) as u32),
                "dispatchWorkgroupsIndirect" => match self.buffer(id(c.get(1).unwrap_or(&J::Null))) {
                    Some(b) => C::Indirect(b, num(c, 2, 0.0) as u64),
                    None => continue,
                },
                _ => continue,
            };
            list.push(x);
        }
        let Some(Obj::Encoder(e)) = self.objs.get_mut(&eid) else { return Ok(J::Null) };
        let Some(enc) = e.encoder.as_mut() else { return Ok(J::Null) };
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: label(desc), timestamp_writes: None });
        for c in &list {
            match c {
                C::Pipe(p) => pass.set_pipeline(p),
                C::Bind(i, g, offs) => pass.set_bind_group(*i, g.as_ref(), offs),
                C::Dispatch(x, y, z) => pass.dispatch_workgroups(*x, *y, *z),
                C::Indirect(b, off) => pass.dispatch_workgroups_indirect(b, *off),
            }
        }
        drop(pass);
        Ok(J::Null)
    }

    fn configure(&mut self, node: usize, cfg: &J) -> R {
        const D: &str = "GPUCanvasConfiguration";
        let did = id(cfg.get("device").unwrap_or(&J::Null));
        self.device(did)?;
        let Some(fs) = s(cfg, "format") else { return Err(type_error(format!("Failed to read the 'format' property from '{D}': Required member is undefined."))) };
        let format = names::format(fs).ok_or_else(|| enum_error("format", D, fs, "GPUTextureFormat"))?;
        let opaque = match s(cfg, "alphaMode") {
            None | Some("opaque") => true,
            Some("premultiplied") => false,
            Some(v) => return Err(enum_error("alphaMode", D, v, "GPUCanvasAlphaMode")),
        };
        let mut view_formats = Vec::new();
        for f in cfg.get("viewFormats").and_then(J::as_array).map_or(&[][..], Vec::as_slice) {
            let x = f.as_str().unwrap_or("");
            view_formats.push(names::format(x).ok_or_else(|| enum_error("viewFormats", D, x, "GPUTextureFormat"))?);
        }
        if !matches!(format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba16Float) {
            self.fail(did, format!("configure: unsupported canvas format {fs}."));
        }
        if let Some(old) = self.canvases.remove(&node)
            && let Some(Obj::Texture(t)) = old.current.and_then(|t| self.objs.remove(&t))
        {
            t.texture.destroy();
        }
        self.canvases.insert(node, CanvasCfg { device: did, format, usage: wgpu::TextureUsages::from_bits_truncate(u(cfg, "usage", 0x10)), opaque, view_formats, current: None });
        Ok(J::Null)
    }

    /// `copyExternalImageToTexture`: unpremultiplied RGBA pixels (top row
    /// first) from a DOM source into a texture.
    fn write_rgba(&mut self, dest: &J, size: &J, rgba: &J, w: &J, opts: &J) -> R {
        let (sw, data) = (w.as_f64().unwrap_or(0.0) as u32, bytes_of(rgba.as_str().unwrap_or("")));
        let Some(Obj::Texture(t)) = self.objs.get(&id(dest.get("texture").unwrap_or(&J::Null))) else { return Ok(J::Null) };
        let (tex, did) = (t.texture.clone(), t.device);
        let ext = extent(size);
        let sh = ((data.len() / 4) as u32).checked_div(sw).unwrap_or(0);
        if ext.width > sw || ext.height > sh {
            self.fail(did, "copyExternalImageToTexture: the copy size exceeds the source.");
            return Ok(J::Null);
        }
        let flip = b(opts, "flipY", false);
        let premul = b(opts, "premultipliedAlpha", false);
        let (ox, oy) = (u(opts, "x", 0), u(opts, "y", 0));
        let f = tex.format();
        let mut out = Vec::with_capacity((ext.width * ext.height * 4) as usize);
        for row in 0..ext.height {
            let sy = if flip { sh - 1 - (oy + row) } else { oy + row };
            for col in 0..ext.width {
                let i = ((sy * sw + ox + col) * 4) as usize;
                let mut p = [data[i], data[i + 1], data[i + 2], data[i + 3]];
                if premul {
                    let alpha = u32::from(p[3]);
                    for c in &mut p[..3] {
                        *c = ((u32::from(*c) * alpha + 127) / 255) as u8;
                    }
                }
                if matches!(f, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb) {
                    p.swap(0, 2);
                }
                out.extend_from_slice(&p);
            }
        }
        if !matches!(f, wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb | wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb) {
            self.fail(did, "copyExternalImageToTexture: only 8-bit RGBA and BGRA destinations are supported.");
            return Ok(J::Null);
        }
        let d = self.device(did)?;
        d.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: u(dest, "mipLevel", 0), origin: origin(dest.get("origin")), aspect: wgpu::TextureAspect::All },
            &out,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(ext.width * 4), rows_per_image: Some(ext.height) },
            wgpu::Extent3d { width: ext.width, height: ext.height, depth_or_array_layers: 1 },
        );
        Ok(J::Null)
    }
}

/// Reads a canvas texture back as premultiplied RGBA, top row first.
fn read_texture(device: &wgpu::Device, queue: &wgpu::Queue, tex: &wgpu::Texture, w: u32, h: u32, opaque: bool) -> Option<Vec<u8>> {
    let f = tex.format();
    let bpp = if f == wgpu::TextureFormat::Rgba16Float { 8 } else { 4 };
    let row = (w * bpp).next_multiple_of(256);
    let buf = device.create_buffer(&wgpu::BufferDescriptor { label: Some("canvas readback"), size: u64::from(row * h), usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("canvas present") });
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) } },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    queue.submit([enc.finish()]);
    let slice = buf.slice(..);
    let ok: Arc<Mutex<bool>> = Arc::default();
    let o2 = Arc::clone(&ok);
    slice.map_async(wgpu::MapMode::Read, move |r| *o2.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = r.is_ok());
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    if !*ok.lock().unwrap_or_else(std::sync::PoisonError::into_inner) {
        return None;
    }
    let data = slice.get_mapped_range();
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let r = &data[(y * row) as usize..];
        for x in 0..w as usize {
            let mut p = match f {
                wgpu::TextureFormat::Rgba16Float => {
                    let c = |k: usize| (half_to_f32(u16::from_le_bytes([r[x * 8 + k * 2], r[x * 8 + k * 2 + 1]])).clamp(0.0, 1.0) * 255.0).round() as u8;
                    [c(0), c(1), c(2), c(3)]
                }
                wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => [r[x * 4 + 2], r[x * 4 + 1], r[x * 4], r[x * 4 + 3]],
                _ => [r[x * 4], r[x * 4 + 1], r[x * 4 + 2], r[x * 4 + 3]],
            };
            if opaque {
                p[3] = 255;
            } else {
                for c in 0..3 {
                    p[c] = p[c].min(p[3]);
                }
            }
            out.extend_from_slice(&p);
        }
    }
    drop(data);
    buf.unmap();
    Some(out)
}

fn half_to_f32(h: u16) -> f32 {
    let s = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let e = i32::from((h >> 10) & 0x1f);
    let m = f32::from(h & 0x3ff);
    s * match e {
        0 => m * 2f32.powi(-24),
        31 => {
            if m == 0.0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        _ => (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    }
}
