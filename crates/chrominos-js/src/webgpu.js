// WebGPU (W3C WebGPU, FR-WEBGPU-1, ADR-0057): navigator.gpu, the GPU*
// interfaces and GPUCanvasContext. Loaded by canvas.js on first use; every
// object is a wrapper around an id in the host's session
// (chrominos_webgpu::Session), reached through H('gpu', op, ...args).
// Descriptors go as JSON (wrappers replaced by their ids); render and
// compute passes are recorded here and replayed by the host at end().
(function (I) {
  'use strict';
  const { H, g, domError, nid, canvasSize, sourceOf, bytesToStr, strToBytes, addTimer, registerSurface } = I;
  const KEYS = {"GPU":["wgslLanguageFeatures","getPreferredCanvasFormat","requestAdapter","constructor"],"GPUAdapter":["features","limits","info","requestDevice","constructor"],"GPUAdapterInfo":["vendor","architecture","device","description","subgroupMinSize","subgroupMaxSize","isFallbackAdapter","constructor"],"GPUBindGroup":["label","constructor"],"GPUBindGroupLayout":["label","constructor"],"GPUBuffer":["size","usage","mapState","label","destroy","getMappedRange","mapAsync","unmap","constructor"],"GPUCanvasContext":["canvas","configure","getConfiguration","getCurrentTexture","unconfigure","constructor"],"GPUCommandBuffer":["label","constructor"],"GPUCommandEncoder":["label","beginComputePass","beginRenderPass","copyBufferToTexture","copyTextureToBuffer","copyTextureToTexture","finish","insertDebugMarker","pushDebugGroup","clearBuffer","copyBufferToBuffer","popDebugGroup","resolveQuerySet","constructor"],"GPUCompilationInfo":["messages","constructor"],"GPUCompilationMessage":["message","type","lineNum","linePos","offset","length","constructor"],"GPUComputePassEncoder":["label","insertDebugMarker","pushDebugGroup","setImmediates","dispatchWorkgroups","dispatchWorkgroupsIndirect","end","popDebugGroup","setBindGroup","setPipeline","writeTimestamp","constructor"],"GPUComputePipeline":["label","getBindGroupLayout","constructor"],"GPUDevice":["features","limits","adapterInfo","lost","queue","onuncapturederror","label","createBindGroup","createBindGroupLayout","createBuffer","createCommandEncoder","createComputePipeline","createComputePipelineAsync","createPipelineLayout","createQuerySet","createRenderBundleEncoder","createRenderPipeline","createRenderPipelineAsync","createSampler","createShaderModule","createTexture","destroy","importExternalTexture","popErrorScope","pushErrorScope","constructor"],"GPUDeviceLostInfo":["reason","message","constructor"],"GPUError":["message","constructor"],"GPUExternalTexture":["label","constructor"],"GPUInternalError":["constructor"],"GPUOutOfMemoryError":["constructor"],"GPUPipelineError":["reason","constructor"],"GPUPipelineLayout":["label","constructor"],"GPUQuerySet":["type","count","label","destroy","constructor"],"GPUQueue":["label","copyExternalImageToTexture","onSubmittedWorkDone","submit","writeBuffer","writeTexture","constructor","drawElementImageToTexture"],"GPURenderBundle":["label","constructor"],"GPURenderBundleEncoder":["label","finish","insertDebugMarker","pushDebugGroup","setImmediates","setIndexBuffer","draw","drawIndexed","drawIndexedIndirect","drawIndirect","popDebugGroup","setBindGroup","setPipeline","setVertexBuffer","constructor"],"GPURenderPassEncoder":["label","executeBundles","insertDebugMarker","pushDebugGroup","setBlendConstant","setImmediates","setIndexBuffer","beginOcclusionQuery","draw","drawIndexed","drawIndexedIndirect","drawIndirect","end","endOcclusionQuery","popDebugGroup","setBindGroup","setPipeline","setScissorRect","setStencilReference","setVertexBuffer","setViewport","writeTimestamp","constructor"],"GPURenderPipeline":["label","getBindGroupLayout","constructor"],"GPUSampler":["label","constructor"],"GPUShaderModule":["label","getCompilationInfo","constructor"],"GPUSupportedFeatures":["size","entries","forEach","has","keys","values","constructor"],"GPUSupportedLimits":["maxTextureDimension1D","maxTextureDimension2D","maxTextureDimension3D","maxTextureArrayLayers","maxBindGroups","maxBindGroupsPlusVertexBuffers","maxBindingsPerBindGroup","maxDynamicUniformBuffersPerPipelineLayout","maxDynamicStorageBuffersPerPipelineLayout","maxSampledTexturesPerShaderStage","maxSamplersPerShaderStage","maxStorageBuffersPerShaderStage","maxStorageTexturesPerShaderStage","maxUniformBuffersPerShaderStage","maxUniformBufferBindingSize","maxStorageBufferBindingSize","minUniformBufferOffsetAlignment","minStorageBufferOffsetAlignment","maxVertexBuffers","maxBufferSize","maxVertexAttributes","maxVertexBufferArrayStride","maxInterStageShaderVariables","maxColorAttachments","maxColorAttachmentBytesPerSample","maxComputeWorkgroupStorageSize","maxComputeInvocationsPerWorkgroup","maxComputeWorkgroupSizeX","maxComputeWorkgroupSizeY","maxComputeWorkgroupSizeZ","maxComputeWorkgroupsPerDimension","maxImmediateSize","maxStorageBuffersInFragmentStage","maxStorageTexturesInFragmentStage","maxStorageBuffersInVertexStage","maxStorageTexturesInVertexStage","constructor"],"GPUTexture":["width","height","depthOrArrayLayers","mipLevelCount","sampleCount","dimension","format","usage","textureBindingViewDimension","label","createView","destroy","constructor"],"GPUTextureView":["label","constructor"],"GPUUncapturedErrorEvent":["error","constructor"],"GPUValidationError":["constructor"]};

  // ---- wrappers and calls -------------------------------------------------
  const S = new WeakMap(); // wrapper → its state ({ id, ... })
  const devices = new Map(); // device id → GPUDevice
  const gone = new FinalizationRegistry((id) => { try { H('gpu', 'drop', id); } catch (e) { /* page gone */ } });
  function st(o, C, m) {
    const s = S.get(o);
    if (!s || (C && !(o instanceof C))) throw new TypeError(`Failed to execute '${m}' on '${C ? C.name : 'GPUObjectBase'}': Illegal invocation`);
    return s;
  }
  function make(C, state, collect = true) {
    const o = Object.create(C.prototype);
    S.set(o, state);
    if (collect && state.id) gone.register(o, state.id);
    return o;
  }
  const idOf = (o) => (o && S.has(o) ? S.get(o).id : o);
  // A descriptor as JSON, wrappers as ids (the host parses "\u0100" + JSON: byte strings, Latin-1, never start with it).
  const J = (v) => '\u0100' + JSON.stringify(v === undefined ? null : v, (k, x) => {
    if (x && typeof x === 'object') {
      if (S.has(x)) return S.get(x).id;
      if (ArrayBuffer.isView(x)) return Array.from(x);
    }
    return typeof x === 'bigint' ? Number(x) : x;
  });
  class Fail { constructor(msg) { this.msg = msg; } }
  let errorsPending = false;
  function call(op, ...a) {
    const r = H('gpu', op, ...a);
    if (!errorsPending) {
      errorsPending = true;
      addTimer(deliverErrors, 0, [], false);
    }
    if (Array.isArray(r)) {
      if (r[0] === 'json') return JSON.parse(r[1]);
      if (r[0] === 'error') throw new Fail(r[1]);
    }
    return r;
  }
  // A host error as the exception Chrome throws from `m` on `C`.
  function exception(e, C, m) {
    if (!(e instanceof Fail)) return e;
    const i = e.msg.indexOf(': ');
    const name = e.msg.slice(0, i);
    let text = e.msg.slice(i + 2);
    if (!text.startsWith('Failed to ')) text = `Failed to execute '${m}' on '${C.name}': ${text}`;
    if (name === 'TypeError') return new TypeError(text);
    if (name === 'RangeError') return new RangeError(text);
    if (name === 'GPUPipelineError') return new GPUPipelineError(e.msg.slice(i + 2), { reason: 'validation' });
    return domError(name, text);
  }

  // ---- interfaces --------------------------------------------------------
  const globals = {};
  function iface(name, parent, ctor) {
    const C = ctor || { [name]: function () { throw new TypeError(`Failed to construct '${name}': Illegal constructor`); } }[name];
    if (parent) {
      Object.setPrototypeOf(C, parent);
      Object.setPrototypeOf(C.prototype, parent.prototype);
    }
    Object.defineProperty(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
    globals[name] = C;
    return C;
  }
  // Members in Chrome's order: getters { k: fn }, setters, methods [k, length, fn, required].
  function members(C, { get = {}, set = {}, methods = [] }) {
    const order = KEYS[C.name] || [];
    const defs = new Map();
    // Chrome defines most WebGPU interfaces' constructor last.
    if (order.includes('constructor')) {
      defs.set('constructor', Object.getOwnPropertyDescriptor(C.prototype, 'constructor'));
      delete C.prototype.constructor;
    }
    for (const [k, fn] of Object.entries(get)) {
      defs.set(k, { get: { [k]() { return fn.call(this, st(this, C, k)); } }[k], set: set[k] ? { [k](v) { set[k].call(this, st(this, C, k), v); } }[k] : undefined, enumerable: true, configurable: true });
    }
    for (const [k, len, fn, required = len] of methods) {
      const f = { [k](...a) {
        const s = st(this, C, k);
        if (a.length < required) throw new TypeError(`Failed to execute '${k}' on '${C.name}': ${required} argument${required === 1 ? '' : 's'} required, but only ${a.length} present.`);
        try {
          return fn.apply(this, [s, ...a]);
        } catch (e) {
          throw exception(e, C, k);
        }
      } }[k];
      Object.defineProperty(f, 'length', { value: len });
      defs.set(k, { value: f, writable: true, enumerable: true, configurable: true });
    }
    for (const k of [...order.filter((k) => defs.has(k)), ...[...defs.keys()].filter((k) => !order.includes(k))]) Object.defineProperty(C.prototype, k, defs.get(k));
  }
  const labelled = { get: { label: (s) => s.label || '' }, set: { label: (s, v) => { s.label = String(v); } } };
  function withLabel(spec) {
    return { get: Object.assign({}, labelled.get, spec.get), set: Object.assign({}, labelled.set, spec.set), methods: spec.methods || [] };
  }
  function promise(fn) {
    return new Promise((resolve, reject) => {
      queueMicrotask(() => {
        try { resolve(fn()); } catch (e) { reject(e); }
      });
    });
  }
  const rejecting = (C, m) => (e) => Promise.reject(exception(e, C, m));

  // Namespaces of flags.
  const flags = {
    GPUBufferUsage: { MAP_READ: 1, MAP_WRITE: 2, COPY_SRC: 4, COPY_DST: 8, INDEX: 16, VERTEX: 32, UNIFORM: 64, STORAGE: 128, INDIRECT: 256, QUERY_RESOLVE: 512 },
    GPUTextureUsage: { COPY_SRC: 1, COPY_DST: 2, TEXTURE_BINDING: 4, STORAGE_BINDING: 8, RENDER_ATTACHMENT: 16, TRANSIENT_ATTACHMENT: 32 },
    GPUMapMode: { READ: 1, WRITE: 2 },
    GPUShaderStage: { VERTEX: 1, FRAGMENT: 2, COMPUTE: 4 },
    GPUColorWrite: { RED: 1, GREEN: 2, BLUE: 4, ALPHA: 8, ALL: 15 },
  };
  for (const [name, vals] of Object.entries(flags)) {
    const ns = {};
    for (const [k, v] of Object.entries(vals)) Object.defineProperty(ns, k, { value: v, enumerable: true });
    Object.defineProperty(ns, Symbol.toStringTag, { value: name, configurable: true });
    globals[name] = ns;
  }

  // Errors.
  const GPUError = iface('GPUError');
  members(GPUError, { get: { message: (s) => s.message } });
  const errorClass = (name) => {
    const C = iface(name, GPUError, { [name]: function (message) {
      if (!new.target) throw new TypeError(`Failed to construct '${name}': Please use the 'new' operator, this DOM object constructor cannot be called as a function.`);
      if (arguments.length < 1) throw new TypeError(`Failed to construct '${name}': 1 argument required, but only 0 present.`);
      S.set(this, { message: String(message) });
    } }[name]);
    return C;
  };
  const GPUValidationError = errorClass('GPUValidationError');
  const GPUOutOfMemoryError = errorClass('GPUOutOfMemoryError');
  const GPUInternalError = errorClass('GPUInternalError');
  const errorOf = (kind, message) => {
    const C = kind === 'validation' ? GPUValidationError : kind === 'out-of-memory' ? GPUOutOfMemoryError : GPUInternalError;
    return new C(message);
  };
  const GPUPipelineError = iface('GPUPipelineError', g.DOMException, function GPUPipelineError(message = '', options) {
    if (!new.target) throw new TypeError("Failed to construct 'GPUPipelineError': Please use the 'new' operator, this DOM object constructor cannot be called as a function.");
    const reason = options && options.reason;
    if (reason !== 'validation' && reason !== 'internal') throw new TypeError("Failed to construct 'GPUPipelineError': Failed to read the 'reason' property from 'GPUPipelineErrorInit': " + (reason === undefined ? 'Required member is undefined.' : `The provided value '${reason}' is not a valid enum value of type GPUPipelineErrorReason.`));
    const e = Reflect.construct(g.DOMException, [String(message), 'GPUPipelineError'], new.target);
    S.set(e, { reason });
    return e;
  });
  members(GPUPipelineError, { get: { reason: (s) => s.reason } });
  const GPUUncapturedErrorEvent = iface('GPUUncapturedErrorEvent', g.Event, function GPUUncapturedErrorEvent(type, init) {
    if (!new.target) throw new TypeError("Failed to construct 'GPUUncapturedErrorEvent': Please use the 'new' operator, this DOM object constructor cannot be called as a function.");
    if (!init || !(init.error instanceof GPUError)) throw new TypeError("Failed to construct 'GPUUncapturedErrorEvent': Failed to read the 'error' property from 'GPUUncapturedErrorEventInit': Required member is undefined.");
    const e = Reflect.construct(g.Event, [type, init], new.target);
    S.set(e, { error: init.error });
    return e;
  });
  members(GPUUncapturedErrorEvent, { get: { error: (s) => s.error } });
  const GPUDeviceLostInfo = iface('GPUDeviceLostInfo');
  members(GPUDeviceLostInfo, { get: { reason: (s) => s.reason, message: (s) => s.message } });

  function deliverErrors() {
    errorsPending = false;
    let list;
    try { list = JSON.parse(H('gpu', 'takeErrors')[1]); } catch (e) { return; }
    for (const [did, kind, message] of list) {
      const d = devices.get(did);
      if (!d) continue;
      const ev = new GPUUncapturedErrorEvent('uncapturederror', { error: errorOf(kind, message), cancelable: true });
      const s = S.get(d);
      if (typeof s.onerror === 'function') s.onerror.call(d, ev);
      d.dispatchEvent(ev);
    }
  }

  // Set-likes and limits.
  const GPUSupportedFeatures = iface('GPUSupportedFeatures');
  members(GPUSupportedFeatures, {
    get: { size: (s) => s.set.size },
    methods: [
      ['has', 1, (s, k) => s.set.has(String(k))],
      ['entries', 0, (s) => s.set.entries()],
      ['forEach', 1, function (s, cb, self) { for (const v of s.set) cb.call(self, v, v, this); }],
      ['keys', 0, (s) => s.set.values()],
      ['values', 0, (s) => s.set.values()],
    ],
  });
  Object.defineProperty(GPUSupportedFeatures.prototype, Symbol.iterator, { value: GPUSupportedFeatures.prototype.values, writable: true, configurable: true });
  const features = (list) => make(GPUSupportedFeatures, { set: new Set(list) }, false);
  const GPUSupportedLimits = iface('GPUSupportedLimits');
  members(GPUSupportedLimits, { get: Object.fromEntries((KEYS.GPUSupportedLimits || []).filter((k) => k !== 'constructor').map((k) => [k, (s) => s.limits[k]])) });
  const limits = (l) => make(GPUSupportedLimits, { limits: l }, false);
  const GPUAdapterInfo = iface('GPUAdapterInfo');
  members(GPUAdapterInfo, { get: Object.fromEntries(['vendor', 'architecture', 'device', 'description', 'subgroupMinSize', 'subgroupMaxSize', 'isFallbackAdapter'].map((k) => [k, (s) => s.info[k]])) });

  // ---- GPU and GPUAdapter -------------------------------------------------
  const GPU = iface('GPU');
  let wgsl = null;
  members(GPU, {
    get: {
      wgslLanguageFeatures: () => wgsl || (wgsl = Object.freeze(new Set(['packed_4x8_integer_dot_product', 'pointer_composite_access', 'readonly_and_readwrite_storage_textures', 'unrestricted_pointer_parameters']))),
    },
    methods: [
      ['requestAdapter', 0, (s, opts) => promise(() => {
        const r = call('requestAdapter', J(opts || {}));
        if (!r) return null;
        return make(GPUAdapter, { id: r.id, features: features(r.features), limits: limits(r.limits), info: make(GPUAdapterInfo, { info: r.info }, false), used: false }, false);
      })],
      ['getPreferredCanvasFormat', 0, () => 'bgra8unorm'],
    ],
  });
  const GPUAdapter = iface('GPUAdapter');
  members(GPUAdapter, {
    get: { features: (s) => s.features, limits: (s) => s.limits, info: (s) => s.info },
    methods: [
      ['requestDevice', 0, (s, desc) => promise(() => {
        const r = call('requestDevice', s.id, J(desc || {}));
        const d = make(GPUDevice, { id: r.id, label: (desc && desc.label) || '', features: features(r.features), limits: limits(r.limits), info: s.info, onerror: null }, false);
        const ds = S.get(d);
        ds.lost = new Promise((resolve) => { ds.loseWith = resolve; });
        ds.queue = make(GPUQueue, { id: r.id, device: d, label: '' }, false);
        devices.set(r.id, d);
        return d;
      }).catch(rejecting(GPUAdapter, 'requestDevice'))],
    ],
  });

  // ---- GPUDevice ------------------------------------------------------------
  const GPUDevice = iface('GPUDevice', g.EventTarget);
  const obj = (C, id, extra) => make(C, Object.assign({ id, label: '' }, extra));
  const lbl = (d) => (d && d.label !== undefined ? String(d.label) : '');
  function ext3(v) {
    if (v == null) return [1, 1, 1];
    if (typeof v[Symbol.iterator] === 'function') { const a = Array.from(v, Number); return [a[0], a.length > 1 ? a[1] : 1, a.length > 2 ? a[2] : 1]; }
    return [Number(v.width), v.height === undefined ? 1 : Number(v.height), v.depthOrArrayLayers === undefined ? 1 : Number(v.depthOrArrayLayers)];
  }
  function org(v) {
    if (v == null) return [0, 0, 0];
    if (typeof v[Symbol.iterator] === 'function') { const a = Array.from(v, Number); return [a[0] || 0, a[1] || 0, a[2] || 0]; }
    return [Number(v.x) || 0, Number(v.y) || 0, Number(v.z) || 0];
  }
  function color(v) {
    if (v == null) return [0, 0, 0, 0];
    if (typeof v[Symbol.iterator] === 'function') return Array.from(v, Number);
    return [Number(v.r), Number(v.g), Number(v.b), Number(v.a)];
  }
  const texInfo = (t) => t && Object.assign({}, t, { origin: org(t.origin) });
  members(GPUDevice, withLabel({
    get: {
      features: (s) => s.features, limits: (s) => s.limits, adapterInfo: (s) => s.info, lost: (s) => s.lost, queue: (s) => s.queue,
      onuncapturederror: (s) => s.onerror,
    },
    set: { onuncapturederror: (s, v) => { s.onerror = typeof v === 'function' ? v : null; } },
    methods: [
      ['createBuffer', 1, (s, d) => {
        const id = call('createBuffer', s.id, J(d));
        return obj(GPUBuffer, id, { label: lbl(d), device: s.id, size: Number(d.size), usage: Number(d.usage), mapState: d.mappedAtCreation ? 'mapped' : 'unmapped', write: !!d.mappedAtCreation, maps: [] });
      }],
      ['createTexture', 1, (s, d) => {
        const size = ext3(d.size);
        const id = call('createTexture', s.id, J(Object.assign({}, d, { size })));
        const dimension = d.dimension || '2d';
        return obj(GPUTexture, id, {
          label: lbl(d), width: size[0], height: size[1], depthOrArrayLayers: size[2], mipLevelCount: d.mipLevelCount === undefined ? 1 : Number(d.mipLevelCount),
          sampleCount: d.sampleCount === undefined ? 1 : Number(d.sampleCount), dimension, format: d.format, usage: Number(d.usage),
          textureBindingViewDimension: d.textureBindingViewDimension || (dimension === '1d' ? '1d' : dimension === '3d' ? '3d' : size[2] === 1 ? '2d' : '2d-array'),
        });
      }],
      ['createSampler', 0, (s, d) => obj(GPUSampler, call('createSampler', s.id, J(d || {})), { label: lbl(d) })],
      ['importExternalTexture', 1, () => { throw new Fail('OperationError: External textures are not supported.'); }],
      ['createBindGroupLayout', 1, (s, d) => obj(GPUBindGroupLayout, call('createBindGroupLayout', s.id, J(d)), { label: lbl(d) })],
      ['createPipelineLayout', 1, (s, d) => obj(GPUPipelineLayout, call('createPipelineLayout', s.id, J(d)), { label: lbl(d) })],
      ['createBindGroup', 1, (s, d) => {
        const entries = Array.from(d.entries || [], (e) => {
          const r = e.resource;
          let res;
          if (r instanceof GPUBuffer) res = { kind: 'buffer', id: idOf(r), offset: 0 };
          else if (r && S.has(r)) res = { kind: 'object', id: idOf(r) };
          else if (r && r.buffer) res = { kind: 'buffer', id: idOf(r.buffer), offset: r.offset === undefined ? 0 : Number(r.offset), size: r.size === undefined ? undefined : Number(r.size) };
          else res = { kind: 'none', id: 0 };
          return { binding: Number(e.binding), resource: res };
        });
        return obj(GPUBindGroup, call('createBindGroup', s.id, J({ label: d.label, layout: d.layout, entries })), { label: lbl(d) });
      }],
      ['createShaderModule', 1, (s, d) => {
        const [id, msgs] = call('createShaderModule', s.id, J({ label: d.label, code: String(d.code) }));
        return obj(GPUShaderModule, id, { label: lbl(d), messages: msgs });
      }],
      ['createComputePipeline', 1, (s, d) => obj(GPUComputePipeline, call('createComputePipeline', s.id, J(d), false), { label: lbl(d) })],
      ['createRenderPipeline', 1, (s, d) => obj(GPURenderPipeline, call('createRenderPipeline', s.id, J(d), false), { label: lbl(d) })],
      ['createComputePipelineAsync', 1, (s, d) => promise(() => obj(GPUComputePipeline, call('createComputePipeline', s.id, J(d), true), { label: lbl(d) })).catch(rejecting(GPUDevice, 'createComputePipelineAsync'))],
      ['createRenderPipelineAsync', 1, (s, d) => promise(() => obj(GPURenderPipeline, call('createRenderPipeline', s.id, J(d), true), { label: lbl(d) })).catch(rejecting(GPUDevice, 'createRenderPipelineAsync'))],
      ['createCommandEncoder', 0, (s, d) => obj(GPUCommandEncoder, call('createCommandEncoder', s.id, J(d || {})), { label: lbl(d), device: s.id })],
      ['createRenderBundleEncoder', 1, (s, d) => make(GPURenderBundleEncoder, { id: 0, label: lbl(d), cmds: [] }, false)],
      ['createQuerySet', 1, (s, d) => obj(GPUQuerySet, call('createQuerySet', s.id, J(d)), { label: lbl(d), type: d.type, count: Number(d.count) })],
      ['destroy', 0, function (s) {
        if (s.destroyed) return;
        s.destroyed = true;
        call('deviceDestroy', s.id);
        s.loseWith(make(GPUDeviceLostInfo, { reason: 'destroyed', message: 'Device was destroyed.' }, false));
      }],
      ['pushErrorScope', 1, (s, filter) => { call('pushErrorScope', s.id, String(filter)); }],
      // The scope comes off the stack now; the promise settles later.
      ['popErrorScope', 0, (s) => {
        let r;
        try {
          r = call('popErrorScope', s.id);
        } catch (e) {
          return promise(() => { throw e; }).catch(rejecting(GPUDevice, 'popErrorScope'));
        }
        return promise(() => (r ? errorOf(r[0], r[1]) : null));
      }],
    ],
  }));

  // ---- resources ------------------------------------------------------------
  const GPUBuffer = iface('GPUBuffer');
  const detach = (ab) => { try { if (ab.transfer) ab.transfer(); else structuredClone(ab, { transfer: [ab] }); } catch (e) { /* already detached */ } };
  members(GPUBuffer, withLabel({
    get: { size: (s) => s.size, usage: (s) => s.usage, mapState: (s) => s.mapState },
    methods: [
      ['mapAsync', 1, (s, mode, offset = 0, size) => {
        if (s.mapState !== 'unmapped') {
          try { call('bufferMap', s.id, 0, 0, 0); } catch (e) { /* records the validation error */ }
          return Promise.reject(domError('OperationError', s.mapState === 'pending' ? 'Buffer already has an outstanding map pending.' : 'Buffer is already mapped.'));
        }
        s.mapState = 'pending';
        const p = new Promise((resolve, reject) => {
          s.pending = { resolve, reject };
          queueMicrotask(() => {
            if (!s.pending) return;
            s.pending = null;
            try {
              call('bufferMap', s.id, Number(mode), Number(offset), size === undefined ? null : Number(size));
              s.mapState = 'mapped';
              s.write = (Number(mode) & 2) !== 0;
              resolve();
            } catch (e) {
              s.mapState = 'unmapped';
              reject(exception(e, GPUBuffer, 'mapAsync'));
            }
          });
        });
        return p;
      }],
      ['getMappedRange', 0, (s, offset = 0, size) => {
        if (s.mapState !== 'mapped') throw domError('OperationError', "Failed to execute 'getMappedRange' on 'GPUBuffer': getMappedRange failed");
        offset = Number(offset);
        size = size === undefined ? Math.max(0, s.size - offset) : Number(size);
        for (const m of s.maps) if (offset < m.offset + m.size && m.offset < offset + size) throw domError('OperationError', "Failed to execute 'getMappedRange' on 'GPUBuffer': getMappedRange failed");
        const bytes = call('bufferRange', s.id, offset, size);
        const ab = new ArrayBuffer(size);
        if (size) new Uint8Array(ab).set(strToBytes(bytes));
        s.maps.push({ offset, size, ab });
        return ab;
      }],
      ['unmap', 0, (s) => {
        if (s.pending) {
          const p = s.pending;
          s.pending = null;
          s.mapState = 'unmapped';
          p.reject(domError('AbortError', 'Buffer was unmapped before mapping was resolved.'));
          return;
        }
        if (s.mapState !== 'mapped') return;
        const writes = s.write ? s.maps.map((m) => [m.offset, bytesToStr(new Uint8Array(m.ab))]) : [];
        call('bufferUnmap', s.id, J(writes));
        for (const m of s.maps) detach(m.ab);
        s.maps = [];
        s.mapState = 'unmapped';
      }],
      ['destroy', 0, function (s) {
        if (s.mapState !== 'unmapped') this.unmap();
        call('bufferDestroy', s.id);
      }],
    ],
  }));
  const GPUTexture = iface('GPUTexture');
  members(GPUTexture, withLabel({
    get: Object.fromEntries(['width', 'height', 'depthOrArrayLayers', 'mipLevelCount', 'sampleCount', 'dimension', 'format', 'usage', 'textureBindingViewDimension'].map((k) => [k, (s) => s[k]])),
    methods: [
      ['createView', 0, (s, d) => obj(GPUTextureView, call('createView', s.id, J(d || {})), { label: lbl(d) })],
      ['destroy', 0, (s) => { call('textureDestroy', s.id); }],
    ],
  }));
  const plain = (name) => { const C = iface(name); members(C, withLabel({})); return C; };
  const GPUTextureView = plain('GPUTextureView');
  const GPUSampler = plain('GPUSampler');
  const GPUBindGroupLayout = plain('GPUBindGroupLayout');
  const GPUPipelineLayout = plain('GPUPipelineLayout');
  const GPUBindGroup = plain('GPUBindGroup');
  const GPUCommandBuffer = plain('GPUCommandBuffer');
  const GPURenderBundle = plain('GPURenderBundle');
  plain('GPUExternalTexture');
  const GPUQuerySet = iface('GPUQuerySet');
  members(GPUQuerySet, withLabel({ get: { type: (s) => s.type, count: (s) => s.count }, methods: [['destroy', 0, () => {}]] }));
  const GPUCompilationMessage = iface('GPUCompilationMessage');
  members(GPUCompilationMessage, { get: Object.fromEntries(['message', 'type', 'lineNum', 'linePos', 'offset', 'length'].map((k) => [k, (s) => s[k]])) });
  const GPUCompilationInfo = iface('GPUCompilationInfo');
  members(GPUCompilationInfo, { get: { messages: (s) => s.messages } });
  const GPUShaderModule = iface('GPUShaderModule');
  members(GPUShaderModule, withLabel({
    methods: [['getCompilationInfo', 0, (s) => promise(() => make(GPUCompilationInfo, {
      messages: Object.freeze(s.messages.map(([type, message, lineNum, linePos, offset, length]) => make(GPUCompilationMessage, { type, message, lineNum, linePos, offset, length }, false))),
    }, false))]],
  }));
  for (const name of ['GPURenderPipeline', 'GPUComputePipeline']) {
    const C = iface(name);
    members(C, withLabel({ methods: [['getBindGroupLayout', 1, (s, i) => obj(GPUBindGroupLayout, call('getBindGroupLayout', s.id, Number(i)), {})]] }));
  }
  const GPURenderPipeline = globals.GPURenderPipeline;
  const GPUComputePipeline = globals.GPUComputePipeline;

  // ---- encoding ---------------------------------------------------------------
  const GPUCommandEncoder = iface('GPUCommandEncoder');
  const debug = (op) => [op, op === 'popDebugGroup' ? 0 : 1, (s, l) => { if (s.cmds) s.cmds.push(l === undefined ? [op] : [op, String(l)]); else call(op, s.id, l === undefined ? '' : String(l)); }];
  const bufCopy = (b) => b && { buffer: b.buffer, offset: b.offset === undefined ? 0 : Number(b.offset), bytesPerRow: b.bytesPerRow, rowsPerImage: b.rowsPerImage };
  members(GPUCommandEncoder, withLabel({
    methods: [
      ['beginRenderPass', 1, (s, d) => {
        const desc = {
          label: d.label,
          colorAttachments: Array.from(d.colorAttachments || [], (c) => c && Object.assign({}, c, { clearValue: color(c.clearValue) })),
          depthStencilAttachment: d.depthStencilAttachment || null,
          occlusionQuerySet: d.occlusionQuerySet,
        };
        return make(GPURenderPassEncoder, { id: 0, label: lbl(d), enc: s.id, desc, cmds: [] }, false);
      }],
      ['beginComputePass', 0, (s, d) => make(GPUComputePassEncoder, { id: 0, label: lbl(d), enc: s.id, desc: { label: d && d.label }, cmds: [] }, false)],
      ['copyBufferToBuffer', 3, (s, src, a, b, c, e) => {
        // (source, destination, size) or (source, sourceOffset, destination, destinationOffset, size).
        if (S.has(a)) call('copyBufferToBuffer', s.id, idOf(src), 0, idOf(a), 0, b === undefined ? null : Number(b));
        else call('copyBufferToBuffer', s.id, idOf(src), Number(a), idOf(b), Number(c), e === undefined ? null : Number(e));
      }],
      ['copyBufferToTexture', 3, (s, src, dst, size) => { call('copyBufferToTexture', s.id, J(bufCopy(src)), J(texInfo(dst)), J(ext3(size))); }],
      ['copyTextureToBuffer', 3, (s, src, dst, size) => { call('copyTextureToBuffer', s.id, J(texInfo(src)), J(bufCopy(dst)), J(ext3(size))); }],
      ['copyTextureToTexture', 3, (s, src, dst, size) => { call('copyTextureToTexture', s.id, J(texInfo(src)), J(texInfo(dst)), J(ext3(size))); }],
      ['clearBuffer', 1, (s, b, offset = 0, size) => { call('clearBuffer', s.id, idOf(b), Number(offset), size === undefined ? null : Number(size)); }],
      ['resolveQuerySet', 5, (s, q, first, count, dst, off) => { call('resolveQuerySet', s.id, idOf(q), Number(first), Number(count), idOf(dst), Number(off)); }],
      debug('pushDebugGroup'), debug('popDebugGroup'), debug('insertDebugMarker'),
      ['finish', 0, (s, d) => obj(GPUCommandBuffer, call('finish', s.id), { label: lbl(d) })],
    ],
  }));
  const offsets = (o, start, len) => {
    if (o === undefined) return [];
    const a = Array.from(o, Number);
    return start === undefined ? a : a.slice(Number(start), Number(start) + Number(len));
  };
  const drawing = [
    ['setPipeline', 1, (s, p) => { s.cmds.push(['setPipeline', idOf(p)]); }],
    ['setBindGroup', 2, (s, i, bg, o, start, len) => { s.cmds.push(['setBindGroup', Number(i), bg ? idOf(bg) : 0, offsets(o, start, len)]); }],
    ['setVertexBuffer', 2, (s, slot, b, offset = 0, size) => { s.cmds.push(['setVertexBuffer', Number(slot), b ? idOf(b) : 0, Number(offset), size === undefined ? null : Number(size)]); }],
    ['setIndexBuffer', 2, (s, b, format, offset = 0, size) => { s.cmds.push(['setIndexBuffer', idOf(b), String(format), Number(offset), size === undefined ? null : Number(size)]); }],
    ['draw', 1, (s, v, i = 1, fv = 0, fi = 0) => { s.cmds.push(['draw', Number(v), Number(i), Number(fv), Number(fi)]); }],
    ['drawIndexed', 1, (s, c, i = 1, f = 0, b = 0, fi = 0) => { s.cmds.push(['drawIndexed', Number(c), Number(i), Number(f), Number(b), Number(fi)]); }],
    ['drawIndirect', 2, (s, b, off) => { s.cmds.push(['drawIndirect', idOf(b), Number(off)]); }],
    ['drawIndexedIndirect', 2, (s, b, off) => { s.cmds.push(['drawIndexedIndirect', idOf(b), Number(off)]); }],
    debug('pushDebugGroup'), debug('popDebugGroup'), debug('insertDebugMarker'),
  ];
  const GPURenderPassEncoder = iface('GPURenderPassEncoder');
  members(GPURenderPassEncoder, withLabel({
    methods: [
      ...drawing,
      ['setViewport', 6, (s, x, y, w, h, mn, mx) => { s.cmds.push(['setViewport', +x, +y, +w, +h, +mn, +mx]); }],
      ['setScissorRect', 4, (s, x, y, w, h) => { s.cmds.push(['setScissorRect', +x, +y, +w, +h]); }],
      ['setBlendConstant', 1, (s, c) => { s.cmds.push(['setBlendConstant', ...color(c)]); }],
      ['setStencilReference', 1, (s, r) => { s.cmds.push(['setStencilReference', Number(r)]); }],
      ['beginOcclusionQuery', 1, (s, i) => { s.cmds.push(['beginOcclusionQuery', Number(i)]); }],
      ['endOcclusionQuery', 0, (s) => { s.cmds.push(['endOcclusionQuery']); }],
      // Each bundle starts from a clean state, and leaves the pass with one.
      ['executeBundles', 1, (s, bundles) => {
        for (const b of bundles) s.cmds.push(['resetState'], ...(S.get(b) || { cmds: [] }).cmds);
        s.cmds.push(['resetState']);
      }],
      ['writeTimestamp', 2, () => {}],
      ['setImmediates', 2, () => {}],
      ['end', 0, (s) => {
        if (s.ended) return;
        s.ended = true;
        call('renderPass', s.enc, J(s.desc), J(s.cmds));
      }],
    ],
  }));
  const GPUComputePassEncoder = iface('GPUComputePassEncoder');
  members(GPUComputePassEncoder, withLabel({
    methods: [
      ['setPipeline', 1, (s, p) => { s.cmds.push(['setPipeline', idOf(p)]); }],
      ['setBindGroup', 2, (s, i, bg, o, start, len) => { s.cmds.push(['setBindGroup', Number(i), bg ? idOf(bg) : 0, offsets(o, start, len)]); }],
      ['dispatchWorkgroups', 1, (s, x, y = 1, z = 1) => { s.cmds.push(['dispatchWorkgroups', Number(x), Number(y), Number(z)]); }],
      ['dispatchWorkgroupsIndirect', 2, (s, b, off) => { s.cmds.push(['dispatchWorkgroupsIndirect', idOf(b), Number(off)]); }],
      debug('pushDebugGroup'), debug('popDebugGroup'), debug('insertDebugMarker'),
      ['writeTimestamp', 2, () => {}],
      ['setImmediates', 2, () => {}],
      ['end', 0, (s) => {
        if (s.ended) return;
        s.ended = true;
        call('computePass', s.enc, J(s.desc), J(s.cmds));
      }],
    ],
  }));
  const GPURenderBundleEncoder = iface('GPURenderBundleEncoder');
  members(GPURenderBundleEncoder, withLabel({
    methods: [...drawing, ['setImmediates', 2, () => {}], ['finish', 0, (s, d) => make(GPURenderBundle, { id: 0, label: lbl(d), cmds: s.cmds.slice() }, false)]],
  }));

  // ---- GPUQueue ---------------------------------------------------------------
  const GPUQueue = iface('GPUQueue');
  function bytesOf(data, offset, size, m) {
    let u8;
    let unit = 1;
    if (data instanceof ArrayBuffer || (typeof SharedArrayBuffer !== 'undefined' && data instanceof SharedArrayBuffer)) u8 = new Uint8Array(data);
    else if (ArrayBuffer.isView(data)) {
      unit = data.BYTES_PER_ELEMENT || 1;
      u8 = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    } else throw new TypeError(`Failed to execute '${m}' on 'GPUQueue': parameter 3 is not of type '(ArrayBuffer or ArrayBufferView)'.`);
    const start = Number(offset || 0) * unit;
    const len = size === undefined ? u8.length - start : Number(size) * unit;
    if (start > u8.length || start + len > u8.length) throw domError('OperationError', `Failed to execute '${m}' on 'GPUQueue': The data is out of bounds.`);
    return u8.subarray(start, start + len);
  }
  members(GPUQueue, withLabel({
    methods: [
      ['submit', 1, (s, bufs) => { call('submit', s.id, Array.from(bufs, idOf)); }],
      ['onSubmittedWorkDone', 0, (s) => promise(() => { call('onSubmittedWorkDone', s.id); })],
      ['writeBuffer', 3, (s, b, off, data, dataOffset, size) => { call('writeBuffer', idOf(b), Number(off), bytesToStr(bytesOf(data, dataOffset, size, 'writeBuffer'))); }],
      ['writeTexture', 4, (s, dst, data, layout, size) => {
        const u8 = bytesOf(data, 0, undefined, 'writeTexture');
        call('writeTexture', J(texInfo(dst)), bytesToStr(u8), J(layout || {}), J(ext3(size)));
      }],
      ['copyExternalImageToTexture', 3, (s, src, dst, size) => {
        const source = src && src.source;
        const opts = { flipY: !!src.flipY, premultipliedAlpha: !!dst.premultipliedAlpha, x: org(src.origin)[0], y: org(src.origin)[1] };
        const dest = J(texInfo(dst));
        if (source instanceof g.ImageData) {
          call('writeTextureRgba', dest, J(ext3(size)), bytesToStr(new Uint8Array(source.data.buffer, source.data.byteOffset, source.data.byteLength)), source.width, J(opts));
          return;
        }
        let r;
        try {
          r = sourceOf(source, 'copyExternalImageToTexture');
        } catch (e) {
          if (e instanceof TypeError) throw new TypeError("Failed to execute 'copyExternalImageToTexture' on 'GPUQueue': Failed to read the 'source' property from 'GPUCopyExternalImageSourceInfo': The provided value is not of type '(HTMLCanvasElement or HTMLImageElement or HTMLVideoElement or ImageBitmap or ImageData or OffscreenCanvas or VideoFrame)'.");
          throw e;
        }
        if (!r) return;
        const res = call('copyExternal', r[0], r[1], dest, J(ext3(size)), J(opts));
        if (res === 'tainted') throw domError('SecurityError', "Failed to execute 'copyExternalImageToTexture' on 'GPUQueue': The external image is tainted by cross-origin data.");
      }],
    ],
  }));

  // ---- GPUCanvasContext ----------------------------------------------------------
  const GPUCanvasContext = iface('GPUCanvasContext');
  members(GPUCanvasContext, {
    get: { canvas: (s) => s.canvas },
    methods: [
      ['configure', 1, (s, cfg) => {
        if (!cfg || !(cfg.device instanceof GPUDevice)) throw new TypeError("Failed to execute 'configure' on 'GPUCanvasContext': Failed to read the 'device' property from 'GPUCanvasConfiguration': " + (cfg && cfg.device !== undefined ? "Failed to convert value to 'GPUDevice'." : 'Required member is undefined.'));
        const c = {
          device: cfg.device, format: cfg.format, usage: cfg.usage === undefined ? 16 : Number(cfg.usage), viewFormats: Array.from(cfg.viewFormats || []),
          colorSpace: cfg.colorSpace || 'srgb', toneMapping: { mode: (cfg.toneMapping && cfg.toneMapping.mode) || 'standard' }, alphaMode: cfg.alphaMode || 'opaque',
        };
        call('configure', s.node, J({ device: c.device, format: c.format, usage: c.usage, alphaMode: c.alphaMode, viewFormats: c.viewFormats }));
        s.config = c;
        s.texture = null;
        registerSurface(s.canvas);
      }],
      ['unconfigure', 0, (s) => { call('unconfigure', s.node); s.config = null; s.texture = null; }],
      ['getConfiguration', 0, (s) => (s.config ? Object.assign({}, s.config, { viewFormats: s.config.viewFormats.slice(), toneMapping: Object.assign({}, s.config.toneMapping) }) : null)],
      ['getCurrentTexture', 0, (s) => {
        if (!s.config) throw domError('InvalidStateError', "Failed to execute 'getCurrentTexture' on 'GPUCanvasContext': context is not configured");
        const [w, h] = canvasSize(s.canvas);
        if (s.texture) return s.texture;
        const id = call('currentTexture', s.node, w, h);
        // The texture goes to the canvas, and expires, after this task.
        addTimer(() => { s.texture = null; H('gpu', 'present', s.node); }, 0, [], false);
        s.texture = make(GPUTexture, {
          id, label: '', width: w, height: h, depthOrArrayLayers: 1, mipLevelCount: 1, sampleCount: 1, dimension: '2d', format: s.config.format, usage: s.config.usage, textureBindingViewDimension: '2d',
        }, false);
        return s.texture;
      }],
    ],
  });

  const gpu = make(GPU, {}, false);
  return {
    globals,
    gpu,
    // A canvas's 'webgpu' context.
    create(canvas) {
      return make(GPUCanvasContext, { canvas, node: nid(canvas), config: null, texture: null }, false);
    },
  };
});
