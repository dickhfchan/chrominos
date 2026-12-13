// WebGPU cases for the Chrome oracle (scripts/js-oracle.py webgpu --gpu),
// SRS FR-WEBGPU-1. Each case is an expression; a promise's settled value is
// recorded. Validation messages are the implementation's (Dawn's in Chrome,
// wgpu's here), so cases compare error types, values and pixels.

let devP = null;
const dev = () => (devP = devP || navigator.gpu.requestAdapter().then((a) => a.requestDevice()));
const why = (p) => p.then((v) => v, (e) => 'rejects ' + e.name);
const msg = (f) => { try { return String(f()); } catch (e) { return e.name; } };
const U = GPUBufferUsage;
async function readBuffer(d, src, size) {
  const out = d.createBuffer({ size, usage: U.MAP_READ | U.COPY_DST });
  const e = d.createCommandEncoder();
  e.copyBufferToBuffer(src, 0, out, 0, size);
  d.queue.submit([e.finish()]);
  await out.mapAsync(GPUMapMode.READ);
  const r = new Uint8Array(out.getMappedRange().slice(0));
  out.unmap();
  return r;
}
// Renders with `fs` into a 4×4 rgba8unorm texture and reads its pixels.
async function render(fs, setup) {
  const d = await dev();
  const tex = d.createTexture({ size: [4, 4], format: 'rgba8unorm', usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC });
  const m = d.createShaderModule({ code: `
    @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
      var p = array<vec2f, 3>(vec2f(-1, -1), vec2f(3, -1), vec2f(-1, 3));
      return vec4f(p[i], 0, 1);
    }
    ${fs}` });
  const p = d.createRenderPipeline({ layout: 'auto', vertex: { module: m, entryPoint: 'vs' }, fragment: { module: m, entryPoint: 'fs', targets: [{ format: 'rgba8unorm' }] } });
  const e = d.createCommandEncoder();
  const pass = e.beginRenderPass({ colorAttachments: [{ view: tex.createView(), loadOp: 'clear', storeOp: 'store', clearValue: [0, 0, 1, 1] }] });
  pass.setPipeline(p);
  if (setup) setup(d, p, pass);
  pass.draw(3);
  pass.end();
  const out = d.createBuffer({ size: 256 * 4, usage: U.MAP_READ | U.COPY_DST });
  e.copyTextureToBuffer({ texture: tex }, { buffer: out, bytesPerRow: 256 }, [4, 4]);
  d.queue.submit([e.finish()]);
  await out.mapAsync(GPUMapMode.READ);
  const b = new Uint8Array(out.getMappedRange());
  const px = (x, y) => Array.from(b.slice(y * 256 + x * 4, y * 256 + x * 4 + 4)).join();
  const r = [px(0, 0), px(3, 3)].join(' ');
  out.unmap();
  return r;
}

const CASES = [
  // The interfaces.
  "typeof navigator.gpu + ' ' + String(navigator.gpu) + ' ' + Object.getPrototypeOf(navigator.gpu).constructor.name",
  "Object.getOwnPropertyNames(globalThis).filter((k) => /^GPU/.test(k)).sort().join()",
  "JSON.stringify([GPUBufferUsage.MAP_READ, GPUBufferUsage.QUERY_RESOLVE, GPUTextureUsage.RENDER_ATTACHMENT, GPUMapMode.WRITE, GPUShaderStage.COMPUTE, GPUColorWrite.ALL])",
  "Object.keys(GPUBufferUsage).join() + ' ' + String(GPUBufferUsage)",
  "navigator.gpu.getPreferredCanvasFormat()",
  "msg(() => new GPUBuffer()) + ' ' + msg(() => new GPUAdapter())",
  "String(new GPUValidationError('x')) + ' ' + new GPUValidationError('m').message + ' ' + (new GPUOutOfMemoryError('a') instanceof GPUError)",
  "(() => { const e = new GPUPipelineError('p', { reason: 'internal' }); return [e.name, e.message, e.reason, e instanceof DOMException].join(); })()",
  "Object.getOwnPropertyNames(GPUDevice.prototype).join()",
  "Object.getOwnPropertyNames(GPUBuffer.prototype).join()",
  "Object.getOwnPropertyNames(GPUCommandEncoder.prototype).join()",
  "Object.getPrototypeOf(GPUDevice.prototype) === EventTarget.prototype",
  // Adapters and devices.
  "navigator.gpu.requestAdapter().then((a) => [String(a), a.features.has('core-features-and-limits'), String(a.info), a.info.vendor, a.info.isFallbackAdapter].join())",
  "dev().then((d) => [String(d), String(d.queue), [...d.features].join(), String(d.limits), d.label].join())",
  "dev().then((d) => ['maxTextureDimension2D', 'maxTextureArrayLayers', 'maxBindGroups', 'maxUniformBufferBindingSize', 'maxStorageBufferBindingSize', 'maxBufferSize', 'maxVertexAttributes', 'maxInterStageShaderVariables', 'maxColorAttachmentBytesPerSample', 'maxComputeWorkgroupStorageSize', 'maxComputeInvocationsPerWorkgroup', 'maxComputeWorkgroupSizeX', 'minUniformBufferOffsetAlignment'].map((k) => d.limits[k]).join())",
  "navigator.gpu.requestAdapter().then((a) => why(a.requestDevice({ requiredFeatures: ['nope'] })))",
  "navigator.gpu.requestAdapter().then((a) => why(a.requestDevice({ requiredLimits: { maxBindGroups: 1e9 } })))",
  "navigator.gpu.requestAdapter().then((a) => a.requestDevice({ requiredLimits: { maxBindGroups: 4 }, label: 'L' })).then((d) => d.label + d.limits.maxBindGroups)",
  // Buffers.
  "dev().then((d) => { const b = d.createBuffer({ size: 16, usage: U.COPY_SRC, mappedAtCreation: true }); const r = [b.size, b.usage, b.mapState]; new Uint8Array(b.getMappedRange()).set([1, 2, 3, 4]); b.unmap(); r.push(b.mapState); return readBuffer(d, b, 16).then((x) => r.join() + ' ' + Array.from(x).join()); })",
  "dev().then((d) => { const b = d.createBuffer({ size: 8, usage: U.COPY_DST | U.COPY_SRC }); d.queue.writeBuffer(b, 0, new Uint32Array([7, 9])); return readBuffer(d, b, 8).then((x) => Array.from(new Uint32Array(x.buffer)).join()); })",
  "dev().then((d) => { const b = d.createBuffer({ size: 8, usage: U.MAP_WRITE | U.COPY_SRC }); const p = b.mapAsync(GPUMapMode.WRITE); const s = b.mapState; return p.then(() => { new Uint8Array(b.getMappedRange(0, 8)).set([1, 2, 3, 4, 5, 6, 7, 8]); b.unmap(); return readBuffer(d, b, 8); }).then((x) => s + ' ' + Array.from(x).join()); })",
  "dev().then((d) => { const b = d.createBuffer({ size: 8, usage: U.MAP_READ }); const p = b.mapAsync(GPUMapMode.READ); return why(b.mapAsync(GPUMapMode.READ)).then((r) => p.then(() => r + ' ' + b.mapState)); })",
  "dev().then((d) => { const b = d.createBuffer({ size: 8, usage: U.MAP_READ }); const p = why(b.mapAsync(GPUMapMode.READ)); b.unmap(); return p.then((r) => r + ' ' + b.mapState); })",
  "dev().then((d) => msg(() => d.createBuffer({ size: 8, usage: U.MAP_READ }).getMappedRange()))",
  "dev().then((d) => { const b = d.createBuffer({ size: 8, usage: U.COPY_SRC, mappedAtCreation: true }); const ab = b.getMappedRange(); b.unmap(); return ab.byteLength; })",
  "dev().then((d) => msg(() => d.createBuffer({ size: 6, usage: U.COPY_SRC, mappedAtCreation: true })))",
  // Errors.
  "dev().then((d) => { d.pushErrorScope('validation'); d.createBuffer({ size: 8, usage: U.MAP_READ | U.MAP_WRITE }); return d.popErrorScope().then((e) => e && e.constructor.name + ' ' + (typeof e.message)); })",
  "dev().then((d) => { d.pushErrorScope('out-of-memory'); d.pushErrorScope('validation'); return Promise.all([d.popErrorScope(), d.popErrorScope()]).then((a) => a.join()); })",
  "dev().then((d) => why(d.popErrorScope()))",
  "dev().then((d) => msg(() => d.pushErrorScope('nope')))",
  "dev().then((d) => msg(() => d.createTexture({ size: [1, 1], format: 'rgba9', usage: 1 })))",
  "dev().then((d) => { const t = d.createTexture({ size: { width: 8, height: 4 }, format: 'rgba8unorm', usage: GPUTextureUsage.TEXTURE_BINDING }); return [t.width, t.height, t.depthOrArrayLayers, t.mipLevelCount, t.sampleCount, t.dimension, t.format, t.usage, String(t.createView())].join(); })",
  "typeof GPUUncapturedErrorEvent.prototype.error + ' ' + new GPUUncapturedErrorEvent('uncapturederror', { error: new GPUInternalError('i') }).error.message",
  // Shaders and pipelines.
  "dev().then((d) => d.createShaderModule({ code: 'fn f() -> i32 { return 1.5; }' }).getCompilationInfo()).then((i) => [String(i), i.messages.length > 0, i.messages[0] && i.messages[0].type, String(i.messages[0])].join())",
  "dev().then((d) => d.createShaderModule({ code: '@compute @workgroup_size(1) fn main() {}' }).getCompilationInfo()).then((i) => i.messages.length)",
  "dev().then((d) => why(d.createRenderPipelineAsync({ layout: 'auto', vertex: { module: d.createShaderModule({ code: 'nope' }) } })))",
  "dev().then((d) => d.createComputePipelineAsync({ layout: 'auto', compute: { module: d.createShaderModule({ code: '@compute @workgroup_size(1) fn main() {}' }) } })).then((p) => String(p) + ' ' + String(p.getBindGroupLayout(0)))",
  // Compute.
  "dev().then(async (d) => { const m = d.createShaderModule({ code: '@group(0) @binding(0) var<storage, read_write> v: array<u32>; @compute @workgroup_size(4) fn main(@builtin(global_invocation_id) i: vec3u) { v[i.x] = v[i.x] * 2u + i.x; }' }); const p = d.createComputePipeline({ layout: 'auto', compute: { module: m, entryPoint: 'main' } }); const b = d.createBuffer({ size: 32, usage: U.STORAGE | U.COPY_SRC | U.COPY_DST }); d.queue.writeBuffer(b, 0, new Uint32Array([1, 2, 3, 4, 5, 6, 7, 8])); const g = d.createBindGroup({ layout: p.getBindGroupLayout(0), entries: [{ binding: 0, resource: { buffer: b } }] }); const e = d.createCommandEncoder(); const c = e.beginComputePass(); c.setPipeline(p); c.setBindGroup(0, g); c.dispatchWorkgroups(2); c.end(); d.queue.submit([e.finish()]); return Array.from(new Uint32Array((await readBuffer(d, b, 32)).buffer)).join(); })",
  // Rendering.
  "render('@fragment fn fs() -> @location(0) vec4f { return vec4f(1, 0.5, 0, 1); }')",
  "render('@group(0) @binding(0) var<uniform> c: vec4f; @fragment fn fs() -> @location(0) vec4f { return c; }', (d, p, pass) => { const b = d.createBuffer({ size: 16, usage: U.UNIFORM | U.COPY_DST }); d.queue.writeBuffer(b, 0, new Float32Array([0, 1, 0, 1])); pass.setBindGroup(0, d.createBindGroup({ layout: p.getBindGroupLayout(0), entries: [{ binding: 0, resource: { buffer: b } }] })); })",
  "render('@group(0) @binding(0) var t: texture_2d<f32>; @fragment fn fs(@builtin(position) p: vec4f) -> @location(0) vec4f { return textureLoad(t, vec2i(p.xy) / 2, 0); }', (d, p, pass) => { const t = d.createTexture({ size: [2, 2], format: 'rgba8unorm', usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST }); d.queue.writeTexture({ texture: t }, new Uint8Array([255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255]), { bytesPerRow: 8 }, [2, 2]); pass.setBindGroup(0, d.createBindGroup({ layout: p.getBindGroupLayout(0), entries: [{ binding: 0, resource: t.createView() }] })); })",
  "dev().then(async (d) => { const m = d.createShaderModule({ code: 'struct O { @builtin(position) p: vec4f, @location(0) c: vec4f }; @vertex fn vs(@location(0) p: vec2f, @location(1) c: vec4f) -> O { return O(vec4f(p, 0, 1), c); } @fragment fn fs(i: O) -> @location(0) vec4f { return i.c; }' }); const p = d.createRenderPipeline({ layout: 'auto', vertex: { module: m, buffers: [{ arrayStride: 12, attributes: [{ shaderLocation: 0, offset: 0, format: 'float32x2' }, { shaderLocation: 1, offset: 8, format: 'unorm8x4' }] }] }, fragment: { module: m, targets: [{ format: 'rgba8unorm' }] }, primitive: { topology: 'triangle-list' } }); const vb = d.createBuffer({ size: 36, usage: U.VERTEX | U.COPY_DST }); const f = new Float32Array(9); const u8 = new Uint8Array(f.buffer); [[-1, -1], [3, -1], [-1, 3]].forEach(([x, y], i) => { f[i * 3] = x; f[i * 3 + 1] = y; u8.set([255, 0, 255, 255], i * 12 + 8); }); d.queue.writeBuffer(vb, 0, f); const tex = d.createTexture({ size: [2, 2], format: 'rgba8unorm', usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC }); const e = d.createCommandEncoder(); const pass = e.beginRenderPass({ colorAttachments: [{ view: tex.createView(), loadOp: 'clear', storeOp: 'store', clearValue: { r: 0, g: 0, b: 0, a: 1 } }] }); pass.setPipeline(p); pass.setVertexBuffer(0, vb); pass.draw(3); pass.end(); const out = d.createBuffer({ size: 512, usage: U.MAP_READ | U.COPY_DST }); e.copyTextureToBuffer({ texture: tex }, { buffer: out, bytesPerRow: 256 }, [2, 2]); d.queue.submit([e.finish()]); await out.mapAsync(GPUMapMode.READ); return Array.from(new Uint8Array(out.getMappedRange(), 0, 4)).join(); })",
  // The canvas.
  "(() => { const c = document.createElement('canvas'); const x = c.getContext('webgpu'); return [String(x), x === c.getContext('webgpu'), x.canvas === c, c.getContext('2d'), x.getConfiguration()].join(); })()",
  "(() => { const x = document.createElement('canvas').getContext('webgpu'); return msg(() => x.getCurrentTexture()); })()",
  "(() => { const x = document.createElement('canvas').getContext('webgpu'); return msg(() => x.configure({ format: 'bgra8unorm' })); })()",
  "dev().then((d) => { const c = document.createElement('canvas'); c.width = 8; c.height = 4; const x = c.getContext('webgpu'); x.configure({ device: d, format: 'bgra8unorm' }); const t = x.getCurrentTexture(); const cfg = x.getConfiguration(); return [t.width, t.height, t.format, t.usage, t === x.getCurrentTexture(), cfg.alphaMode, cfg.usage, cfg.colorSpace, cfg.device === d, JSON.stringify(cfg.toneMapping)].join(); })",
  "dev().then((d) => { const c = document.createElement('canvas'); c.width = c.height = 4; const x = c.getContext('webgpu'); x.configure({ device: d, format: 'bgra8unorm' }); const e = d.createCommandEncoder(); const p = e.beginRenderPass({ colorAttachments: [{ view: x.getCurrentTexture().createView(), loadOp: 'clear', storeOp: 'store', clearValue: [1, 0.5, 0, 0.5] }] }); p.end(); d.queue.submit([e.finish()]); const t = x.getCurrentTexture(); return new Promise((r) => setTimeout(r, 50)).then(() => { const k = document.createElement('canvas').getContext('2d'); k.drawImage(c, 0, 0); return Array.from(k.getImageData(1, 1, 1, 1).data).join() + ' ' + (t === x.getCurrentTexture()); }); })",
  // Queues, copies, bundles, queries, indexed draws, DOM images.
  "dev().then((d) => d.queue.onSubmittedWorkDone()).then((v) => String(v))",
  "dev().then(async (d) => { const a = d.createTexture({ size: [2, 1], format: 'rgba8unorm', usage: GPUTextureUsage.COPY_SRC | GPUTextureUsage.COPY_DST }); const b = d.createTexture({ size: [2, 1], format: 'rgba8unorm', usage: GPUTextureUsage.COPY_SRC | GPUTextureUsage.COPY_DST }); d.queue.writeTexture({ texture: a }, new Uint8Array([9, 9, 9, 9, 1, 2, 3, 4, 5, 6, 7, 8]), { offset: 4 }, [2, 1]); const e = d.createCommandEncoder(); e.copyTextureToTexture({ texture: a }, { texture: b }, [2, 1]); const out = d.createBuffer({ size: 8, usage: U.MAP_READ | U.COPY_DST }); e.copyTextureToBuffer({ texture: b }, { buffer: out }, [2, 1]); d.queue.submit([e.finish()]); await out.mapAsync(GPUMapMode.READ); return Array.from(new Uint8Array(out.getMappedRange())).join(); })",
  "dev().then((d) => { const q = d.createQuerySet({ type: 'occlusion', count: 2 }); return [String(q), q.type, q.count].join(); })",
  "dev().then((d) => { const e = d.createRenderBundleEncoder({ colorFormats: ['rgba8unorm'] }); const b = e.finish(); return [String(e), String(b)].join(); })",
  "render('@fragment fn fs() -> @location(0) vec4f { return vec4f(0.2, 0.4, 0.6, 1); }', (d, p, pass) => { const e = d.createRenderBundleEncoder({ colorFormats: ['rgba8unorm'] }); e.setPipeline(p); e.draw(3); pass.executeBundles([e.finish()]); })",
  // A draw after executeBundles has no pipeline: the commands are invalid.
  "render('@fragment fn fs() -> @location(0) vec4f { return vec4f(0.2, 0.4, 0.6, 1); }', (d, p, pass) => { const e = d.createRenderBundleEncoder({ colorFormats: ['rgba8unorm'] }); e.setPipeline(p); e.draw(3); pass.executeBundles([e.finish()]); pass.setPipeline(p); })",
  "dev().then(async (d) => { const m = d.createShaderModule({ code: '@vertex fn vs(@location(0) p: vec2f) -> @builtin(position) vec4f { return vec4f(p, 0, 1); } @fragment fn fs() -> @location(0) vec4f { return vec4f(1, 1, 0, 1); }' }); const p = d.createRenderPipeline({ layout: 'auto', vertex: { module: m, buffers: [{ arrayStride: 8, attributes: [{ shaderLocation: 0, offset: 0, format: 'float32x2' }] }] }, fragment: { module: m, targets: [{ format: 'rgba8unorm' }] } }); const vb = d.createBuffer({ size: 32, usage: U.VERTEX | U.COPY_DST }); d.queue.writeBuffer(vb, 0, new Float32Array([-1, -1, 3, -1, -1, 3, 9, 9])); const ib = d.createBuffer({ size: 8, usage: U.INDEX | U.COPY_DST }); d.queue.writeBuffer(ib, 0, new Uint16Array([0, 1, 2, 3])); const tex = d.createTexture({ size: [1, 1], format: 'rgba8unorm', usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC }); const e = d.createCommandEncoder(); const pass = e.beginRenderPass({ colorAttachments: [{ view: tex.createView(), loadOp: 'clear', storeOp: 'store', clearValue: [0, 0, 0, 0] }] }); pass.setPipeline(p); pass.setVertexBuffer(0, vb); pass.setIndexBuffer(ib, 'uint16'); pass.drawIndexed(3); pass.end(); const out = d.createBuffer({ size: 4, usage: U.MAP_READ | U.COPY_DST }); e.copyTextureToBuffer({ texture: tex }, { buffer: out }, [1, 1]); d.queue.submit([e.finish()]); await out.mapAsync(GPUMapMode.READ); return Array.from(new Uint8Array(out.getMappedRange())).join(); })",
  "dev().then(async (d) => { const c = document.createElement('canvas'); c.width = 2; c.height = 1; const k = c.getContext('2d'); k.fillStyle = 'rgba(255, 0, 0, 0.5)'; k.fillRect(0, 0, 1, 1); k.fillStyle = '#0f0'; k.fillRect(1, 0, 1, 1); const t = d.createTexture({ size: [2, 1], format: 'rgba8unorm', usage: GPUTextureUsage.COPY_SRC | GPUTextureUsage.COPY_DST | GPUTextureUsage.RENDER_ATTACHMENT }); d.queue.copyExternalImageToTexture({ source: c }, { texture: t }, [2, 1]); const e = d.createCommandEncoder(); const out = d.createBuffer({ size: 8, usage: U.MAP_READ | U.COPY_DST }); e.copyTextureToBuffer({ texture: t }, { buffer: out }, [2, 1]); d.queue.submit([e.finish()]); await out.mapAsync(GPUMapMode.READ); return Array.from(new Uint8Array(out.getMappedRange())).join(); })",
  "dev().then(async (d) => { const c = document.createElement('canvas'); c.width = 1; c.height = 2; const k = c.getContext('2d'); k.fillStyle = 'rgba(255, 0, 0, 0.5)'; k.fillRect(0, 0, 1, 1); const t = d.createTexture({ size: [1, 2], format: 'rgba8unorm', usage: GPUTextureUsage.COPY_SRC | GPUTextureUsage.COPY_DST | GPUTextureUsage.RENDER_ATTACHMENT }); d.queue.copyExternalImageToTexture({ source: c, flipY: true }, { texture: t, premultipliedAlpha: true }, [1, 2]); const e = d.createCommandEncoder(); const out = d.createBuffer({ size: 512, usage: U.MAP_READ | U.COPY_DST }); e.copyTextureToBuffer({ texture: t }, { buffer: out, bytesPerRow: 256 }, [1, 2]); d.queue.submit([e.finish()]); await out.mapAsync(GPUMapMode.READ); const b = new Uint8Array(out.getMappedRange()); return [...b.slice(0, 4), ...b.slice(256, 260)].join(); })",
  "dev().then((d) => msg(() => d.queue.copyExternalImageToTexture({ source: {} }, { texture: d.createTexture({ size: [1, 1], format: 'rgba8unorm', usage: 6 }) }, [1, 1])))",
  // Its own device: the others share one.
  "navigator.gpu.requestAdapter().then((a) => a.requestDevice()).then((d) => { d.destroy(); return d.lost.then((i) => [String(i), i.reason].join()); })",
];
