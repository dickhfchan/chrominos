//! GPU rasterisation of display lists (ADR-0036, stage 1).
//!
//! [`GpuRaster`] draws a [`DisplayList`] with wgpu the way Skia's GPU
//! backend draws: shapes with analytic coverage, text from an atlas of the
//! CPU glyph cache's masks, images as textures, opacity and transform
//! groups in offscreen textures. Items it does not draw natively yet are
//! drawn by the CPU rasteriser into a patch the size of their bounds, then
//! composited like an image, so every list renders.

use chrominos_gfx::{Canvas, Color, DisplayItem, DisplayList, PositionedGlyph, RRect, RectF, glyph_cache};
use chrominos_text::FontContext;
use std::collections::HashMap;
use std::sync::Arc;

/// Side of the glyph atlas (an 8-bit texture).
const ATLAS: u32 = 4096;

/// How items were drawn in the last frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Items drawn by the GPU's own pipelines.
    pub native: usize,
    /// Items drawn by the CPU into patches, by kind.
    pub fallback: HashMap<&'static str, usize>,
    /// Embedded content (frames, videos) left out.
    pub embeds: usize,
    /// Groups composited from offscreen textures.
    pub layers: usize,
    /// Page tiles drawn ([`GpuRaster::draw_tiled`]).
    pub tiles: usize,
}

/// Paints an embed (its id) into an area (CSS px) of a canvas.
pub type EmbedPainter<'a> = dyn Fn(&mut Canvas, usize, RectF) + Sync + 'a;

/// Which of a list's content a pass draws (stage 2: the page's scrolling
/// content in tiles, fixed and sticky content over them).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Layering {
    /// All of it.
    #[default]
    All,
    /// What scrolls with the page: not fixed or sticky content.
    Scrolled,
    /// Fixed and sticky content only.
    Overlay,
}

/// Whether `list` can be drawn as scrolling content in tiles with its
/// fixed and sticky content over them ([`GpuRaster::draw_tiled`]): when
/// nothing that scrolls paints after fixed or sticky content, so drawing
/// that content last keeps the paint order, and no mask inside a transform
/// (a mask is drawn in its target's pixels, which a transformed group's
/// layer can extend beyond).
#[must_use]
pub fn can_tile(list: &DisplayList) -> bool {
    let (mut fixed, mut sticky, mut transforms) = (0u32, Vec::<bool>::new(), 0u32);
    let mut overlay_seen = false;
    for item in &list.items {
        match item {
            DisplayItem::PushTransform(_) => transforms += 1,
            DisplayItem::PopTransform => transforms = transforms.saturating_sub(1),
            DisplayItem::PushMask(_) if transforms > 0 => return false,
            DisplayItem::PushFixed => fixed += 1,
            DisplayItem::PopFixed => fixed = fixed.saturating_sub(1),
            DisplayItem::PushOffset { .. } => sticky.push(false),
            DisplayItem::PushSticky(_) => sticky.push(true),
            DisplayItem::PopOffset => {
                sticky.pop();
            }
            DisplayItem::PushClip(_)
            | DisplayItem::PushClipRRect(_)
            | DisplayItem::PopClip
            | DisplayItem::PushOpacity(_)
            | DisplayItem::PopOpacity
            | DisplayItem::PushMask(_)
            | DisplayItem::PopMask => {}
            _ => {
                if fixed > 0 || sticky.contains(&true) {
                    overlay_seen = true;
                } else if overlay_seen {
                    return false;
                }
            }
        }
    }
    true
}

/// A page drawn as scrolling content in tiles ([`GpuRaster::draw_tiled`]).
pub struct TiledPage<'a> {
    /// The page's list.
    pub list: &'a DisplayList,
    /// Device px per CSS px.
    pub scale: f32,
    /// Device position of the page's origin when not scrolled.
    pub origin: (f32, f32),
    /// Scroll offset (CSS px).
    pub scroll_y: f32,
    /// Device rectangle the page shows in.
    pub clip: RectF,
    /// Paints embedded content, as [`Pass::embed`].
    pub embed: Option<&'a EmbedPainter<'a>>,
    /// Leaves videos as holes, as [`Pass::video_holes`].
    pub video_holes: bool,
    /// What changed since the last tiled frame, in CSS px from the page's
    /// origin: the tiles there are drawn again. `None`: all of them.
    pub invalid: Option<&'a [RectF]>,
}

/// Side of a page tile, device px.
const TILE: u32 = 512;

/// A drawn tile of a page's scrolling content.
struct Tile {
    view: wgpu::TextureView,
    _texture: wgpu::Texture,
    /// Video holes in it, tile px.
    holes: Vec<chrominos_gfx::VideoHole>,
    used: u64,
}

/// One display list to draw into a frame, at an offset and scale.
pub struct Pass<'a> {
    /// The list.
    pub list: &'a DisplayList,
    /// Device px per CSS px.
    pub scale: f32,
    /// Offset of the list's origin (CSS px).
    pub dx: f32,
    /// Offset of the list's origin (CSS px).
    pub dy: f32,
    /// Scroll offset subtracted from all but fixed content (CSS px).
    pub scroll_y: f32,
    /// Device rectangle the pass is clipped to, if any.
    pub clip: Option<RectF>,
    /// Paints embedded content (`DisplayItem::Embed`: a video, a frame's
    /// document) into an area (CSS px) of a canvas; drawn on the CPU into
    /// a patch. Without it, embeds are left out.
    pub embed: Option<&'a EmbedPainter<'a>>,
    /// Videos the embed painter shows through layers of their own are
    /// left as transparent holes ([`Canvas::punch_video_hole`]), outside
    /// groups; [`GpuRaster::video_holes`] says where.
    pub video_holes: bool,
    /// Which content it draws.
    pub layer: Layering,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ShapeInstance {
    bounds: [f32; 4],
    color: [f32; 4],
    outer: [f32; 4],
    outer_rx: [f32; 4],
    outer_ry: [f32; 4],
    inner: [f32; 4],
    inner_rx: [f32; 4],
    inner_ry: [f32; 4],
    clip: [f32; 4],
    clip_rx: [f32; 4],
    clip_ry: [f32; 4],
    flags: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct PathInstance {
    bounds: [f32; 4],
    color: [f32; 4],
    clip: [f32; 4],
    clip_rx: [f32; 4],
    clip_ry: [f32; 4],
    range: [f32; 4],
    flags: [f32; 4],
}

impl PartialEq for PathInstance {
    fn eq(&self, other: &Self) -> bool {
        bytemuck::bytes_of(self) == bytemuck::bytes_of(other)
    }
}
impl std::fmt::Debug for PathInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Path({:?})", self.bounds)
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct QuadInstance {
    rect: [f32; 4],
    m0: [f32; 4],
    m1: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
    clip: [f32; 4],
    clip_rx: [f32; 4],
    clip_ry: [f32; 4],
    flags: [f32; 4],
}

/// Which texture a quad samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tex {
    Atlas,
    /// An image or patch texture, by index into the frame's textures.
    Image(usize),
    /// A finished layer, by index into the frame's layers.
    Layer(usize),
    /// One opaque white pixel.
    White,
    /// The kept frame.
    Frame,
}

/// How a quad blends with what is under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Blend {
    /// Source-over.
    Over,
    /// Destination-in: what is drawn stays as much as the quad's alpha
    /// says (a mask).
    Keep,
    /// Destination-out: what is drawn goes as much as the quad's alpha
    /// says (a video hole).
    Erase,
    /// Replaces what is under it.
    Copy,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cmd {
    Shape(ShapeInstance, Px),
    /// A path, its edges in the frame's edge buffer.
    Path(PathInstance, Px),
    /// A textured quad.
    Quad {
        tex: Tex,
        linear: bool,
        quad: QuadInstance,
        scissor: Px,
        blend: Blend,
    },
}

impl PartialEq for ShapeInstance {
    fn eq(&self, other: &Self) -> bool {
        bytemuck::bytes_of(self) == bytemuck::bytes_of(other)
    }
}
impl PartialEq for QuadInstance {
    fn eq(&self, other: &Self) -> bool {
        bytemuck::bytes_of(self) == bytemuck::bytes_of(other)
    }
}
impl std::fmt::Debug for ShapeInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Shape({:?})", self.bounds)
    }
}
impl std::fmt::Debug for QuadInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Quad({:?})", self.rect)
    }
}

/// A clip in effect: its device rectangle and, if rounded, its shape.
#[derive(Clone, Copy)]
struct Clip {
    rect: RectF,
    round: Option<RRect>,
}

/// A target being recorded: the frame or an offscreen group.
struct Target {
    cmds: Vec<Cmd>,
    /// What of the target is wanted (device px): the canvas; for a
    /// transformed group's layer, what maps into its parent's.
    limit: RectF,
    /// Device bounds of what was drawn.
    drawn: Option<RectF>,
}

/// How a finished group is composited into its parent.
enum Group {
    Opacity(f32),
    /// The device-space map from the layer's pixels to its parent's, and
    /// the clips in effect outside it.
    Transform([f32; 6], Vec<Clip>),
    /// The mask's pixels (its alpha), and where its top left lands.
    Mask(Option<(tiny_skia::Pixmap, usize, usize)>),
}

/// A recorded frame: its commands, the layers they composite, the
/// textures they sample and the edges of their paths.
struct Recorded {
    root: Vec<Cmd>,
    layers: Vec<Layer>,
    textures: Vec<wgpu::TextureView>,
    edges: Vec<[f32; 4]>,
}

/// A finished group, rendered before the targets that composite it.
struct Layer {
    cmds: Vec<Cmd>,
    /// Device pixels the layer texture covers.
    area: Px,
}

/// The GPU rasteriser.
pub struct GpuRaster {
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter: String,
    module: wgpu::ShaderModule,
    shape_layout: wgpu::PipelineLayout,
    tex_pipeline_layout: wgpu::PipelineLayout,
    path_pipeline_layout: wgpu::PipelineLayout,
    edges_layout: wgpu::BindGroupLayout,
    /// Pipelines by the format they draw into: the frame's and layers'
    /// RGBA, a window surface's BGRA.
    pipelines: HashMap<wgpu::TextureFormat, Pipelines>,
    white: wgpu::TextureView,
    target_layout: wgpu::BindGroupLayout,
    tex_layout: wgpu::BindGroupLayout,
    nearest: wgpu::Sampler,
    linear: wgpu::Sampler,
    atlas: wgpu::Texture,
    atlas_view: wgpu::TextureView,
    /// Glyphs in the atlas, by cache key: their place in it.
    glyphs: HashMap<glyph_cache::Key, [u32; 4]>,
    /// The atlas shelf being filled: x, y and height.
    shelf: (u32, u32, u32),
    /// Image textures kept across frames, by the address of the bitmap or
    /// scaled copy they were made from (kept alive with them).
    images: HashMap<usize, (ImageSource, wgpu::Texture, wgpu::TextureView, u64)>,
    frame_no: u64,
    stats: Stats,
    /// Render targets kept for reuse, by size (the frame's, layers').
    targets: HashMap<(u32, u32), Vec<wgpu::Texture>>,
    /// The read-back buffer, kept while the frame size stays.
    readback: Option<(u64, wgpu::Buffer)>,
    /// Where the last frame left video holes.
    holes: Vec<chrominos_gfx::VideoHole>,
    /// The frame kept between frames, drawn over where damaged.
    frame: Option<(wgpu::Texture, wgpu::TextureView)>,
    /// Tiles of the page's scrolling content, by column and row, and the
    /// scale they were drawn at.
    tiles: HashMap<(i32, i32), Tile>,
    tile_scale: f32,
    /// The last tiled frame's scroll offset (device px), and whether the
    /// scroll before it went up.
    tile_scroll: (f32, bool),
    /// CPU patches kept across frames, by device area: the item, where
    /// it was drawn from (CSS offset and scale) and the frame last used.
    /// A frame mostly draws what the one before drew.
    patches: HashMap<Px, Vec<Patch>>,
}

/// A CPU patch kept for reuse.
struct Patch {
    item: DisplayItem,
    at: [u32; 3],
    view: wgpu::TextureView,
    used: u64,
}

/// A texture frames can be copied into with [`GpuRaster::copy_into`]: a
/// window's surface.
pub struct SurfaceTarget(wgpu::Texture);

#[cfg(target_os = "macos")]
impl GpuRaster {
    /// A render target over `surface`, an IOSurface of 32-bit BGRA pixels
    /// (what a window's layer shows, ADR-0032): frames are drawn straight
    /// into the memory the window server reads. `None` off Metal.
    #[allow(unsafe_code)]
    pub fn iosurface_target(&self, surface: &objc2_io_surface::IOSurfaceRef) -> Option<SurfaceTarget> {
        use metal::foreign_types::ForeignType;
        use objc2::msg_send;
        use objc2::runtime::AnyObject;
        let (width, height) = (u32::try_from(surface.width()).ok()?, u32::try_from(surface.height()).ok()?);
        if width == 0 || height == 0 {
            return None;
        }
        // SAFETY: the device is wgpu's own, used here only to make a
        // texture, as wgpu-hal documents for interop.
        let hal = unsafe { self.device.as_hal::<wgpu::hal::api::Metal>() }?;
        let desc = metal::TextureDescriptor::new();
        desc.set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
        desc.set_width(u64::from(width));
        desc.set_height(u64::from(height));
        desc.set_usage(metal::MTLTextureUsage::RenderTarget | metal::MTLTextureUsage::ShaderRead);
        desc.set_storage_mode(if cfg!(target_arch = "aarch64") { metal::MTLStorageMode::Shared } else { metal::MTLStorageMode::Managed });
        let device: *mut AnyObject = hal.raw_device().as_ptr().cast();
        let desc: *mut AnyObject = desc.as_ptr().cast();
        // SAFETY: `-[MTLDevice newTextureWithDescriptor:iosurface:plane:]`
        // takes a descriptor, an IOSurfaceRef and a plane index, and
        // returns a +1 texture or nil; both objects are live here.
        let raw: *mut AnyObject = unsafe { msg_send![device, newTextureWithDescriptor: desc, iosurface: surface, plane: 0usize] };
        if raw.is_null() {
            return None;
        }
        // SAFETY: a +1 `MTLTexture`, now owned by the wrapper.
        let raw = unsafe { metal::Texture::from_ptr(raw.cast()) };
        // SAFETY: a 2D, single-level BGRA texture of this size, as described.
        let texture = unsafe {
            let hal_texture = wgpu::hal::metal::Device::texture_from_raw(
                raw,
                wgpu::TextureFormat::Bgra8Unorm,
                metal::MTLTextureType::D2,
                1,
                1,
                wgpu::hal::CopyExtent { width, height, depth: 1 },
            );
            self.device.create_texture_from_hal::<wgpu::hal::api::Metal>(
                hal_texture,
                &wgpu::TextureDescriptor {
                    label: Some("window surface"),
                    size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Bgra8Unorm,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                },
            )
        };
        Some(SurfaceTarget(texture))
    }
}

/// The pipelines that draw into one texture format.
struct Pipelines {
    shape: wgpu::RenderPipeline,
    path: wgpu::RenderPipeline,
    over: wgpu::RenderPipeline,
    keep: wgpu::RenderPipeline,
    erase: wgpu::RenderPipeline,
    copy: wgpu::RenderPipeline,
}

/// The most bytes of image textures kept across frames.
const IMAGE_TEXTURE_BUDGET: u64 = 256 << 20;

/// What an image texture was made from, kept alive while it is cached.
#[allow(dead_code)]
enum ImageSource {
    Bitmap(Arc<chrominos_gfx::Bitmap>),
    Scaled(Arc<tiny_skia::Pixmap>),
}

impl GpuRaster {
    /// A rasteriser on the system's GPU, or `None` without one.
    #[must_use]
    pub fn new() -> Option<Self> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::from_env_or_default());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .ok()?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("chrominos-gpu"), ..Default::default() }))
                .ok()?;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("raster"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let target_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("target"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }],
        });
        let tex_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let shape_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shape"),
            bind_group_layouts: &[&target_layout],
            immediate_size: 0,
        });
        let edges_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("edges"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let path_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("path"),
            bind_group_layouts: &[&target_layout, &edges_layout],
            immediate_size: 0,
        });
        let tex_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tex"),
            bind_group_layouts: &[&target_layout, &tex_layout],
            immediate_size: 0,
        });
        let sampler = |filter| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: None,
                mag_filter: filter,
                min_filter: filter,
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                ..Default::default()
            })
        };
        let (nearest, linear) = (sampler(wgpu::FilterMode::Nearest), sampler(wgpu::FilterMode::Linear));
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph atlas"),
            size: wgpu::Extent3d { width: ATLAS, height: ATLAS, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_view = atlas.create_view(&wgpu::TextureViewDescriptor::default());
        let info = adapter.get_info();
        let white = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("white"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &white, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &[255; 4],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        let white = white.create_view(&wgpu::TextureViewDescriptor::default());
        let mut raster = Self {
            device,
            queue,
            adapter: format!("{} ({:?})", info.name, info.backend),
            module,
            shape_layout,
            tex_pipeline_layout,
            path_pipeline_layout,
            edges_layout,
            pipelines: HashMap::new(),
            white,
            target_layout,
            tex_layout,
            nearest,
            linear,
            atlas,
            atlas_view,
            glyphs: HashMap::new(),
            shelf: (0, 0, 0),
            images: HashMap::new(),
            frame_no: 0,
            stats: Stats::default(),
            targets: HashMap::new(),
            readback: None,
            holes: Vec::new(),
            patches: HashMap::new(),
            frame: None,
            tiles: HashMap::new(),
            tile_scale: 0.0,
            tile_scroll: (0.0, false),
        };
        raster.prepare(FORMAT);
        Some(raster)
    }

    /// Makes the pipelines that draw into `format`, once.
    fn prepare(&mut self, format: wgpu::TextureFormat) {
        if self.pipelines.contains_key(&format) {
            return;
        }
        // Premultiplied source-over, as the CPU rasteriser blends.
        let over = wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING;
        let blend = |dst_factor| {
            let c = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor, operation: wgpu::BlendOperation::Add };
            wgpu::BlendState { color: c, alpha: c }
        };
        // Destination-in, d·αs; destination-out, d·(1 − αs).
        let (keep, erase) = (Some(blend(wgpu::BlendFactor::SrcAlpha)), Some(blend(wgpu::BlendFactor::OneMinusSrcAlpha)));
        let over = Some(over);
        let pipeline = |label: &str,
                        layout: &wgpu::PipelineLayout,
                        vs: &str,
                        fs: &str,
                        attrs: &[wgpu::VertexAttribute],
                        stride: usize,
                        blend: Option<wgpu::BlendState>| {
            let target = [Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })];
            self.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &self.module,
                    entry_point: Some(vs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: stride as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: attrs,
                    }],
                },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &self.module,
                    entry_point: Some(fs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &target,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let shape_attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4, 9 => Float32x4, 10 => Float32x4, 11 => Float32x4];
        let quad_attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4];
        let quad = std::mem::size_of::<QuadInstance>();
        let path_attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4];
        let p = Pipelines {
            path: pipeline(
                "path",
                &self.path_pipeline_layout,
                "path_vs",
                "path_fs",
                &path_attrs,
                std::mem::size_of::<PathInstance>(),
                over,
            ),
            shape: pipeline("shape", &self.shape_layout, "shape_vs", "shape_fs", &shape_attrs, std::mem::size_of::<ShapeInstance>(), over),
            over: pipeline("over", &self.tex_pipeline_layout, "tex_vs", "tex_fs", &quad_attrs, quad, over),
            keep: pipeline("keep", &self.tex_pipeline_layout, "tex_vs", "tex_fs", &quad_attrs, quad, keep),
            erase: pipeline("erase", &self.tex_pipeline_layout, "tex_vs", "tex_fs", &quad_attrs, quad, erase),
            copy: pipeline("copy", &self.tex_pipeline_layout, "tex_vs", "tex_fs", &quad_attrs, quad, None),
        };
        self.pipelines.insert(format, p);
    }

    /// The GPU and graphics API in use.
    #[must_use]
    pub fn adapter(&self) -> &str {
        &self.adapter
    }

    /// How the items of the last frame were drawn.
    #[must_use]
    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    /// Draws `passes` over `background` into a `width`×`height` frame and
    /// returns its premultiplied RGBA pixels, as [`Canvas::data`] has them.
    pub fn render(&mut self, passes: &[Pass<'_>], fonts: &FontContext, width: u32, height: u32, background: Color) -> Vec<u8> {
        self.draw(passes, fonts, width, height, background, None);
        self.read_frame()
    }

    /// Draws `passes` over `background` into the frame the rasteriser
    /// keeps, `width`×`height`: only the device rectangles `damage`
    /// (`[x0, y0, x1, y1)`) of the last frame, the rest kept as it was, or
    /// all of it (`None`, or a frame of another size). A damaged rectangle
    /// is drawn whole, everything in it scissored to it, so its pixels are
    /// those of a frame drawn whole.
    pub fn draw(
        &mut self,
        passes: &[Pass<'_>],
        fonts: &FontContext,
        width: u32,
        height: u32,
        background: Color,
        damage: Option<&[[u32; 4]]>,
    ) {
        self.frame_no += 1;
        self.stats = Stats::default();
        self.holes.clear();
        let frame = self.record(fonts, width, height, Vec::new(), Vec::new(), passes);
        self.execute(&frame, width, height, background, damage);
    }

    /// Records `passes` into a `width`×`height` target, after `root`
    /// (commands on its textures `textures`).
    fn record(
        &mut self,
        fonts: &FontContext,
        width: u32,
        height: u32,
        root: Vec<Cmd>,
        textures: Vec<wgpu::TextureView>,
        passes: &[Pass<'_>],
    ) -> Recorded {
        let mut rec = Recorder {
            raster: self,
            fonts,
            width,
            height,
            targets: vec![Target { cmds: root, drawn: None, limit: canvas(width, height) }],
            layers: Vec::new(),
            textures,
            edges: Vec::new(),
        };
        for pass in passes {
            rec.pass(pass);
        }
        let Recorder { targets, layers, textures, edges, .. } = rec;
        Recorded { root: targets.into_iter().next().map_or_else(Vec::new, |t| t.cmds), layers, textures, edges }
    }

    /// Draws a frame of a page whose scrolling content is kept in tiles
    /// (ADR-0036, stage 2): the tiles in view, drawing those missing or
    /// [`TiledPage::invalid`], placed at the scroll offset, then `overlays`
    /// (the page's fixed and sticky content, [`Layering::Overlay`], and
    /// whatever else goes over it). A scroll draws only the tiles it
    /// brings into view. Into the kept frame, whole.
    pub fn draw_tiled(
        &mut self,
        page: &TiledPage<'_>,
        overlays: &[Pass<'_>],
        fonts: &FontContext,
        width: u32,
        height: u32,
        background: Color,
    ) {
        self.frame_no += 1;
        self.stats = Stats::default();
        let k = page.scale;
        // What changed: its tiles go (a margin for anti-aliasing).
        if self.tile_scale.to_bits() != k.to_bits() || page.invalid.is_none() {
            self.tiles.clear();
            self.tile_scale = k;
        }
        #[allow(clippy::cast_precision_loss)]
        let t = TILE as f32;
        let span = |a: f32, b: f32| {
            #[allow(clippy::cast_possible_truncation)]
            let (a, b) = ((a / t).floor() as i32, (b / t).ceil() as i32);
            a..b
        };
        for r in page.invalid.unwrap_or(&[]) {
            let (x0, y0, x1, y1) = (r.x * k - 2.0, r.y * k - 2.0, (r.x + r.w) * k + 2.0, (r.y + r.h) * k + 2.0);
            let (cols, rows) = (span(x0, x1), span(y0, y1));
            self.tiles.retain(|(c, r), _| !(cols.contains(c) && rows.contains(r)));
        }
        // The tiles in view: page device px, from the page's origin.
        let scroll = page.scroll_y * k;
        let clip = page.clip.intersect(&RectF::new(0.0, 0.0, width as f32, height as f32));
        let (vx, vy) = (clip.x - page.origin.0, clip.y - page.origin.1 + scroll);
        let (cols, rows) = (span(vx, vx + clip.w), span(vy, vy + clip.h));
        let now = self.frame_no;
        // The row beyond the view the scroll goes towards, drawn ahead: at
        // most one a frame.
        let up = if scroll == self.tile_scroll.0 { self.tile_scroll.1 } else { scroll < self.tile_scroll.0 };
        self.tile_scroll = (scroll, up);
        let ahead = if up { rows.start - 1 } else { rows.end };
        let ahead = (ahead >= 0 && cols.clone().any(|c| !self.tiles.contains_key(&(c, ahead)))).then_some(ahead);
        for row in rows.clone().chain(ahead) {
            for col in cols.clone() {
                if let Some(tile) = self.tiles.get_mut(&(col, row)) {
                    tile.used = now;
                    continue;
                }
                #[allow(clippy::cast_precision_loss)]
                let (tx, ty) = (col as f32 * t, row as f32 * t);
                let pass = Pass {
                    list: page.list,
                    scale: k,
                    dx: -tx / k,
                    dy: -ty / k,
                    scroll_y: 0.0,
                    clip: None,
                    embed: page.embed,
                    video_holes: page.video_holes,
                    layer: Layering::Scrolled,
                };
                self.holes.clear();
                let rec = self.record(fonts, TILE, TILE, Vec::new(), Vec::new(), &[pass]);
                let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("tile"),
                    size: wgpu::Extent3d { width: TILE, height: TILE, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                self.run(&rec, &view, TILE, TILE, background, None);
                self.stats.tiles += 1;
                let holes = std::mem::take(&mut self.holes);
                self.tiles.insert((col, row), Tile { view, _texture: texture, holes, used: now });
            }
        }
        // Tiles far out of view go: those of two views above and below
        // are kept.
        let keep = (rows.start - 2 * rows.len() as i32)..(rows.end + 2 * rows.len() as i32);
        self.tiles.retain(|(_, r), tile| keep.contains(r) || tile.used == now);
        // The frame: the tiles, replacing what is under them (a video hole
        // stays a hole), then the overlays.
        let scissor = pixel_area(clip);
        let (mut root, mut textures) = (Vec::new(), Vec::new());
        self.holes.clear();
        for row in rows {
            for col in cols.clone() {
                let Some(tile) = self.tiles.get(&(col, row)) else { continue };
                #[allow(clippy::cast_precision_loss)]
                let (x, y) = (page.origin.0 + col as f32 * t, page.origin.1 + row as f32 * t - scroll);
                textures.push(tile.view.clone());
                root.push(Cmd::Quad {
                    tex: Tex::Image(textures.len() - 1),
                    linear: false,
                    quad: quad_instance([x, y, x + t, y + t], IDENTITY, [0.0, 0.0, 1.0, 1.0], [1.0; 4], false, None),
                    scissor,
                    blend: Blend::Copy,
                });
                for h in &tile.holes {
                    let mut h = *h;
                    h.frame.x += x;
                    h.frame.y += y;
                    h.clip = RectF::new(h.clip.x + x, h.clip.y + y, h.clip.w, h.clip.h).intersect(&clip);
                    if h.clip.is_empty() {
                        continue;
                    }
                    match self.holes.iter_mut().find(|o| o.id == h.id) {
                        Some(o) if o.frame == h.frame => o.clip = o.clip.union(&h.clip),
                        Some(_) => {}
                        None => self.holes.push(h),
                    }
                }
            }
        }
        let frame = self.record(fonts, width, height, root, textures, overlays);
        self.execute(&frame, width, height, background, None);
    }

    /// The kept frame's premultiplied RGBA pixels.
    pub fn read_frame(&mut self) -> Vec<u8> {
        let Some((frame, _)) = &self.frame else { return Vec::new() };
        let (width, height) = (frame.width(), frame.height());
        // Rows padded as copies require.
        let row = width * 4;
        let padded = row.div_ceil(256) * 256;
        let size = u64::from(padded) * u64::from(height);
        let buffer = match self.readback.take() {
            Some((s, b)) if s == size => b,
            _ => self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("readback"),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
        };
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("read back") });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: frame, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(height) },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        let data = slice.get_mapped_range();
        let mut out = Vec::with_capacity((row * height) as usize);
        for y in 0..height as usize {
            let start = y * padded as usize;
            out.extend_from_slice(&data[start..start + row as usize]);
        }
        drop(data);
        buffer.unmap();
        self.readback = Some((size, buffer));
        out
    }

    /// Copies the device rectangles `rects` (`None`: all) of the kept frame
    /// into `target` (a window's surface, [`GpuRaster::iosurface_target`]),
    /// and waits until the GPU is done: the window server shows it next.
    pub fn copy_into(&mut self, target: &SurfaceTarget, rects: Option<&[[u32; 4]]>) {
        let Some((frame, _)) = &self.frame else { return };
        let (w, h) = (frame.width().min(target.0.width()), frame.height().min(target.0.height()));
        self.prepare(target.0.format());
        let whole = [[0, 0, w, h]];
        #[allow(clippy::cast_precision_loss)]
        let cmds: Vec<Cmd> = rects
            .unwrap_or(&whole)
            .iter()
            .map(|r| [r[0].min(w), r[1].min(h), r[2].min(w), r[3].min(h)])
            .filter(|r| r[2] > r[0] && r[3] > r[1])
            .map(|r| {
                let rect = [r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32];
                let uv = [rect[0] / w as f32, rect[1] / h as f32, rect[2] / w as f32, rect[3] / h as f32];
                Cmd::Quad {
                    tex: Tex::Frame,
                    linear: false,
                    quad: quad_instance(rect, IDENTITY, uv, [1.0; 4], false, None),
                    scissor: px(r),
                    blend: Blend::Copy,
                }
            })
            .collect();
        let view = target.0.create_view(&wgpu::TextureViewDescriptor::default());
        let edges = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 16,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let edges = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.edges_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: edges.as_entire_binding() }],
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("present") });
        self.encode(&mut encoder, &view, target.0.format(), [0, 0], [target.0.width(), target.0.height()], &cmds, &[], &[], &edges, None);
        self.queue.submit([encoder.finish()]);
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
    }

    /// Where the last frame left videos as holes (frame px).
    #[must_use]
    pub fn video_holes(&self) -> &[chrominos_gfx::VideoHole] {
        &self.holes
    }

    /// Draws `frame` into the kept frame: only `damage`, or all of it
    /// (`None`, or a new size).
    fn execute(&mut self, frame: &Recorded, width: u32, height: u32, background: Color, damage: Option<&[[u32; 4]]>) {
        let kept = self.frame.take().filter(|(t, _)| t.width() == width.max(1) && t.height() == height.max(1));
        let damage = damage.filter(|_| kept.is_some());
        let target = kept.unwrap_or_else(|| {
            let t = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("frame"),
                size: wgpu::Extent3d { width: width.max(1), height: height.max(1), depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let v = t.create_view(&wgpu::TextureViewDescriptor::default());
            (t, v)
        });
        self.run(frame, &target.1, width, height, background, damage);
        self.frame = Some(target);
    }

    /// Draws `frame` into `dest`, `width`×`height`: only the rectangles
    /// `damage`, each cleared to `background` and everything in it
    /// scissored to it, or all of it over `background` (`None`).
    fn run(&mut self, frame: &Recorded, dest: &wgpu::TextureView, width: u32, height: u32, background: Color, damage: Option<&[[u32; 4]]>) {
        let Recorded { root, layers, textures, edges } = frame;
        // The frame's path edges, one buffer for all its targets (never
        // empty: a binding needs a size).
        let edge_data: &[[f32; 4]] = if edges.is_empty() { &[[0.0; 4]] } else { edges };
        let edge_buf = wgpu::util::DeviceExt::create_buffer_init(
            &self.device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("edges"),
                contents: bytemuck::cast_slice(edge_data),
                usage: wgpu::BufferUsages::STORAGE,
            },
        );
        let edge_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("edges"),
            layout: &self.edges_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: edge_buf.as_entire_binding() }],
        });
        let mut pool = std::mem::take(&mut self.targets);
        let layer_textures: Vec<wgpu::Texture> = layers
            .iter()
            .map(|l| {
                let (w, h) = ((l.area[2] - l.area[0]).max(1).unsigned_abs(), (l.area[3] - l.area[1]).max(1).unsigned_abs());
                pool.get_mut(&(w, h)).and_then(Vec::pop).unwrap_or_else(|| {
                    self.device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("layer"),
                        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: FORMAT,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                })
            })
            .collect();
        self.targets = pool;
        let layer_views: Vec<wgpu::TextureView> =
            layer_textures.iter().map(|t| t.create_view(&wgpu::TextureViewDescriptor::default())).collect();
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        let transparent = Some(wgpu::Color::TRANSPARENT);
        for (i, layer) in layers.iter().enumerate() {
            let size = [(layer.area[2] - layer.area[0]).unsigned_abs(), (layer.area[3] - layer.area[1]).unsigned_abs()];
            self.encode(
                &mut encoder,
                &layer_views[i],
                FORMAT,
                [layer.area[0], layer.area[1]],
                size,
                &layer.cmds,
                &layer_views,
                textures,
                &edge_group,
                transparent,
            );
        }
        match damage {
            Some(regions) => {
                // Each region: the background, then everything scissored
                // to it.
                let mut cmds = Vec::with_capacity((root.len() + 1) * regions.len());
                for r in regions {
                    #[allow(clippy::cast_precision_loss)]
                    let rect = RectF::new(r[0] as f32, r[1] as f32, r[2].saturating_sub(r[0]) as f32, r[3].saturating_sub(r[1]) as f32);
                    let r = px(*r);
                    cmds.push(Cmd::Shape(fill_shape(rect, background), r));
                    for c in root {
                        let mut c = *c;
                        let (Cmd::Shape(_, sc) | Cmd::Path(_, sc) | Cmd::Quad { scissor: sc, .. }) = &mut c;
                        *sc = [sc[0].max(r[0]), sc[1].max(r[1]), sc[2].min(r[2]), sc[3].min(r[3])];
                        if sc[2] > sc[0] && sc[3] > sc[1] {
                            cmds.push(c);
                        }
                    }
                }
                self.encode(&mut encoder, dest, FORMAT, [0, 0], [width, height], &cmds, &layer_views, textures, &edge_group, None);
            }
            None => {
                let bg = wgpu::Color {
                    r: f64::from(background.r) / 255.0,
                    g: f64::from(background.g) / 255.0,
                    b: f64::from(background.b) / 255.0,
                    a: f64::from(background.a) / 255.0,
                };
                let bg = wgpu::Color { r: bg.r * bg.a, g: bg.g * bg.a, b: bg.b * bg.a, a: bg.a };
                self.encode(&mut encoder, dest, FORMAT, [0, 0], [width, height], root, &layer_views, textures, &edge_group, Some(bg));
            }
        }
        self.queue.submit([encoder.finish()]);
        self.recycle(layer_textures, None);
    }

    /// Puts the frame's render targets back in the pool, and drops images
    /// not drawn for a while.
    fn recycle(&mut self, layers: Vec<wgpu::Texture>, frame: Option<wgpu::Texture>) {
        for t in frame.into_iter().chain(layers) {
            let list = self.targets.entry((t.width(), t.height())).or_default();
            if list.len() < 4 {
                list.push(t);
            }
        }
        let now = self.frame_no;
        self.images.retain(|_, (_, _, _, used)| now - *used < 120);
        // And within a budget, least recently drawn first, as the decoded
        // images they come from (ADR-0073).
        let size = |t: &wgpu::Texture| u64::from(t.width()) * u64::from(t.height()) * 4;
        let mut total: u64 = self.images.values().map(|(_, t, _, _)| size(t)).sum();
        if total > IMAGE_TEXTURE_BUDGET {
            let mut by_use: Vec<(u64, usize, u64)> = self.images.iter().map(|(k, (_, t, _, used))| (*used, *k, size(t))).collect();
            by_use.sort_unstable();
            for (used, key, bytes) in by_use {
                if total <= IMAGE_TEXTURE_BUDGET || used == now {
                    break;
                }
                self.images.remove(&key);
                total -= bytes;
            }
        }
        self.patches.retain(|_, list| {
            list.retain(|p| now - p.used < 120);
            !list.is_empty()
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        origin: [i32; 2],
        size: [u32; 2],
        cmds: &[Cmd],
        layers: &[wgpu::TextureView],
        textures: &[wgpu::TextureView],
        edges: &wgpu::BindGroup,
        clear: Option<wgpu::Color>,
    ) {
        #[allow(clippy::cast_precision_loss)]
        let uniform = [size[0] as f32, size[1] as f32, origin[0] as f32, origin[1] as f32];
        let ubuf = wgpu::util::DeviceExt::create_buffer_init(
            &self.device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("target"),
                contents: bytemuck::cast_slice(&uniform),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        let target_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.target_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() }],
        });
        // Consecutive commands of one kind, texture and scissor are one draw.
        let mut shapes: Vec<ShapeInstance> = Vec::new();
        let mut paths: Vec<PathInstance> = Vec::new();
        let mut quads: Vec<QuadInstance> = Vec::new();
        enum Batch {
            Shapes(std::ops::Range<u32>, Px),
            Paths(std::ops::Range<u32>, Px),
            Quads(std::ops::Range<u32>, Tex, bool, Px, Blend),
        }
        let mut batches: Vec<Batch> = Vec::new();
        for c in cmds {
            match *c {
                Cmd::Shape(s, sc) => {
                    let i = u32::try_from(shapes.len()).unwrap_or(u32::MAX);
                    shapes.push(s);
                    match batches.last_mut() {
                        Some(Batch::Shapes(r, b)) if *b == sc && r.end == i => r.end += 1,
                        _ => batches.push(Batch::Shapes(i..i + 1, sc)),
                    }
                }
                Cmd::Path(p, sc) => {
                    let i = u32::try_from(paths.len()).unwrap_or(u32::MAX);
                    paths.push(p);
                    match batches.last_mut() {
                        Some(Batch::Paths(r, b)) if *b == sc && r.end == i => r.end += 1,
                        _ => batches.push(Batch::Paths(i..i + 1, sc)),
                    }
                }
                Cmd::Quad { tex, linear, quad, scissor, blend } => {
                    let i = u32::try_from(quads.len()).unwrap_or(u32::MAX);
                    quads.push(quad);
                    match batches.last_mut() {
                        Some(Batch::Quads(r, t, l, b, k)) if *t == tex && *l == linear && *b == scissor && *k == blend && r.end == i => {
                            r.end += 1
                        }
                        _ => batches.push(Batch::Quads(i..i + 1, tex, linear, scissor, blend)),
                    }
                }
            }
        }
        let buffer = |data: &[u8]| {
            (!data.is_empty()).then(|| {
                wgpu::util::DeviceExt::create_buffer_init(
                    &self.device,
                    &wgpu::util::BufferInitDescriptor { label: None, contents: data, usage: wgpu::BufferUsages::VERTEX },
                )
            })
        };
        let shape_buf = buffer(bytemuck::cast_slice(&shapes));
        let quad_buf = buffer(bytemuck::cast_slice(&quads));
        let path_buf = buffer(bytemuck::cast_slice(&paths));
        let mut groups: HashMap<(Tex, bool), wgpu::BindGroup> = HashMap::new();
        for b in &batches {
            if let Batch::Quads(_, tex, linear, _, _) = b {
                groups.entry((*tex, *linear)).or_insert_with(|| {
                    let view = match tex {
                        Tex::Atlas => &self.atlas_view,
                        Tex::Image(i) => &textures[*i],
                        Tex::Layer(i) => &layers[*i],
                        Tex::White => &self.white,
                        Tex::Frame => match &self.frame {
                            Some((_, v)) => v,
                            None => &self.white,
                        },
                    };
                    self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: None,
                        layout: &self.tex_layout,
                        entries: &[
                            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(if *linear { &self.linear } else { &self.nearest }),
                            },
                        ],
                    })
                });
            }
        }
        let Some(pipelines) = self.pipelines.get(&format) else { return };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("raster"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &target_group, &[]);
        // Scissors are device rectangles: into the target's pixels.
        let (w, h) = (i64::from(size[0]), i64::from(size[1]));
        let scissor = |pass: &mut wgpu::RenderPass<'_>, s: Px| {
            let at = |v: i32, o: i32, max: i64| (i64::from(v) - i64::from(o)).clamp(0, max);
            let (x0, y0, x1, y1) = (at(s[0], origin[0], w), at(s[1], origin[1], h), at(s[2], origin[0], w), at(s[3], origin[1], h));
            if x1 <= x0 || y1 <= y0 {
                return false;
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            pass.set_scissor_rect(x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32);
            true
        };
        for b in &batches {
            match b {
                Batch::Shapes(r, s) => {
                    if let Some(buf) = &shape_buf
                        && scissor(&mut pass, *s)
                    {
                        pass.set_pipeline(&pipelines.shape);
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw(0..4, r.clone());
                    }
                }
                Batch::Paths(r, s) => {
                    if let Some(buf) = &path_buf
                        && scissor(&mut pass, *s)
                    {
                        pass.set_pipeline(&pipelines.path);
                        pass.set_bind_group(1, edges, &[]);
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw(0..4, r.clone());
                    }
                }
                Batch::Quads(r, tex, linear, s, blend) => {
                    if let Some(buf) = &quad_buf
                        && scissor(&mut pass, *s)
                        && let Some(g) = groups.get(&(*tex, *linear))
                    {
                        pass.set_pipeline(match blend {
                            Blend::Over => &pipelines.over,
                            Blend::Keep => &pipelines.keep,
                            Blend::Erase => &pipelines.erase,
                            Blend::Copy => &pipelines.copy,
                        });
                        pass.set_bind_group(1, g, &[]);
                        pass.set_vertex_buffer(0, buf.slice(..));
                        pass.draw(0..4, r.clone());
                    }
                }
            }
        }
    }

    /// The glyph's place in the atlas, uploading it the first time.
    fn atlas_glyph(&mut self, key: glyph_cache::Key, mask: &glyph_cache::GlyphMask) -> Option<[u32; 4]> {
        if let Some(r) = self.glyphs.get(&key) {
            return Some(*r);
        }
        let (w, h) = (mask.width, mask.height);
        if w == 0 || h == 0 || w > ATLAS || h > ATLAS {
            return None;
        }
        let (mut x, mut y, mut shelf_h) = self.shelf;
        if x + w > ATLAS {
            (x, y, shelf_h) = (0, y + shelf_h, 0);
        }
        if y + h > ATLAS {
            // Full: start again (glyphs of the frame being drawn are
            // uploaded again as they are met).
            self.glyphs.clear();
            (x, y, shelf_h) = (0, 0, 0);
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.atlas,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &mask.coverage,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let r = [x, y, w, h];
        self.glyphs.insert(key, r);
        self.shelf = (x + w + 1, y, shelf_h.max(h + 1));
        Some(r)
    }

    /// A texture of premultiplied RGBA pixels.
    fn upload(&self, data: &[u8], w: u32, h: u32) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("image"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }
}

/// 8-bit RGBA without sRGB conversion: blending on the stored values, as
/// the CPU rasteriser blends.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Records one frame's commands.
struct Recorder<'a> {
    raster: &'a mut GpuRaster,
    fonts: &'a FontContext,
    width: u32,
    height: u32,
    targets: Vec<Target>,
    layers: Vec<Layer>,
    /// Image and patch textures used this frame.
    textures: Vec<wgpu::TextureView>,
    /// Edges of the frame's paths.
    edges: Vec<[f32; 4]>,
}

/// A group being recorded, and what restores its parent.
struct Open {
    group: Group,
    clips: Vec<Clip>,
}

impl Recorder<'_> {
    #[allow(clippy::cast_precision_loss)]
    fn canvas_rect(&self) -> RectF {
        self.targets.last().map_or_else(|| canvas(self.width, self.height), |t| t.limit)
    }

    fn pass(&mut self, pass: &Pass<'_>) {
        let k = pass.scale;
        let mut clips: Vec<Clip> = pass.clip.map(|r| vec![Clip { rect: r, round: None }]).unwrap_or_default();
        let mut open: Vec<Open> = Vec::new();
        let mut fixed = 0u32;
        // Offsets in effect, and whether each is a sticky one.
        let mut offsets: Vec<(f32, f32, bool)> = Vec::new();
        let (mut ox, mut oy) = (0.0f32, 0.0f32);
        // Offsets nested in a group, to pop with it: a pop of the offset
        // pushes `PopOffset`, matching each push in list order.
        for item in &pass.list.items {
            let (ex, ey) = (pass.dx + ox, oy + if fixed > 0 { pass.dy } else { pass.dy - pass.scroll_y });
            match item {
                DisplayItem::PushFixed => fixed += 1,
                DisplayItem::PopFixed => fixed = fixed.saturating_sub(1),
                DisplayItem::PushOffset { dx, dy } => {
                    offsets.push((*dx, *dy, false));
                    ox += dx;
                    oy += dy;
                }
                DisplayItem::PopOffset => {
                    if let Some((x, y, _)) = offsets.pop() {
                        ox -= x;
                        oy -= y;
                    }
                }
                DisplayItem::PushSticky(c) => {
                    #[allow(clippy::cast_precision_loss)]
                    let (w, h) = (self.width as f32 / k - pass.dx, self.height as f32 / k - pass.dy);
                    let (sx, sy) = c.offset(RectF::new(0.0, pass.scroll_y, w, h));
                    offsets.push((sx, sy, true));
                    ox += sx;
                    oy += sy;
                }
                DisplayItem::PushClip(r) => {
                    let rect = RectF::new((r.x + ex) * k, (r.y + ey) * k, r.w * k, r.h * k);
                    push_clip(&mut clips, rect, None);
                }
                DisplayItem::PushClipRRect(rr) => {
                    let d = rr.to_device(ex, ey, k);
                    push_clip(&mut clips, d.rect, (!d.is_rect()).then_some(d));
                }
                DisplayItem::PopClip => {
                    clips.pop();
                }
                DisplayItem::PushOpacity(a) => {
                    open.push(Open { group: Group::Opacity(*a), clips: clips.clone() });
                    let limit = self.canvas_rect();
                    self.targets.push(Target { cmds: Vec::new(), drawn: None, limit });
                }
                DisplayItem::PushMask(layers) => {
                    // The mask's pixels as the CPU path makes them.
                    let mask = Canvas::mask_pixels(layers, ex, ey, k, self.width, self.height);
                    open.push(Open { group: Group::Mask(mask), clips: clips.clone() });
                    let limit = self.canvas_rect();
                    self.targets.push(Target { cmds: Vec::new(), drawn: None, limit });
                }
                DisplayItem::PushTransform(m) => {
                    // As the CPU path: content drawn untransformed, then
                    // composited with k·(M·(q/k − d) + d).
                    let [a, b, c, d, e, f] = *m;
                    let t = [a, b, c, d, k * (e - a * ex - c * ey + ex), k * (f - b * ex - d * ey + ey)];
                    let outer = std::mem::take(&mut clips);
                    // What lands in the parent's view: its preimage.
                    let limit = inverse_bounds(t, clip_state(&outer, self.canvas_rect()).0);
                    open.push(Open { group: Group::Transform(t, outer.clone()), clips: outer });
                    self.targets.push(Target { cmds: Vec::new(), drawn: None, limit });
                }
                DisplayItem::PopOpacity | DisplayItem::PopTransform | DisplayItem::PopMask => {
                    if let Some(o) = open.pop() {
                        clips = o.clips.clone();
                        self.finish_group(o.group, &clips);
                    }
                }
                // Content of the other layer.
                _ if pass.layer != Layering::All && (fixed > 0 || offsets.iter().any(|o| o.2)) != (pass.layer == Layering::Overlay) => {}
                DisplayItem::Embed { id, rect } => match pass.embed {
                    Some(paint) => {
                        let area = RectF::new(rect.x + ex, rect.y + ey, rect.w, rect.h);
                        let device = RectF::new(area.x * k, area.y * k, area.w * k, area.h * k);
                        let (clip, round) = clip_state(&clips, self.canvas_rect());
                        let visible = device.intersect(&clip);
                        // Not in a group: its compositing a hole cannot
                        // pass through.
                        let holes = pass.video_holes && self.targets.len() == 1;
                        self.patch_with(visible, k, pixel_area(clip), round, "Embed", holes, |c, ox, oy| {
                            paint(c, *id, RectF::new(area.x - ox, area.y - oy, area.w, area.h));
                        });
                    }
                    None => self.raster.stats.embeds += 1,
                },
                _ => self.draw(item, ex, ey, k, &clips),
            }
        }
        while let Some(o) = open.pop() {
            clips = o.clips.clone();
            self.finish_group(o.group, &clips);
        }
    }

    /// Pops the group being recorded into a layer, and composites it into
    /// its parent.
    fn finish_group(&mut self, group: Group, parent_clips: &[Clip]) {
        let Some(mut t) = self.targets.pop() else { return };
        let Some(drawn) = t.drawn else { return };
        let mut area = pixel_area(drawn.intersect(&t.limit));
        if area[2] <= area[0] || area[3] <= area[1] {
            return;
        }
        // Within what a texture can be.
        area[2] = area[2].min(area[0] + 8192);
        area[3] = area[3].min(area[1] + 8192);
        #[allow(clippy::cast_precision_loss)]
        let rect = [area[0] as f32, area[1] as f32, area[2] as f32, area[3] as f32];
        if let Group::Mask(mask) = &group {
            // What the layer drew stays as much as the mask's alpha says,
            // nothing outside it: the mask texture has a transparent
            // border, which clamping repeats beyond its edge.
            let Some((m, mx, my)) = mask else { return };
            let (w, h) = (m.width() + 2, m.height() + 2);
            let mut padded = vec![0u8; (w * h * 4) as usize];
            for (y, row) in m.data().chunks((m.width() * 4) as usize).enumerate() {
                let at = ((y + 1) * w as usize + 1) * 4;
                padded[at..at + row.len()].copy_from_slice(row);
            }
            let (_, view) = self.raster.upload(&padded, w, h);
            self.textures.push(view);
            #[allow(clippy::cast_precision_loss)]
            let (ox, oy, fw, fh) = (*mx as f32 - 1.0, *my as f32 - 1.0, w as f32, h as f32);
            let uv = [(rect[0] - ox) / fw, (rect[1] - oy) / fh, (rect[2] - ox) / fw, (rect[3] - oy) / fh];
            t.cmds.push(Cmd::Quad {
                tex: Tex::Image(self.textures.len() - 1),
                linear: false,
                quad: quad_instance(rect, IDENTITY, uv, [1.0; 4], false, None),
                scissor: area,
                blend: Blend::Keep,
            });
        }
        let index = self.layers.len();
        self.layers.push(Layer { cmds: t.cmds, area });
        self.raster.stats.layers += 1;
        let (m, alpha, clips, linear): ([f32; 6], f32, &[Clip], bool) = match &group {
            Group::Opacity(a) => (IDENTITY, *a, &[], false),
            Group::Mask(_) => (IDENTITY, 1.0, &[], false),
            Group::Transform(m, outer) => {
                let whole = m[0] == 1.0 && m[1] == 0.0 && m[2] == 0.0 && m[3] == 1.0 && m[4].fract() == 0.0 && m[5].fract() == 0.0;
                (*m, 1.0, outer.as_slice(), !whole)
            }
        };
        let _ = parent_clips;
        let (scissor, round) = clip_state(clips, self.canvas_rect());
        // Where the composited layer lands: its corners mapped.
        let mapped = map_bounds(m, RectF::new(rect[0], rect[1], rect[2] - rect[0], rect[3] - rect[1]));
        let quad = quad_instance(rect, m, [0.0, 0.0, 1.0, 1.0], [alpha, alpha, alpha, alpha], false, round);
        self.push(
            Cmd::Quad { tex: Tex::Layer(index), linear, quad, scissor: pixel_area(scissor), blend: Blend::Over },
            mapped.intersect(&scissor),
        );
    }

    fn push(&mut self, cmd: Cmd, bounds: RectF) {
        if bounds.w <= 0.0 || bounds.h <= 0.0 {
            return;
        }
        if let Some(t) = self.targets.last_mut() {
            t.cmds.push(cmd);
            t.drawn = Some(t.drawn.map_or(bounds, |d| d.union(&bounds)));
        }
    }

    fn draw(&mut self, item: &DisplayItem, ex: f32, ey: f32, k: f32, clips: &[Clip]) {
        let (clip, round) = clip_state(clips, self.canvas_rect());
        let Some(bounds) = Canvas::device_bounds(item, ex, ey, k) else { return };
        let visible = bounds.intersect(&clip);
        if visible.w <= 0.0 || visible.h <= 0.0 {
            return;
        }
        let scissor = pixel_area(clip);
        let shape = |outer: RRect, inner: Option<RRect>, color: Color| -> ShapeInstance {
            let (o, orx, ory) = rrect_parts(&outer);
            let (i, irx, iry) = inner.as_ref().map_or(([0.0; 4], [0.0; 4], [0.0; 4]), rrect_parts);
            let (c, crx, cry) = round.as_ref().map_or(([0.0; 4], [0.0; 4], [0.0; 4]), rrect_parts);
            ShapeInstance {
                bounds: [visible.x.floor(), visible.y.floor(), (visible.x + visible.w).ceil(), (visible.y + visible.h).ceil()],
                color: premul(color),
                outer: o,
                outer_rx: orx,
                outer_ry: ory,
                inner: i,
                inner_rx: irx,
                inner_ry: iry,
                clip: c,
                clip_rx: crx,
                clip_ry: cry,
                flags: [f32::from(u8::from(inner.is_some())), f32::from(u8::from(round.is_some())), 0.0, 0.0],
            }
        };
        let dev = |r: &RectF| RectF::new((r.x + ex) * k, (r.y + ey) * k, r.w * k, r.h * k);
        let native = match item {
            DisplayItem::FillRect { rect, color } => Some(shape(RRect::new(dev(rect), [(0.0, 0.0); 4]), None, *color)),
            DisplayItem::FillRoundedRect { rect, radius, color } => {
                Some(shape(RRect::new(*rect, [(*radius, *radius); 4]).to_device(ex, ey, k), None, *color))
            }
            DisplayItem::FillRRect { rrect, color } => Some(shape(rrect.to_device(ex, ey, k), None, *color)),
            DisplayItem::FillCircle { cx, cy, r, color } => {
                Some(shape(RRect::new(RectF::new(cx - r, cy - r, 2.0 * r, 2.0 * r), [(*r, *r); 4]).to_device(ex, ey, k), None, *color))
            }
            DisplayItem::FillRing { outer, inner, color, wedge: None } => {
                let i = inner.to_device(ex, ey, k);
                Some(shape(outer.to_device(ex, ey, k), (i.rect.w > 0.0 && i.rect.h > 0.0).then_some(i), *color))
            }
            _ => None,
        };
        if let Some(s) = native {
            self.raster.stats.native += 1;
            self.push(Cmd::Shape(s, scissor), visible);
            return;
        }
        if let Some(fill) = Canvas::item_fill(item, ex, ey, k) {
            self.path(&fill, visible, scissor, round);
            return;
        }
        match item {
            DisplayItem::Glyphs { glyphs, size, color } => self.glyphs(glyphs, *size * k, *color, ex, ey, k, scissor, round, clip),
            DisplayItem::Image { rect, bitmap } => self.image(dev(rect), bitmap, scissor, round, clip),
            _ => self.patch(item, ex, ey, k, visible, scissor, round),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn glyphs(
        &mut self,
        glyphs: &[PositionedGlyph],
        size: f32,
        color: Color,
        ex: f32,
        ey: f32,
        k: f32,
        scissor: Px,
        round: Option<RRect>,
        clip: RectF,
    ) {
        if color.a == 0 {
            return;
        }
        self.raster.stats.native += 1;
        let tint = premul(color);
        for g in glyphs {
            let at = PositionedGlyph { x: (g.x + ex) * k, y: (g.y + ey) * k, ..*g };
            let Some((key, mask, (x, y))) = glyph_cache::glyph_mask(self.fonts, &at, size) else { continue };
            if let Some(color) = &mask.color {
                // A colour glyph (emoji): its pixels as an image, faded by
                // the text colour's alpha (as the CPU path draws it).
                let index = self.texture(ImageSource::Scaled(Arc::clone(color)), mask.width, mask.height);
                #[allow(clippy::cast_precision_loss)]
                let rect = [x as f32, y as f32, (x + mask.width as i32) as f32, (y + mask.height as i32) as f32];
                let bounds = RectF::new(rect[0], rect[1], rect[2] - rect[0], rect[3] - rect[1]).intersect(&clip);
                self.push(
                    Cmd::Quad {
                        tex: Tex::Image(index),
                        linear: false,
                        quad: quad_instance(rect, IDENTITY, [0.0, 0.0, 1.0, 1.0], [tint[3]; 4], false, round),
                        scissor,
                        blend: Blend::Over,
                    },
                    bounds,
                );
                continue;
            }
            let Some([ax, ay, w, h]) = self.raster.atlas_glyph(key, &mask) else { continue };
            #[allow(clippy::cast_precision_loss)]
            let rect = [x as f32, y as f32, (x + w as i32) as f32, (y + h as i32) as f32];
            #[allow(clippy::cast_precision_loss)]
            let a = ATLAS as f32;
            #[allow(clippy::cast_precision_loss)]
            let uv = [ax as f32 / a, ay as f32 / a, (ax + w) as f32 / a, (ay + h) as f32 / a];
            let bounds = RectF::new(rect[0], rect[1], rect[2] - rect[0], rect[3] - rect[1]).intersect(&clip);
            self.push(
                Cmd::Quad {
                    tex: Tex::Atlas,
                    linear: false,
                    quad: quad_instance(rect, IDENTITY, uv, tint, true, round),
                    scissor,
                    blend: Blend::Over,
                },
                bounds,
            );
        }
    }

    fn image(&mut self, dst: RectF, bitmap: &Arc<chrominos_gfx::Bitmap>, scissor: Px, round: Option<RRect>, clip: RectF) {
        #[allow(clippy::cast_precision_loss)]
        let (bw, bh) = (bitmap.width() as f32, bitmap.height() as f32);
        if dst.w <= 0.0 || dst.h <= 0.0 || bw == 0.0 || bh == 0.0 {
            return;
        }
        self.raster.stats.native += 1;
        let unscaled = (dst.w / bw - 1.0).abs() < 1e-4 && (dst.h / bh - 1.0).abs() < 1e-4;
        let snapped = dst.snapped();
        // As the CPU path: an unscaled image sampled nearest; a scaled one
        // from its copy scaled to the snapped size; else resampled.
        let (rect, index, linear) = if !unscaled && snapped.w >= 1.0 && snapped.h >= 1.0 && snapped.w * snapped.h <= 4_000_000.0 {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let (w, h) = (snapped.w.round() as u32, snapped.h.round() as u32);
            let Some(scaled) = bitmap.scaled_to(w, h) else { return };
            let index = self.texture(ImageSource::Scaled(scaled), w, h);
            (snapped, index, false)
        } else {
            let index = self.texture(ImageSource::Bitmap(Arc::clone(bitmap)), bitmap.width(), bitmap.height());
            (dst, index, !unscaled)
        };
        let r = [rect.x, rect.y, rect.x + rect.w, rect.y + rect.h];
        self.push(
            Cmd::Quad {
                tex: Tex::Image(index),
                linear,
                quad: quad_instance(r, IDENTITY, [0.0, 0.0, 1.0, 1.0], [1.0; 4], false, round),
                scissor,
                blend: Blend::Over,
            },
            rect.intersect(&clip),
        );
    }

    /// Fills a path over `visible` (device px).
    fn path(&mut self, fill: &chrominos_gfx::PathFill, visible: RectF, scissor: Px, round: Option<RRect>) {
        if fill.color.a == 0 {
            return;
        }
        let mut visible = visible;
        if let Some(w) = &fill.wedge {
            let b = w.bounds();
            visible = visible.intersect(&RectF::new(b.left() - 1.0, b.top() - 1.0, b.width() + 2.0, b.height() + 2.0));
        }
        if visible.w <= 0.0 || visible.h <= 0.0 {
            return;
        }
        self.raster.stats.native += 1;
        let first = self.edges.len();
        flatten(&fill.path, &mut self.edges);
        let n = self.edges.len() - first;
        let wfirst = self.edges.len();
        if let Some(w) = &fill.wedge {
            flatten(w, &mut self.edges);
        }
        let wn = self.edges.len() - wfirst;
        let (c, crx, cry) = round.as_ref().map_or(([0.0; 4], [0.0; 4], [0.0; 4]), rrect_parts);
        #[allow(clippy::cast_precision_loss)]
        let instance = PathInstance {
            bounds: [visible.x.floor(), visible.y.floor(), (visible.x + visible.w).ceil(), (visible.y + visible.h).ceil()],
            color: premul(fill.color),
            clip: c,
            clip_rx: crx,
            clip_ry: cry,
            range: [first as f32, n as f32, wfirst as f32, wn as f32],
            flags: [
                f32::from(u8::from(fill.even_odd)),
                f32::from(u8::from(round.is_some())),
                f32::from(u8::from(fill.wedge.is_some())),
                0.0,
            ],
        };
        self.push(Cmd::Path(instance, scissor), visible);
    }

    /// The frame's texture of an image, made or reused.
    fn texture(&mut self, source: ImageSource, w: u32, h: u32) -> usize {
        let key = match &source {
            ImageSource::Bitmap(b) => Arc::as_ptr(b) as usize,
            ImageSource::Scaled(p) => Arc::as_ptr(p) as usize,
        };
        let now = self.raster.frame_no;
        let view = if let Some(e) = self.raster.images.get_mut(&key) {
            e.3 = now;
            e.2.clone()
        } else {
            // The pixels only for an upload: a texture kept does without
            // the bitmap's decoded pixels.
            let (t, v) = match &source {
                ImageSource::Bitmap(b) => self.raster.upload(&b.premultiplied(), w, h),
                ImageSource::Scaled(p) => self.raster.upload(p.data(), w, h),
            };
            self.raster.images.insert(key, (source, t, v.clone(), now));
            v
        };
        self.textures.push(view);
        self.textures.len() - 1
    }

    /// Draws `item` with the CPU rasteriser into a patch over `visible`,
    /// composited like an image.
    #[allow(clippy::too_many_arguments)]
    fn patch(&mut self, item: &DisplayItem, ex: f32, ey: f32, k: f32, visible: RectF, scissor: Px, round: Option<RRect>) {
        let area = pixel_area(visible);
        let at = [ex.to_bits(), ey.to_bits(), k.to_bits()];
        let now = self.raster.frame_no;
        // Drawn before, the same at the same place: its pixels are too.
        if let Some(p) = self.raster.patches.get_mut(&area).and_then(|l| l.iter_mut().find(|p| p.at == at && p.item == *item)) {
            p.used = now;
            let view = p.view.clone();
            *self.raster.stats.fallback.entry(kind(item)).or_default() += 1;
            self.textures.push(view);
            #[allow(clippy::cast_precision_loss)]
            let rect = [area[0] as f32, area[1] as f32, area[2] as f32, area[3] as f32];
            self.push(
                Cmd::Quad {
                    tex: Tex::Image(self.textures.len() - 1),
                    linear: false,
                    quad: quad_instance(rect, IDENTITY, [0.0, 0.0, 1.0, 1.0], [1.0; 4], false, round),
                    scissor,
                    blend: Blend::Over,
                },
                visible,
            );
            return;
        }
        let fonts = self.fonts;
        let before = self.textures.len();
        self.patch_with(visible, k, scissor, round, kind(item), false, |canvas, ox, oy| {
            let mut one = DisplayList::default();
            one.push(item.clone());
            canvas.draw_display_list(&one, fonts, ex - ox, ey - oy);
        });
        // The patch drawn, if it was: the frame's one new texture.
        if let Some(view) = self.textures.get(before).filter(|_| self.textures.len() == before + 1) {
            let list = self.raster.patches.entry(area).or_default();
            if list.len() < 4 {
                list.push(Patch { item: item.clone(), at, view: view.clone(), used: now });
            }
        }
    }

    /// Draws with the CPU rasteriser into a patch over `visible` (device
    /// px) and composites it like an image. `paint` gets the patch, at
    /// scale `k`, and the CSS position of its top left. With `holes`, the
    /// video holes it leaves are erased from the frame under it.
    #[allow(clippy::too_many_arguments)]
    fn patch_with(
        &mut self,
        visible: RectF,
        k: f32,
        scissor: Px,
        round: Option<RRect>,
        what: &'static str,
        holes: bool,
        paint: impl FnOnce(&mut Canvas, f32, f32),
    ) {
        let area = pixel_area(visible);
        let (w, h) = ((area[2] - area[0]).max(0).unsigned_abs(), (area[3] - area[1]).max(0).unsigned_abs());
        if w == 0 || h == 0 {
            return;
        }
        *self.raster.stats.fallback.entry(what).or_default() += 1;
        let Ok(mut canvas) = Canvas::new(w, h) else { return };
        canvas.set_scale(k);
        canvas.set_video_holes(holes);
        #[allow(clippy::cast_precision_loss)]
        paint(&mut canvas, area[0] as f32 / k, area[1] as f32 / k);
        #[allow(clippy::cast_precision_loss)]
        let (ax, ay) = (area[0] as f32, area[1] as f32);
        for mut hole in canvas.take_video_holes() {
            hole.frame.x += ax;
            hole.frame.y += ay;
            hole.clip.x += ax;
            hole.clip.y += ay;
            let r = hole.frame.intersect(&hole.clip);
            let rect = [r.x, r.y, r.x + r.w, r.y + r.h];
            // Erased through a rounded clip's shape, as the CPU path does.
            self.push(
                Cmd::Quad {
                    tex: Tex::White,
                    linear: false,
                    quad: quad_instance(rect, IDENTITY, [0.0, 0.0, 1.0, 1.0], [1.0; 4], false, round),
                    scissor,
                    blend: Blend::Erase,
                },
                r,
            );
            self.raster.holes.retain(|h| h.id != hole.id);
            self.raster.holes.push(hole);
        }
        let (_, view) = self.raster.upload(canvas.data(), w, h);
        self.textures.push(view);
        let index = self.textures.len() - 1;
        #[allow(clippy::cast_precision_loss)]
        let rect = [area[0] as f32, area[1] as f32, area[2] as f32, area[3] as f32];
        self.push(
            Cmd::Quad {
                tex: Tex::Image(index),
                linear: false,
                quad: quad_instance(rect, IDENTITY, [0.0, 0.0, 1.0, 1.0], [1.0; 4], false, round),
                scissor,
                blend: Blend::Over,
            },
            visible,
        );
    }
}

const IDENTITY: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Appends the line segments of `path`, its curves flattened to within
/// about a tenth of a pixel and each contour closed (a fill closes them).
fn flatten(path: &tiny_skia::Path, out: &mut Vec<[f32; 4]>) {
    use tiny_skia::PathSegment;
    const TOLERANCE: f32 = 0.1;
    let mut start = (0.0f32, 0.0f32);
    let mut at = start;
    let line = |out: &mut Vec<[f32; 4]>, a: (f32, f32), b: (f32, f32)| {
        // Horizontal edges cross no sample row.
        if a.1 != b.1 {
            out.push([a.0, a.1, b.0, b.1]);
        }
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
    let steps = |dd: f32| (dd.sqrt().ceil() as u32).clamp(1, 64);
    for seg in path.segments() {
        match seg {
            PathSegment::MoveTo(p) => {
                if at != start {
                    line(out, at, start);
                }
                start = (p.x, p.y);
                at = start;
            }
            PathSegment::LineTo(p) => {
                line(out, at, (p.x, p.y));
                at = (p.x, p.y);
            }
            PathSegment::QuadTo(c, p) => {
                let (p0, p1, p2) = (at, (c.x, c.y), (p.x, p.y));
                let dd = ((p0.0 - 2.0 * p1.0 + p2.0).hypot(p0.1 - 2.0 * p1.1 + p2.1)) / (8.0 * TOLERANCE);
                let n = steps(dd * 4.0);
                for i in 1..=n {
                    #[allow(clippy::cast_precision_loss)]
                    let t = i as f32 / n as f32;
                    let u = 1.0 - t;
                    let q = (u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0, u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1);
                    line(out, at, q);
                    at = q;
                }
            }
            PathSegment::CubicTo(c1, c2, p) => {
                let (p0, p1, p2, p3) = (at, (c1.x, c1.y), (c2.x, c2.y), (p.x, p.y));
                let d1 = (p0.0 - 2.0 * p1.0 + p2.0).hypot(p0.1 - 2.0 * p1.1 + p2.1);
                let d2 = (p1.0 - 2.0 * p2.0 + p3.0).hypot(p1.1 - 2.0 * p2.1 + p3.1);
                let n = steps(3.0 * d1.max(d2) / (4.0 * TOLERANCE));
                for i in 1..=n {
                    #[allow(clippy::cast_precision_loss)]
                    let t = i as f32 / n as f32;
                    let u = 1.0 - t;
                    let (a, b, cc, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    let q = (a * p0.0 + b * p1.0 + cc * p2.0 + d * p3.0, a * p0.1 + b * p1.1 + cc * p2.1 + d * p3.1);
                    line(out, at, q);
                    at = q;
                }
            }
            PathSegment::Close => {
                line(out, at, start);
                at = start;
            }
        }
    }
    if at != start {
        line(out, at, start);
    }
}

fn push_clip(clips: &mut Vec<Clip>, rect: RectF, round: Option<RRect>) {
    let rect = clips.last().map_or(rect, |c| c.rect.intersect(&rect));
    // The innermost rounded clip applies (one in the shader).
    let round = round.or_else(|| clips.last().and_then(|c| c.round));
    clips.push(Clip { rect, round });
}

/// The clip rectangle in effect (within the canvas) and its rounded shape.
fn clip_state(clips: &[Clip], canvas: RectF) -> (RectF, Option<RRect>) {
    clips.last().map_or((canvas, None), |c| (c.rect.intersect(&canvas), c.round))
}

/// A rectangle of device pixels, `[x0, y0, x1, y1)`; in a layer's
/// target, before its origin too.
type Px = [i32; 4];

/// The signed form of a rectangle of frame pixels.
fn px(r: [u32; 4]) -> Px {
    r.map(|v| i32::try_from(v).unwrap_or(i32::MAX))
}

/// Whole device pixels covering `r`: x0, y0, x1, y1.
fn pixel_area(r: RectF) -> Px {
    if r.w <= 0.0 || r.h <= 0.0 {
        return [0; 4];
    }
    #[allow(clippy::cast_possible_truncation)]
    let px = |v: f32| v.clamp(-1.0e9, 1.0e9) as i32;
    [px(r.x.floor()), px(r.y.floor()), px((r.x + r.w).ceil()), px((r.y + r.h).ceil())]
}

/// A `width`×`height` canvas's rectangle.
#[allow(clippy::cast_precision_loss)]
fn canvas(width: u32, height: u32) -> RectF {
    RectF::new(0.0, 0.0, width as f32, height as f32)
}

/// The bounds of what `m` maps into `r`, two pixels more (filtering);
/// empty for a map that is not invertible.
fn inverse_bounds(m: [f32; 6], r: RectF) -> RectF {
    let [a, b, c, d, e, f] = m;
    let det = a * d - b * c;
    if det.abs() < 1e-9 || r.w <= 0.0 || r.h <= 0.0 {
        return RectF::new(0.0, 0.0, 0.0, 0.0);
    }
    let inv = [d / det, -b / det, -c / det, a / det, (c * f - d * e) / det, (b * e - a * f) / det];
    let p = map_bounds(inv, r);
    RectF::new(p.x - 1.0, p.y - 1.0, p.w + 2.0, p.h + 2.0)
}

fn map_bounds(m: [f32; 6], r: RectF) -> RectF {
    let [a, b, c, d, e, f] = m;
    let pts = [(r.x, r.y), (r.x + r.w, r.y), (r.x, r.y + r.h), (r.x + r.w, r.y + r.h)].map(|(x, y)| (a * x + c * y + e, b * x + d * y + f));
    let (x0, x1) = pts.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p.0), hi.max(p.0)));
    let (y0, y1) = pts.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p.1), hi.max(p.1)));
    RectF::new(x0 - 1.0, y0 - 1.0, x1 - x0 + 2.0, y1 - y0 + 2.0)
}

/// A shape filling `rect` with `color`, unclipped.
fn fill_shape(rect: RectF, color: Color) -> ShapeInstance {
    let r = [rect.x, rect.y, rect.x + rect.w, rect.y + rect.h];
    ShapeInstance {
        bounds: r,
        color: premul(color),
        outer: r,
        outer_rx: [0.0; 4],
        outer_ry: [0.0; 4],
        inner: [0.0; 4],
        inner_rx: [0.0; 4],
        inner_ry: [0.0; 4],
        clip: [0.0; 4],
        clip_rx: [0.0; 4],
        clip_ry: [0.0; 4],
        flags: [0.0; 4],
    }
}

fn rrect_parts(r: &RRect) -> ([f32; 4], [f32; 4], [f32; 4]) {
    let q = r.rect;
    let [tl, tr, br, bl] = r.radii;
    ([q.x, q.y, q.x + q.w, q.y + q.h], [tl.0, tr.0, br.0, bl.0], [tl.1, tr.1, br.1, bl.1])
}

fn premul(c: Color) -> [f32; 4] {
    let a = f32::from(c.a) / 255.0;
    [f32::from(c.r) / 255.0 * a, f32::from(c.g) / 255.0 * a, f32::from(c.b) / 255.0 * a, a]
}

fn quad_instance(rect: [f32; 4], m: [f32; 6], uv: [f32; 4], color: [f32; 4], mask: bool, round: Option<RRect>) -> QuadInstance {
    let (c, crx, cry) = round.as_ref().map_or(([0.0; 4], [0.0; 4], [0.0; 4]), rrect_parts);
    QuadInstance {
        rect,
        m0: [m[0], m[1], m[2], m[3]],
        m1: [m[4], m[5], 0.0, 0.0],
        uv,
        color,
        clip: c,
        clip_rx: crx,
        clip_ry: cry,
        flags: [f32::from(u8::from(mask)), f32::from(u8::from(round.is_some())), 0.0, 0.0],
    }
}

fn kind(item: &DisplayItem) -> &'static str {
    match item {
        DisplayItem::FillRect { .. } => "FillRect",
        DisplayItem::FillRoundedRect { .. } => "FillRoundedRect",
        DisplayItem::StrokeRoundedRect { .. } => "StrokeRoundedRect",
        DisplayItem::FillCircle { .. } => "FillCircle",
        DisplayItem::FillPolygon { .. } => "FillPolygon",
        DisplayItem::StrokePolyline { .. } => "StrokePolyline",
        DisplayItem::Glyphs { .. } => "Glyphs",
        DisplayItem::Image { .. } => "Image",
        DisplayItem::ImageTiles { .. } => "ImageTiles",
        DisplayItem::FillRRect { .. } => "FillRRect",
        DisplayItem::FillGradient { .. } => "FillGradient",
        DisplayItem::FillRing { .. } => "FillRing (wedge)",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrominos_gfx::damage;

    /// The CPU rasteriser's pixels for `list`.
    fn cpu(list: &DisplayList, w: u32, h: u32, scale: f32) -> Vec<u8> {
        let mut c = Canvas::new(w, h).unwrap();
        c.set_scale(scale);
        c.clear(Color::WHITE);
        c.draw_display_list(list, FontContext::global(), 0.0, 0.0);
        c.data().to_vec()
    }

    /// Pixels differing by more than `tolerance` in any channel.
    fn where_differ(a: &[u8], b: &[u8], w: usize) -> Vec<(usize, usize, [u8; 4], [u8; 4])> {
        a.chunks(4)
            .zip(b.chunks(4))
            .enumerate()
            .filter(|(_, (x, y))| x != y)
            .map(|(i, (x, y))| (i % w, i / w, x.try_into().unwrap(), y.try_into().unwrap()))
            .take(8)
            .collect()
    }

    fn differing(a: &[u8], b: &[u8], tolerance: u8) -> usize {
        a.chunks(4).zip(b.chunks(4)).filter(|(x, y)| x.iter().zip(y.iter()).any(|(p, q)| p.abs_diff(*q) > tolerance)).count()
    }

    /// A frame like a video site's: cards with rounded thumbnails, text
    /// and borders (`cargo test --release -p chrominos-gpu bench -- --ignored --nocapture`).
    #[test]
    #[ignore = "a benchmark"]
    fn bench() {
        let Some(mut gpu) = GpuRaster::new() else { return };
        let fonts = FontContext::global();
        let face = Some(fonts.select(&[chrominos_text::FamilyName::SansSerif], 400, false));
        let mut l = DisplayList::default();
        l.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, 1200.0, 860.0), color: Color::WHITE });
        let thumb =
            Arc::new(chrominos_gfx::Bitmap::from_rgba(320, 180, (0..320 * 180 * 4).map(|i| (i % 251) as u8 | 0x80).collect()).unwrap());
        for row in 0..12 {
            for col in 0..4 {
                let (x, y) = (20.0 + col as f32 * 290.0, 10.0 + row as f32 * 72.0);
                l.push(DisplayItem::FillRRect {
                    rrect: RRect::new(RectF::new(x, y, 280.0, 66.0), [(8.0, 8.0); 4]),
                    color: Color::rgb(242, 242, 242),
                });
                l.push(DisplayItem::PushClipRRect(RRect::new(RectF::new(x + 4.0, y + 4.0, 100.0, 56.0), [(6.0, 6.0); 4])));
                l.push(DisplayItem::Image { rect: RectF::new(x + 4.0, y + 4.0, 100.0, 56.25), bitmap: Arc::clone(&thumb) });
                l.push(DisplayItem::PopClip);
                if let Some(face) = face {
                    for line in 0..3 {
                        let glyphs = (0..24)
                            .map(|i| PositionedGlyph {
                                face,
                                glyph_id: 36 + ((i * 7 + line * 3 + row) % 40) as u16,
                                x: x + 110.0 + i as f32 * 6.6,
                                y: y + 16.0 + line as f32 * 16.0,
                            })
                            .collect();
                        l.push(DisplayItem::Glyphs { glyphs, size: 12.0, color: Color::rgb(15, 15, 15) });
                    }
                }
                l.push(DisplayItem::FillRect { rect: RectF::new(x, y + 66.0, 280.0, 1.0), color: Color::rgb(220, 220, 220) });
            }
        }
        let (w, h, k) = (2400, 1720, 2.0);
        let time = |f: &mut dyn FnMut()| {
            f();
            let mut t: Vec<u128> = (0..15)
                .map(|_| {
                    let s = std::time::Instant::now();
                    f();
                    s.elapsed().as_micros()
                })
                .collect();
            t.sort_unstable();
            t[t.len() / 2]
        };
        let mut c = Canvas::new(w, h).unwrap();
        c.set_scale(k);
        let cpu_us = time(&mut || {
            c.clear(Color::WHITE);
            c.draw_display_list(&l, fonts, 0.0, 0.0);
        });
        let gpu_us = time(&mut || {
            let _ = gpu.render(
                &[Pass {
                    list: &l,
                    scale: k,
                    dx: 0.0,
                    dy: 0.0,
                    scroll_y: 0.0,
                    clip: None,
                    embed: None,
                    video_holes: false,
                    layer: Layering::All,
                }],
                fonts,
                w,
                h,
                Color::WHITE,
            );
        });
        let g = gpu.render(
            &[Pass {
                list: &l,
                scale: k,
                dx: 0.0,
                dy: 0.0,
                scroll_y: 0.0,
                clip: None,
                embed: None,
                video_holes: false,
                layer: Layering::All,
            }],
            fonts,
            w,
            h,
            Color::WHITE,
        );
        eprintln!(
            "{} items: CPU {} us, GPU {} us (with read-back); {} px differ; {:?}",
            l.items.len(),
            cpu_us,
            gpu_us,
            differing(&g, c.data(), 24),
            gpu.stats()
        );
    }

    /// Drawn into a window's IOSurface, a frame has the pixels it has read
    /// back, and a video left as a hole is transparent there.
    #[cfg(target_os = "macos")]
    #[test]
    #[allow(unsafe_code)]
    fn frames_drawn_into_an_iosurface_match_those_read_back() {
        use objc2_core_foundation::{CFDictionary, CFNumber, CFString};
        use objc2_io_surface::{
            IOSurfaceLockOptions, IOSurfaceRef, kIOSurfaceBytesPerElement, kIOSurfaceHeight, kIOSurfacePixelFormat, kIOSurfaceWidth,
        };
        let Some(mut gpu) = GpuRaster::new() else { return };
        let (w, h) = (300u32, 200u32);
        let n = |v: u32| CFNumber::new_i32(i32::try_from(v).unwrap());
        let (cw, ch, bpe, fmt) = (n(w), n(h), n(4), CFNumber::new_i32(i32::from_be_bytes(*b"BGRA")));
        // SAFETY: constants exported by IOSurface.
        let keys: [&CFString; 4] = unsafe { [kIOSurfaceWidth, kIOSurfaceHeight, kIOSurfaceBytesPerElement, kIOSurfacePixelFormat] };
        let props = CFDictionary::<CFString, CFNumber>::from_slices(&keys, &[&*cw, &*ch, &*bpe, &*fmt]);
        // SAFETY: the documented keys, with number values.
        let io = unsafe { IOSurfaceRef::new(props.as_opaque()) }.unwrap();
        let target = gpu.iosurface_target(&io).expect("an IOSurface target");

        let mut l = DisplayList::default();
        l.push(DisplayItem::FillRect { rect: RectF::new(10.0, 10.0, 200.0, 120.0), color: Color::rgb(30, 120, 220) });
        l.push(DisplayItem::FillRRect {
            rrect: RRect::new(RectF::new(60.0, 40.0, 180.0, 140.0), [(20.0, 20.0); 4]),
            color: Color::rgba(250, 80, 20, 180),
        });
        l.push(DisplayItem::PushOpacity(0.5));
        l.push(DisplayItem::FillCircle { cx: 240.0, cy: 60.0, r: 40.0, color: Color::rgb(20, 160, 60) });
        l.push(DisplayItem::PopOpacity);
        l.push(DisplayItem::Embed { id: 7, rect: RectF::new(20.0, 140.0, 100.0, 50.0) });
        let embed = |c: &mut Canvas, id: usize, area: RectF| {
            if !c.punch_video_hole(id, area) {
                c.fill_rect(area, Color::BLACK);
            }
        };
        let pass = |holes| Pass {
            list: &l,
            scale: 1.0,
            dx: 0.0,
            dy: 0.0,
            scroll_y: 0.0,
            clip: None,
            embed: Some(&embed),
            video_holes: holes,
            layer: Layering::All,
        };
        let read = gpu.render(&[pass(false)], FontContext::global(), w, h, Color::WHITE);
        gpu.draw(&[pass(true)], FontContext::global(), w, h, Color::WHITE, None);
        gpu.copy_into(&target, None);
        assert_eq!(gpu.video_holes().len(), 1, "{:?}", gpu.video_holes());
        assert_eq!(gpu.video_holes()[0].frame, RectF::new(20.0, 140.0, 100.0, 50.0));

        // SAFETY: locked for reading, unlocked below.
        assert_eq!(unsafe { io.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut()) }, 0);
        let stride = io.bytes_per_row();
        // SAFETY: while locked, the base address holds `h` rows of `stride`.
        let px = unsafe { std::slice::from_raw_parts(io.base_address().as_ptr().cast::<u8>(), stride * h as usize) }.to_vec();
        // SAFETY: locked above.
        unsafe { io.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut()) };
        let at = |x: usize, y: usize| {
            let p = &px[y * stride + x * 4..][..4];
            [p[2], p[1], p[0], p[3]]
        };
        let mut differ = 0;
        for y in 0..h as usize {
            for x in 0..w as usize {
                let hole = (20..120).contains(&x) && (140..190).contains(&y);
                let want: [u8; 4] = if hole { [0; 4] } else { read[(y * w as usize + x) * 4..][..4].try_into().unwrap() };
                if at(x, y).iter().zip(want).any(|(a, b)| a.abs_diff(b) > 1) {
                    differ += 1;
                }
            }
        }
        assert_eq!(differ, 0);
        assert_eq!(&read[(150 * w as usize + 30) * 4..][..4], &[0, 0, 0, 255], "read back, the video is drawn");
    }

    /// Drawn again only where damaged, a frame has the pixels of one drawn
    /// whole.
    #[test]
    fn damaged_regions_drawn_again_match_a_whole_frame() {
        let Some(mut gpu) = GpuRaster::new() else { return };
        let frame = |x: f32, color: Color| {
            let mut l = DisplayList::default();
            l.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, 300.0, 200.0), color: Color::rgb(240, 240, 250) });
            l.push(DisplayItem::PushOpacity(0.6));
            l.push(DisplayItem::FillRRect { rrect: RRect::new(RectF::new(x, 30.0, 80.0, 60.0), [(14.0, 14.0); 4]), color });
            l.push(DisplayItem::PopOpacity);
            l.push(DisplayItem::FillPolygon {
                points: vec![(20.0, 150.0), (280.0, 120.0), (150.0, 190.0)],
                color: Color::rgb(20, 20, 120),
            });
            l
        };
        let (w, h, k) = (600, 400, 2.0);
        let pass = |l| Pass {
            list: l,
            scale: k,
            dx: 0.0,
            dy: 0.0,
            scroll_y: 0.0,
            clip: None,
            embed: None,
            video_holes: false,
            layer: Layering::All,
        };
        let (a, b) = (frame(20.0, Color::rgb(200, 40, 40)), frame(60.0, Color::rgb(40, 160, 40)));
        let whole = gpu.render(&[pass(&b)], FontContext::global(), w, h, Color::WHITE);
        gpu.draw(&[pass(&a)], FontContext::global(), w, h, Color::WHITE, None);
        // Where the rounded rectangle was and is, a pixel beyond.
        gpu.draw(&[pass(&b)], FontContext::global(), w, h, Color::WHITE, Some(&[[38, 58, 282, 182]]));
        let damaged = gpu.read_frame();
        assert_eq!(differing(&damaged, &whole, 0), 0);
    }

    /// A page drawn as tiles with its fixed content over them has the
    /// pixels of one drawn as one list, scrolled or not, before and after
    /// it changes (to a level of rounding: tiles place shapes from their
    /// own origin); a scroll draws only the tiles it brings into view.
    #[test]
    fn tiled_pages_match_pages_drawn_whole() {
        let Some(mut gpu) = GpuRaster::new() else { return };
        let page = |accent: Color| {
            let mut l = DisplayList::default();
            l.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, 300.0, 1200.0), color: Color::rgb(250, 250, 245) });
            for i in 0..12 {
                let y = 20.0 + i as f32 * 95.0;
                l.push(DisplayItem::FillRRect {
                    rrect: RRect::new(RectF::new(15.3, y, 260.0, 80.0), [(12.0, 12.0); 4]),
                    color: if i == 5 { accent } else { Color::rgb(60, 110, 200) },
                });
                l.push(DisplayItem::FillPolygon {
                    points: vec![(30.0, y + 10.0), (120.0, y + 70.0), (200.0, y + 15.0)],
                    color: Color::rgba(0, 0, 0, 120),
                });
            }
            l.push(DisplayItem::PushFixed);
            l.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, 300.0, 30.0), color: Color::rgba(20, 20, 20, 220) });
            l.push(DisplayItem::PopFixed);
            l
        };
        let (w, h, k) = (600u32, 500u32, 2.0f32);
        let clip = RectF::new(0.0, 0.0, w as f32, h as f32);
        let whole = |gpu: &mut GpuRaster, l: &DisplayList, scroll: f32| {
            gpu.render(
                &[Pass {
                    list: l,
                    scale: k,
                    dx: 0.0,
                    dy: 0.0,
                    scroll_y: scroll,
                    clip: Some(clip),
                    embed: None,
                    video_holes: false,
                    layer: Layering::All,
                }],
                FontContext::global(),
                w,
                h,
                Color::WHITE,
            )
        };
        let tiled = |gpu: &mut GpuRaster, l: &DisplayList, scroll: f32, invalid: Option<&[RectF]>| {
            let page =
                TiledPage { list: l, scale: k, origin: (0.0, 0.0), scroll_y: scroll, clip, embed: None, video_holes: false, invalid };
            let overlay = Pass {
                list: l,
                scale: k,
                dx: 0.0,
                dy: 0.0,
                scroll_y: scroll,
                clip: Some(clip),
                embed: None,
                video_holes: false,
                layer: Layering::Overlay,
            };
            gpu.draw_tiled(&page, &[overlay], FontContext::global(), w, h, Color::WHITE);
            (gpu.read_frame(), gpu.stats().tiles)
        };
        let a = page(Color::rgb(60, 110, 200));
        assert!(can_tile(&a));
        let (t0, n0) = tiled(&mut gpu, &a, 0.0, None);
        let w0 = whole(&mut gpu, &a, 0.0);
        assert_eq!(differing(&t0, &w0, 1), 0, "{:?}", where_differ(&t0, &w0, w as usize));
        assert_eq!(n0, 4, "two tiles across, one down, and the row below ahead");
        let (t1, n1) = tiled(&mut gpu, &a, 100.0, Some(&[]));
        assert_eq!(differing(&t1, &whole(&mut gpu, &a, 100.0), 1), 0);
        assert_eq!(n1, 2, "a scroll into the row drawn ahead draws the next row ahead");
        let b = page(Color::rgb(220, 60, 30));
        let changed = damage(&a, &b, 0.0, 0.0, 0.0, (300.0, 1.0e7)).unwrap();
        let (t2, n2) = tiled(&mut gpu, &b, 100.0, Some(&changed));
        assert_eq!(differing(&t2, &whole(&mut gpu, &b, 100.0), 1), 0);
        // The card changed lies in rows 1 (in view) and 2 (drawn ahead).
        assert_eq!(n2, 4, "{n2} tiles drawn again");
        // A rotated group across tile edges, its content partly in other
        // tiles before the rotation.
        let mut r = DisplayList::default();
        r.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, 300.0, 1200.0), color: Color::rgb(250, 250, 245) });
        let (cos, sin) = (0.8f32, 0.6f32);
        let (cx, cy) = (256.0f32, 256.0f32);
        r.push(DisplayItem::PushTransform([cos, sin, -sin, cos, cx - cos * cx + sin * cy, cy - sin * cx - cos * cy]));
        r.push(DisplayItem::FillRRect {
            rrect: RRect::new(RectF::new(196.0, 180.0, 120.0, 150.0), [(10.0, 10.0); 4]),
            color: Color::rgb(200, 60, 90),
        });
        r.push(DisplayItem::PopTransform);
        assert!(can_tile(&r));
        let (t3, _) = tiled(&mut gpu, &r, 0.0, None);
        let w3 = whole(&mut gpu, &r, 0.0);
        assert!(differing(&t3, &w3, 24) <= 4, "{:?}", where_differ(&t3, &w3, w as usize));
        let mut c = a.clone();
        c.push(DisplayItem::FillRect { rect: RectF::new(0.0, 500.0, 10.0, 10.0), color: Color::BLACK });
        assert!(!can_tile(&c), "scrolling content painted after fixed content");
    }

    #[test]
    fn shapes_layers_and_patches_match_the_cpu_rasteriser() {
        let Some(mut gpu) = GpuRaster::new() else {
            eprintln!("no GPU: skipped");
            return;
        };
        let mut l = DisplayList::default();
        l.push(DisplayItem::FillRect { rect: RectF::new(10.0, 10.0, 80.5, 40.25), color: Color::rgb(200, 30, 30) });
        l.push(DisplayItem::FillRRect {
            rrect: RRect::new(RectF::new(100.0, 10.0, 80.0, 50.0), [(12.0, 12.0), (4.0, 8.0), (20.0, 20.0), (0.0, 0.0)]),
            color: Color::rgb(30, 120, 200),
        });
        l.push(DisplayItem::PushOpacity(0.5));
        l.push(DisplayItem::FillRect { rect: RectF::new(40.0, 30.0, 100.0, 60.0), color: Color::rgb(0, 160, 0) });
        l.push(DisplayItem::PopOpacity);
        l.push(DisplayItem::PushClip(RectF::new(0.0, 100.0, 120.0, 40.0)));
        l.push(DisplayItem::FillPolygon { points: vec![(10.0, 95.0), (110.0, 100.0), (60.0, 150.0)], color: Color::BLACK });
        l.push(DisplayItem::PopClip);
        l.push(DisplayItem::FillRing {
            outer: RRect::new(RectF::new(140.0, 90.0, 50.0, 50.0), [(10.0, 10.0); 4]),
            inner: RRect::new(RectF::new(145.0, 95.0, 40.0, 40.0), [(5.0, 5.0); 4]),
            color: Color::rgb(90, 0, 90),
            wedge: None,
        });
        // Strokes (as outlines), a hairline (a patch) and a ring side cut
        // by a wedge, as a border of two colours is drawn.
        l.push(DisplayItem::StrokePolyline {
            points: vec![(10.0, 20.0), (60.0, 70.0), (90.0, 30.0)],
            width: 3.0,
            color: Color::rgb(220, 120, 0),
        });
        l.push(DisplayItem::StrokePolyline { points: vec![(10.0, 140.0), (190.0, 145.0)], width: 0.5, color: Color::BLACK });
        l.push(DisplayItem::StrokeRoundedRect {
            rect: RectF::new(20.0, 60.0, 60.0, 30.0),
            radius: 8.0,
            width: 2.0,
            color: Color::rgb(0, 90, 160),
        });
        l.push(DisplayItem::FillRing {
            outer: RRect::new(RectF::new(110.0, 60.0, 70.0, 26.0), [(6.0, 6.0); 4]),
            inner: RRect::new(RectF::new(116.0, 64.0, 58.0, 18.0), [(2.0, 2.0); 4]),
            color: Color::rgb(0, 140, 70),
            wedge: Some([(110.0, 60.0), (180.0, 60.0), (174.0, 64.0), (116.0, 64.0)]),
        });
        let (w, h, k) = (400, 300, 2.0);
        let pass =
            Pass { list: &l, scale: k, dx: 0.0, dy: 0.0, scroll_y: 0.0, clip: None, embed: None, video_holes: false, layer: Layering::All };
        let g = gpu.render(&[pass], FontContext::global(), w, h, Color::WHITE);
        let c = cpu(&l, w, h, k);
        let bad = differing(&g, &c, 24);
        eprintln!("{} on {}: {bad} px differ by more than 24; stats {:?}", gpu.adapter(), w * h, gpu.stats());
        assert!(bad < 200, "{bad} pixels differ");
        assert_eq!(gpu.stats().fallback.len(), 1, "only the hairline is a patch: {:?}", gpu.stats());
        assert_eq!(gpu.stats().fallback.get("StrokePolyline"), Some(&1));
    }
}
