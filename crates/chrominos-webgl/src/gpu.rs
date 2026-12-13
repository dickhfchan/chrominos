//! The process's GPU device for WebGL contexts.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static SETUP_NANOS: AtomicU64 = AtomicU64::new(0);

/// Time spent so far setting up GPU objects that are made once and kept:
/// the device, shader modules and pipelines. The script host leaves it out
/// of script time, as it does waits for the network or fonts: Chrome does
/// this work in its GPU process and compiles pipelines asynchronously.
pub fn setup_time() -> Duration {
    Duration::from_nanos(SETUP_NANOS.load(Ordering::Relaxed))
}

/// Runs `f`, counting its time as setup.
pub(crate) fn timed<T>(f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let r = f();
    SETUP_NANOS.fetch_add(u64::try_from(t.elapsed().as_nanos()).unwrap_or(u64::MAX), Ordering::Relaxed);
    r
}

/// A device shared by every WebGL context in the process.
pub struct Gpu {
    /// The device.
    pub device: wgpu::Device,
    /// Its queue.
    pub queue: wgpu::Queue,
    /// The adapter's description (`WEBGL_debug_renderer_info`).
    pub info: wgpu::AdapterInfo,
    /// Whether 32-bit float textures can be filtered.
    pub float32_filterable: bool,
    /// Whether 32-bit float render targets can be blended (`EXT_float_blend`).
    pub float32_blendable: bool,
}

/// The device, created on first use, or `None` without a GPU.
pub fn gpu() -> Option<&'static Gpu> {
    static GPU: OnceLock<Option<Gpu>> = OnceLock::new();
    GPU.get_or_init(|| timed(|| {
        if std::env::var_os("CHROMINOS_NO_WEBGL").is_some() {
            return None;
        }
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::from_env_or_default());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).ok()?;
        let wanted = wgpu::Features::FLOAT32_FILTERABLE | wgpu::Features::DEPTH32FLOAT_STENCIL8 | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
        let features = adapter.features() & wanted;
        let limits = adapter.limits();
        // Blending a float32 target is an adapter-specific format feature.
        let float32_blendable = features.contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
            && adapter.get_texture_format_features(wgpu::TextureFormat::Rgba32Float).flags.contains(wgpu::TextureFormatFeatureFlags::BLENDABLE);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("chrominos-webgl"),
            required_features: features,
            required_limits: limits,
            ..Default::default()
        }))
        .ok()?;
        // A validation error must not bring the page down: report it.
        device.on_uncaptured_error(std::sync::Arc::new(|e| eprintln!("[webgl] GPU error: {e}")));
        Some(Gpu { device, queue, info: adapter.get_info(), float32_filterable: features.contains(wgpu::Features::FLOAT32_FILTERABLE), float32_blendable })
    }))
    .as_ref()
}
