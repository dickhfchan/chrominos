//! WebGPU's enum strings, feature and limit names, and their wgpu values.

use wgpu::{AstcBlock, AstcChannel, Features, Limits, TextureFormat as F, VertexFormat as V};

const FORMATS: &[(&str, F)] = &[
    ("r8unorm", F::R8Unorm),
    ("r8snorm", F::R8Snorm),
    ("r8uint", F::R8Uint),
    ("r8sint", F::R8Sint),
    ("r16unorm", F::R16Unorm),
    ("r16snorm", F::R16Snorm),
    ("r16uint", F::R16Uint),
    ("r16sint", F::R16Sint),
    ("r16float", F::R16Float),
    ("rg8unorm", F::Rg8Unorm),
    ("rg8snorm", F::Rg8Snorm),
    ("rg8uint", F::Rg8Uint),
    ("rg8sint", F::Rg8Sint),
    ("r32uint", F::R32Uint),
    ("r32sint", F::R32Sint),
    ("r32float", F::R32Float),
    ("rg16unorm", F::Rg16Unorm),
    ("rg16snorm", F::Rg16Snorm),
    ("rg16uint", F::Rg16Uint),
    ("rg16sint", F::Rg16Sint),
    ("rg16float", F::Rg16Float),
    ("rgba8unorm", F::Rgba8Unorm),
    ("rgba8unorm-srgb", F::Rgba8UnormSrgb),
    ("rgba8snorm", F::Rgba8Snorm),
    ("rgba8uint", F::Rgba8Uint),
    ("rgba8sint", F::Rgba8Sint),
    ("bgra8unorm", F::Bgra8Unorm),
    ("bgra8unorm-srgb", F::Bgra8UnormSrgb),
    ("rgb9e5ufloat", F::Rgb9e5Ufloat),
    ("rgb10a2uint", F::Rgb10a2Uint),
    ("rgb10a2unorm", F::Rgb10a2Unorm),
    ("rg11b10ufloat", F::Rg11b10Ufloat),
    ("rg32uint", F::Rg32Uint),
    ("rg32sint", F::Rg32Sint),
    ("rg32float", F::Rg32Float),
    ("rgba16unorm", F::Rgba16Unorm),
    ("rgba16snorm", F::Rgba16Snorm),
    ("rgba16uint", F::Rgba16Uint),
    ("rgba16sint", F::Rgba16Sint),
    ("rgba16float", F::Rgba16Float),
    ("rgba32uint", F::Rgba32Uint),
    ("rgba32sint", F::Rgba32Sint),
    ("rgba32float", F::Rgba32Float),
    ("stencil8", F::Stencil8),
    ("depth16unorm", F::Depth16Unorm),
    ("depth24plus", F::Depth24Plus),
    ("depth24plus-stencil8", F::Depth24PlusStencil8),
    ("depth32float", F::Depth32Float),
    ("depth32float-stencil8", F::Depth32FloatStencil8),
    ("bc1-rgba-unorm", F::Bc1RgbaUnorm),
    ("bc1-rgba-unorm-srgb", F::Bc1RgbaUnormSrgb),
    ("bc2-rgba-unorm", F::Bc2RgbaUnorm),
    ("bc2-rgba-unorm-srgb", F::Bc2RgbaUnormSrgb),
    ("bc3-rgba-unorm", F::Bc3RgbaUnorm),
    ("bc3-rgba-unorm-srgb", F::Bc3RgbaUnormSrgb),
    ("bc4-r-unorm", F::Bc4RUnorm),
    ("bc4-r-snorm", F::Bc4RSnorm),
    ("bc5-rg-unorm", F::Bc5RgUnorm),
    ("bc5-rg-snorm", F::Bc5RgSnorm),
    ("bc6h-rgb-ufloat", F::Bc6hRgbUfloat),
    ("bc6h-rgb-float", F::Bc6hRgbFloat),
    ("bc7-rgba-unorm", F::Bc7RgbaUnorm),
    ("bc7-rgba-unorm-srgb", F::Bc7RgbaUnormSrgb),
    ("etc2-rgb8unorm", F::Etc2Rgb8Unorm),
    ("etc2-rgb8unorm-srgb", F::Etc2Rgb8UnormSrgb),
    ("etc2-rgb8a1unorm", F::Etc2Rgb8A1Unorm),
    ("etc2-rgb8a1unorm-srgb", F::Etc2Rgb8A1UnormSrgb),
    ("etc2-rgba8unorm", F::Etc2Rgba8Unorm),
    ("etc2-rgba8unorm-srgb", F::Etc2Rgba8UnormSrgb),
    ("eac-r11unorm", F::EacR11Unorm),
    ("eac-r11snorm", F::EacR11Snorm),
    ("eac-rg11unorm", F::EacRg11Unorm),
    ("eac-rg11snorm", F::EacRg11Snorm),
];

const ASTC: &[(&str, AstcBlock)] = &[
    ("4x4", AstcBlock::B4x4),
    ("5x4", AstcBlock::B5x4),
    ("5x5", AstcBlock::B5x5),
    ("6x5", AstcBlock::B6x5),
    ("6x6", AstcBlock::B6x6),
    ("8x5", AstcBlock::B8x5),
    ("8x6", AstcBlock::B8x6),
    ("8x8", AstcBlock::B8x8),
    ("10x5", AstcBlock::B10x5),
    ("10x6", AstcBlock::B10x6),
    ("10x8", AstcBlock::B10x8),
    ("10x10", AstcBlock::B10x10),
    ("12x10", AstcBlock::B12x10),
    ("12x12", AstcBlock::B12x12),
];

/// A `GPUTextureFormat`.
pub fn format(s: &str) -> Option<F> {
    if let Some(f) = FORMATS.iter().find(|(n, _)| *n == s) {
        return Some(f.1);
    }
    let rest = s.strip_prefix("astc-")?;
    let (block, channel) = match rest.strip_suffix("-unorm-srgb") {
        Some(b) => (b, AstcChannel::UnormSrgb),
        None => (rest.strip_suffix("-unorm")?, AstcChannel::Unorm),
    };
    let block = ASTC.iter().find(|(n, _)| *n == block)?.1;
    Some(F::Astc { block, channel })
}

/// A format's `GPUTextureFormat` string.
pub fn format_name(f: F) -> String {
    if let F::Astc { block, channel } = f {
        let b = ASTC.iter().find(|(_, x)| *x == block).map_or("4x4", |x| x.0);
        return format!("astc-{b}-{}", if channel == AstcChannel::UnormSrgb { "unorm-srgb" } else { "unorm" });
    }
    FORMATS.iter().find(|(_, x)| *x == f).map_or_else(String::new, |x| x.0.to_owned())
}

/// A `GPUVertexFormat`.
pub fn vertex_format(s: &str) -> Option<V> {
    Some(match s {
        "uint8" => V::Uint8,
        "uint8x2" => V::Uint8x2,
        "uint8x4" => V::Uint8x4,
        "sint8" => V::Sint8,
        "sint8x2" => V::Sint8x2,
        "sint8x4" => V::Sint8x4,
        "unorm8" => V::Unorm8,
        "unorm8x2" => V::Unorm8x2,
        "unorm8x4" => V::Unorm8x4,
        "snorm8" => V::Snorm8,
        "snorm8x2" => V::Snorm8x2,
        "snorm8x4" => V::Snorm8x4,
        "uint16" => V::Uint16,
        "uint16x2" => V::Uint16x2,
        "uint16x4" => V::Uint16x4,
        "sint16" => V::Sint16,
        "sint16x2" => V::Sint16x2,
        "sint16x4" => V::Sint16x4,
        "unorm16" => V::Unorm16,
        "unorm16x2" => V::Unorm16x2,
        "unorm16x4" => V::Unorm16x4,
        "snorm16" => V::Snorm16,
        "snorm16x2" => V::Snorm16x2,
        "snorm16x4" => V::Snorm16x4,
        "float16" => V::Float16,
        "float16x2" => V::Float16x2,
        "float16x4" => V::Float16x4,
        "float32" => V::Float32,
        "float32x2" => V::Float32x2,
        "float32x3" => V::Float32x3,
        "float32x4" => V::Float32x4,
        "uint32" => V::Uint32,
        "uint32x2" => V::Uint32x2,
        "uint32x3" => V::Uint32x3,
        "uint32x4" => V::Uint32x4,
        "sint32" => V::Sint32,
        "sint32x2" => V::Sint32x2,
        "sint32x3" => V::Sint32x3,
        "sint32x4" => V::Sint32x4,
        "unorm10-10-10-2" => V::Unorm10_10_10_2,
        "unorm8x4-bgra" => V::Unorm8x4Bgra,
        _ => return None,
    })
}

/// WebGPU's features, in the order Chrome lists them (sorted).
pub const FEATURES: &[(&str, Features)] = &[
    ("bgra8unorm-storage", Features::BGRA8UNORM_STORAGE),
    ("clip-distances", Features::CLIP_DISTANCES),
    ("depth-clip-control", Features::DEPTH_CLIP_CONTROL),
    ("depth32float-stencil8", Features::DEPTH32FLOAT_STENCIL8),
    ("dual-source-blending", Features::DUAL_SOURCE_BLENDING),
    ("float32-filterable", Features::FLOAT32_FILTERABLE),
    ("indirect-first-instance", Features::INDIRECT_FIRST_INSTANCE),
    ("rg11b10ufloat-renderable", Features::RG11B10UFLOAT_RENDERABLE),
    ("shader-f16", Features::SHADER_F16),
    ("subgroups", Features::SUBGROUP),
    ("texture-compression-astc", Features::TEXTURE_COMPRESSION_ASTC),
    ("texture-compression-astc-sliced-3d", Features::TEXTURE_COMPRESSION_ASTC_SLICED_3D),
    ("texture-compression-bc", Features::TEXTURE_COMPRESSION_BC),
    ("texture-compression-bc-sliced-3d", Features::TEXTURE_COMPRESSION_BC_SLICED_3D),
    ("texture-compression-etc2", Features::TEXTURE_COMPRESSION_ETC2),
    ("timestamp-query", Features::TIMESTAMP_QUERY),
];

/// Every feature WebGPU names (for `requiredFeatures`' enum check).
pub const FEATURE_NAMES: &[&str] = &[
    "core-features-and-limits",
    "depth-clip-control",
    "depth32float-stencil8",
    "texture-compression-bc",
    "texture-compression-bc-sliced-3d",
    "texture-compression-etc2",
    "texture-compression-astc",
    "texture-compression-astc-sliced-3d",
    "timestamp-query",
    "indirect-first-instance",
    "shader-f16",
    "rg11b10ufloat-renderable",
    "bgra8unorm-storage",
    "float32-filterable",
    "float32-blendable",
    "clip-distances",
    "dual-source-blending",
    "subgroups",
    "texture-formats-tier1",
    "texture-formats-tier2",
    "primitive-index",
    "texture-component-swizzle",
];

/// The names of features wgpu `f` has, plus `core-features-and-limits`
/// (wgpu gives the full WebGPU core), sorted.
pub fn feature_names(f: Features) -> Vec<&'static str> {
    let mut v: Vec<&str> = FEATURES.iter().filter(|(_, x)| f.contains(*x)).map(|(n, _)| *n).collect();
    v.push("core-features-and-limits");
    v.sort_unstable();
    v
}

/// A limit's value in wgpu's `Limits`, by its WebGPU name.
pub fn limit(l: &Limits, name: &str) -> Option<f64> {
    Some(match name {
        "maxTextureDimension1D" => l.max_texture_dimension_1d.into(),
        "maxTextureDimension2D" => l.max_texture_dimension_2d.into(),
        "maxTextureDimension3D" => l.max_texture_dimension_3d.into(),
        "maxTextureArrayLayers" => l.max_texture_array_layers.into(),
        "maxBindGroups" => l.max_bind_groups.into(),
        // wgpu has no combined limit; WebGPU's default.
        "maxBindGroupsPlusVertexBuffers" => 24.0,
        "maxBindingsPerBindGroup" => l.max_bindings_per_bind_group.into(),
        "maxDynamicUniformBuffersPerPipelineLayout" => l.max_dynamic_uniform_buffers_per_pipeline_layout.into(),
        "maxDynamicStorageBuffersPerPipelineLayout" => l.max_dynamic_storage_buffers_per_pipeline_layout.into(),
        "maxSampledTexturesPerShaderStage" => l.max_sampled_textures_per_shader_stage.into(),
        "maxSamplersPerShaderStage" => l.max_samplers_per_shader_stage.into(),
        "maxStorageBuffersPerShaderStage" => l.max_storage_buffers_per_shader_stage.into(),
        "maxStorageTexturesPerShaderStage" => l.max_storage_textures_per_shader_stage.into(),
        "maxUniformBuffersPerShaderStage" => l.max_uniform_buffers_per_shader_stage.into(),
        "maxUniformBufferBindingSize" => l.max_uniform_buffer_binding_size.into(),
        "maxStorageBufferBindingSize" => l.max_storage_buffer_binding_size.into(),
        "minUniformBufferOffsetAlignment" => l.min_uniform_buffer_offset_alignment.into(),
        "minStorageBufferOffsetAlignment" => l.min_storage_buffer_offset_alignment.into(),
        "maxVertexBuffers" => l.max_vertex_buffers.into(),
        "maxBufferSize" => l.max_buffer_size as f64,
        "maxVertexAttributes" => l.max_vertex_attributes.into(),
        "maxVertexBufferArrayStride" => l.max_vertex_buffer_array_stride.into(),
        "maxInterStageShaderVariables" => (l.max_inter_stage_shader_components / 4).into(),
        "maxColorAttachments" => l.max_color_attachments.into(),
        "maxColorAttachmentBytesPerSample" => l.max_color_attachment_bytes_per_sample.into(),
        "maxComputeWorkgroupStorageSize" => l.max_compute_workgroup_storage_size.into(),
        "maxComputeInvocationsPerWorkgroup" => l.max_compute_invocations_per_workgroup.into(),
        "maxComputeWorkgroupSizeX" => l.max_compute_workgroup_size_x.into(),
        "maxComputeWorkgroupSizeY" => l.max_compute_workgroup_size_y.into(),
        "maxComputeWorkgroupSizeZ" => l.max_compute_workgroup_size_z.into(),
        "maxComputeWorkgroupsPerDimension" => l.max_compute_workgroups_per_dimension.into(),
        "maxImmediateSize" => l.max_immediate_size.into(),
        "maxStorageBuffersInFragmentStage" | "maxStorageBuffersInVertexStage" => l.max_storage_buffers_per_shader_stage.into(),
        "maxStorageTexturesInFragmentStage" | "maxStorageTexturesInVertexStage" => l.max_storage_textures_per_shader_stage.into(),
        _ => return None,
    })
}

/// Sets a limit by its WebGPU name; false for a name wgpu can't set.
pub fn set_limit(l: &mut Limits, name: &str, v: f64) -> bool {
    let u = v.clamp(0.0, f64::from(u32::MAX)) as u32;
    match name {
        "maxTextureDimension1D" => l.max_texture_dimension_1d = u,
        "maxTextureDimension2D" => l.max_texture_dimension_2d = u,
        "maxTextureDimension3D" => l.max_texture_dimension_3d = u,
        "maxTextureArrayLayers" => l.max_texture_array_layers = u,
        "maxBindGroups" => l.max_bind_groups = u,
        "maxBindingsPerBindGroup" => l.max_bindings_per_bind_group = u,
        "maxDynamicUniformBuffersPerPipelineLayout" => l.max_dynamic_uniform_buffers_per_pipeline_layout = u,
        "maxDynamicStorageBuffersPerPipelineLayout" => l.max_dynamic_storage_buffers_per_pipeline_layout = u,
        "maxSampledTexturesPerShaderStage" => l.max_sampled_textures_per_shader_stage = u,
        "maxSamplersPerShaderStage" => l.max_samplers_per_shader_stage = u,
        "maxStorageBuffersPerShaderStage" | "maxStorageBuffersInFragmentStage" | "maxStorageBuffersInVertexStage" => {
            l.max_storage_buffers_per_shader_stage = l.max_storage_buffers_per_shader_stage.max(u);
        }
        "maxStorageTexturesPerShaderStage" | "maxStorageTexturesInFragmentStage" | "maxStorageTexturesInVertexStage" => {
            l.max_storage_textures_per_shader_stage = l.max_storage_textures_per_shader_stage.max(u);
        }
        "maxUniformBuffersPerShaderStage" => l.max_uniform_buffers_per_shader_stage = u,
        "maxUniformBufferBindingSize" => l.max_uniform_buffer_binding_size = u,
        "maxStorageBufferBindingSize" => l.max_storage_buffer_binding_size = u,
        "minUniformBufferOffsetAlignment" => l.min_uniform_buffer_offset_alignment = u,
        "minStorageBufferOffsetAlignment" => l.min_storage_buffer_offset_alignment = u,
        "maxVertexBuffers" => l.max_vertex_buffers = u,
        "maxBufferSize" => l.max_buffer_size = v.max(0.0) as u64,
        "maxVertexAttributes" => l.max_vertex_attributes = u,
        "maxVertexBufferArrayStride" => l.max_vertex_buffer_array_stride = u,
        "maxInterStageShaderVariables" => l.max_inter_stage_shader_components = u.saturating_mul(4),
        "maxColorAttachments" => l.max_color_attachments = u,
        "maxColorAttachmentBytesPerSample" => l.max_color_attachment_bytes_per_sample = u,
        "maxComputeWorkgroupStorageSize" => l.max_compute_workgroup_storage_size = u,
        "maxComputeInvocationsPerWorkgroup" => l.max_compute_invocations_per_workgroup = u,
        "maxComputeWorkgroupSizeX" => l.max_compute_workgroup_size_x = u,
        "maxComputeWorkgroupSizeY" => l.max_compute_workgroup_size_y = u,
        "maxComputeWorkgroupSizeZ" => l.max_compute_workgroup_size_z = u,
        "maxComputeWorkgroupsPerDimension" => l.max_compute_workgroups_per_dimension = u,
        "maxImmediateSize" => l.max_immediate_size = u,
        "maxBindGroupsPlusVertexBuffers" => {}
        _ => return false,
    }
    true
}

/// WebGPU's limit names, in Chrome's order.
pub const LIMITS: &[&str] = &[
    "maxTextureDimension1D",
    "maxTextureDimension2D",
    "maxTextureDimension3D",
    "maxTextureArrayLayers",
    "maxBindGroups",
    "maxBindGroupsPlusVertexBuffers",
    "maxBindingsPerBindGroup",
    "maxDynamicUniformBuffersPerPipelineLayout",
    "maxDynamicStorageBuffersPerPipelineLayout",
    "maxSampledTexturesPerShaderStage",
    "maxSamplersPerShaderStage",
    "maxStorageBuffersPerShaderStage",
    "maxStorageTexturesPerShaderStage",
    "maxUniformBuffersPerShaderStage",
    "maxUniformBufferBindingSize",
    "maxStorageBufferBindingSize",
    "minUniformBufferOffsetAlignment",
    "minStorageBufferOffsetAlignment",
    "maxVertexBuffers",
    "maxBufferSize",
    "maxVertexAttributes",
    "maxVertexBufferArrayStride",
    "maxInterStageShaderVariables",
    "maxColorAttachments",
    "maxColorAttachmentBytesPerSample",
    "maxComputeWorkgroupStorageSize",
    "maxComputeInvocationsPerWorkgroup",
    "maxComputeWorkgroupSizeX",
    "maxComputeWorkgroupSizeY",
    "maxComputeWorkgroupSizeZ",
    "maxComputeWorkgroupsPerDimension",
    "maxImmediateSize",
    "maxStorageBuffersInFragmentStage",
    "maxStorageTexturesInFragmentStage",
    "maxStorageBuffersInVertexStage",
    "maxStorageTexturesInVertexStage",
];

/// Chrome's adapter limits on Apple silicon (Chrome 159). Chrome buckets
/// what the GPU supports into tiers so pages see fewer distinct values
/// (less to fingerprint); an adapter here reports the same tier, capped at
/// what wgpu supports.
const CHROME_TIER: &[(&str, f64)] = &[
    ("maxTextureDimension1D", 16384.0),
    ("maxTextureDimension2D", 16384.0),
    ("maxTextureDimension3D", 2048.0),
    ("maxTextureArrayLayers", 2048.0),
    ("maxBindGroups", 4.0),
    ("maxBindGroupsPlusVertexBuffers", 24.0),
    ("maxBindingsPerBindGroup", 1000.0),
    ("maxDynamicUniformBuffersPerPipelineLayout", 10.0),
    ("maxDynamicStorageBuffersPerPipelineLayout", 8.0),
    ("maxSampledTexturesPerShaderStage", 48.0),
    ("maxSamplersPerShaderStage", 16.0),
    ("maxStorageBuffersPerShaderStage", 10.0),
    ("maxStorageTexturesPerShaderStage", 8.0),
    ("maxUniformBuffersPerShaderStage", 12.0),
    ("maxUniformBufferBindingSize", 65536.0),
    ("maxStorageBufferBindingSize", 4294967292.0),
    ("minUniformBufferOffsetAlignment", 256.0),
    ("minStorageBufferOffsetAlignment", 256.0),
    ("maxVertexBuffers", 8.0),
    ("maxBufferSize", 4294967292.0),
    ("maxVertexAttributes", 30.0),
    ("maxVertexBufferArrayStride", 2048.0),
    ("maxInterStageShaderVariables", 28.0),
    ("maxColorAttachments", 8.0),
    ("maxColorAttachmentBytesPerSample", 128.0),
    ("maxComputeWorkgroupStorageSize", 32768.0),
    ("maxComputeInvocationsPerWorkgroup", 1024.0),
    ("maxComputeWorkgroupSizeX", 1024.0),
    ("maxComputeWorkgroupSizeY", 1024.0),
    ("maxComputeWorkgroupSizeZ", 64.0),
    ("maxComputeWorkgroupsPerDimension", 65535.0),
    ("maxImmediateSize", 64.0),
    ("maxStorageBuffersInFragmentStage", 10.0),
    ("maxStorageTexturesInFragmentStage", 8.0),
    ("maxStorageBuffersInVertexStage", 10.0),
    ("maxStorageTexturesInVertexStage", 8.0),
];

/// The limits an adapter reports: wgpu's, capped at [`CHROME_TIER`] (for
/// the `min…` alignments, the larger value).
pub fn exposed_limits(l: &Limits) -> Limits {
    let mut out = l.clone();
    for &(k, tier) in CHROME_TIER {
        if let Some(ours) = limit(l, k) {
            set_limit(&mut out, k, if k.starts_with("min") { ours.max(tier) } else { ours.min(tier) });
        }
    }
    // set_limit only raises the storage limits (WebGPU's per-stage ones
    // share one wgpu field), so cap those here.
    let tier = |k: &str| CHROME_TIER.iter().find(|t| t.0 == k).map_or(u32::MAX, |t| t.1 as u32);
    out.max_storage_buffers_per_shader_stage = l.max_storage_buffers_per_shader_stage.min(tier("maxStorageBuffersPerShaderStage"));
    out.max_storage_textures_per_shader_stage = l.max_storage_textures_per_shader_stage.min(tier("maxStorageTexturesPerShaderStage"));
    out
}


/// WebGPU's default device limits (what a device gets without
/// `requiredLimits`), as wgpu `Limits` capped by the adapter's.
pub fn default_limits(adapter: &Limits) -> Limits {
    Limits { max_inter_stage_shader_components: 64, max_immediate_size: adapter.max_immediate_size.min(64), max_color_attachment_bytes_per_sample: 32, ..Limits::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_round_trip() {
        for (n, f) in FORMATS {
            assert_eq!(format(n), Some(*f));
            assert_eq!(format_name(*f), *n);
        }
        assert_eq!(format_name(format("astc-10x8-unorm-srgb").unwrap()), "astc-10x8-unorm-srgb");
        assert_eq!(format("rgba8"), None);
    }
}
