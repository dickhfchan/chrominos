// WebAssembly cases for the Chrome oracle (scripts/js-oracle.py wasm),
// SRS FR-WASM-1. Each case is an expression; a promise's settled value is
// recorded, a rejection as "rejects <name>". Helpers are global.

// (module (func (export "add") (param i32 i32) (result i32)
//   local.get 0 local.get 1 i32.add))
const ADD = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 7, 1, 96, 2, 127, 127, 1, 127, 3, 2, 1, 0, 7, 7, 1, 3, 97, 100, 100, 0, 0, 10, 9, 1, 7, 0, 32, 0, 32, 1, 106, 11]);
// (module (import "env" "f" (func $f (param i32) (result i32)))
//   (memory (export "m") 1) (func (export "g") (result i32) i32.const 5 call $f))
const IMPORTS = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 10, 2, 96, 1, 127, 1, 127, 96, 0, 1, 127, 2, 9, 1, 3, 101, 110, 118, 1, 102, 0, 0, 3, 2, 1, 1, 5, 3, 1, 0, 1, 7, 9, 2, 1, 109, 2, 0, 1, 103, 0, 1, 10, 8, 1, 6, 0, 65, 5, 16, 0, 11]);
// (module (func (export "t") unreachable))
const TRAP = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 4, 1, 96, 0, 0, 3, 2, 1, 0, 7, 5, 1, 1, 116, 0, 0, 10, 5, 1, 3, 0, 0, 11]);
const BAD_VERSION = new Uint8Array([0, 97, 115, 109, 2, 0, 0, 0]);
const WASM = { 'content-type': 'application/wasm' };
// A promise's rejection as "name: message", or its value.
function why(p) { return p.then((v) => v, (e) => e.name + ': ' + e.message); }
function msg(f) { try { f(); return 'ok'; } catch (e) { return e.name + ': ' + e.message; } }

const CASES = [
  // The namespace.
  "JSON.stringify(Object.getOwnPropertyNames(WebAssembly).sort())", "String(WebAssembly)",
  "['compile', 'instantiate', 'validate', 'compileStreaming', 'instantiateStreaming'].map((k) => WebAssembly[k].length).join()",
  "String(WebAssembly.instantiate)", "String(WebAssembly.compileStreaming)",
  "JSON.stringify(Object.getOwnPropertyDescriptor(WebAssembly, 'instantiateStreaming'), (k, v) => typeof v === 'function' ? 'fn' : v)",
  // Synchronous compilation and instantiation.
  "WebAssembly.validate(ADD)", "WebAssembly.validate(new Uint8Array([1, 2, 3]))",
  "new WebAssembly.Instance(new WebAssembly.Module(ADD)).exports.add(2, 40)",
  "String(new WebAssembly.Module(ADD))", "JSON.stringify(WebAssembly.Module.exports(new WebAssembly.Module(ADD)))",
  "JSON.stringify(WebAssembly.Module.imports(new WebAssembly.Module(IMPORTS)))",
  "msg(() => new WebAssembly.Module(BAD_VERSION))", "msg(() => new WebAssembly.Instance(new WebAssembly.Module(IMPORTS)))",
  // The promise API.
  "WebAssembly.instantiate(ADD).then((r) => Object.keys(r).join() + ' ' + r.instance.exports.add(1, 2))",
  "WebAssembly.instantiate(ADD.buffer).then((r) => r.instance.exports.add(3, 4))",
  "WebAssembly.compile(ADD).then((m) => WebAssembly.instantiate(m)).then((i) => String(i) + ' ' + i.exports.add(5, 6))",
  "WebAssembly.instantiate(IMPORTS, { env: { f: (x) => x * 10 } }).then((r) => [r.instance.exports.g(), r.instance.exports.m.buffer.byteLength].join())",
  "why(WebAssembly.compile(BAD_VERSION))", "why(WebAssembly.compile(5))", "why(WebAssembly.instantiate(IMPORTS))",
  "why(WebAssembly.instantiate(IMPORTS, { env: { f: 5 } }))",
  "why(WebAssembly.instantiate(TRAP).then((r) => r.instance.exports.t()))",
  "(() => { const order = []; const p = WebAssembly.compile(ADD).then(() => order.push('compiled')); order.push('sync'); return p.then(() => order.join()); })()",
  // Streaming from a Response.
  "WebAssembly.instantiateStreaming(new Response(ADD, { headers: WASM })).then((r) => Object.keys(r).join() + ' ' + r.instance.exports.add(1, 2))",
  "WebAssembly.compileStreaming(Promise.resolve(new Response(ADD, { headers: WASM }))).then(String)",
  "why(WebAssembly.compileStreaming(5))", "why(WebAssembly.instantiateStreaming({}))",
  "why(WebAssembly.compileStreaming(new Response(ADD, { status: 404, headers: WASM })))",
  "why(WebAssembly.compileStreaming(new Response(ADD)))",
  "why(WebAssembly.compileStreaming(new Response(ADD, { headers: { 'content-type': 'application/wasm; charset=x' } })))",
  "why((async () => { const r = new Response(ADD, { headers: WASM }); await r.arrayBuffer(); return WebAssembly.compileStreaming(r); })())",
  "why(WebAssembly.compileStreaming(new Response(new Uint8Array([1, 2, 3]), { headers: WASM })))",
  // Memory, Table, Global.
  "(() => { const m = new WebAssembly.Memory({ initial: 1, maximum: 4 }); return [m.grow(1), m.buffer.byteLength].join(); })()",
  "msg(() => new WebAssembly.Memory({ initial: 2, maximum: 1 }))",
  "(() => { const t = new WebAssembly.Table({ initial: 2, element: 'anyfunc' }); return [t.length, t.get(0), t.grow(1), t.length].join(); })()",
  "(() => { const g = new WebAssembly.Global({ value: 'i32', mutable: true }, 7); g.value = 9; return g.value; })()",
  "(() => { const g = new WebAssembly.Global({ value: 'i64' }, 5n); return typeof g.value + ' ' + g.value; })()",
  "msg(() => { const g = new WebAssembly.Global({ value: 'i32' }, 1); g.value = 2; })",
  "String(new WebAssembly.CompileError('x'))", "new WebAssembly.RuntimeError('r') instanceof Error",
];
