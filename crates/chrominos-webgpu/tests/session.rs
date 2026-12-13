//! The WebGPU session through its script interface (ADR-0057): the calls
//! webgpu.js makes, with descriptors as JSON. Skipped without a GPU adapter.

use chrominos_webgpu::{Session, bytes_of, latin1};
use serde_json::{Value as J, json};

/// A session with a device, or `None` without a GPU adapter.
fn device() -> Option<(Session, J)> {
    let mut s = Session::new();
    let a = s.call("requestAdapter", &[json!({})]).ok()?;
    let aid = a.get("id")?.clone();
    let d = s.call("requestDevice", &[aid, json!({})]).expect("device");
    Some((s, d["id"].clone()))
}

fn read(s: &mut Session, dev: &J, src: &J, size: u64) -> Vec<u8> {
    let out = s.call("createBuffer", &[dev.clone(), json!({"size": size, "usage": 1 | 8})]).unwrap();
    let enc = s.call("createCommandEncoder", &[dev.clone(), json!({})]).unwrap();
    s.call("copyBufferToBuffer", &[enc.clone(), src.clone(), json!(0), out.clone(), json!(0), json!(size)]).unwrap();
    let cb = s.call("finish", &[enc]).unwrap();
    s.call("submit", &[dev.clone(), json!([cb])]).unwrap();
    s.call("bufferMap", &[out.clone(), json!(1), json!(0), json!(size)]).unwrap();
    let r = s.call("bufferRange", &[out.clone(), json!(0), json!(size)]).unwrap();
    bytes_of(r.as_str().unwrap())
}

#[test]
fn write_then_compute() {
    let Some((mut s, dev)) = device() else { return };
    let code = "@group(0) @binding(0) var<storage, read_write> v: array<u32>; @compute @workgroup_size(4) fn main(@builtin(global_invocation_id) i: vec3u) { v[i.x] = v[i.x] * 2u + i.x; }";
    let m = s.call("createShaderModule", &[dev.clone(), json!({"code": code})]).unwrap();
    let p = s.call("createComputePipeline", &[dev.clone(), json!({"layout": "auto", "compute": {"module": m[0], "entryPoint": "main"}}), json!(false)]).unwrap();
    let b = s.call("createBuffer", &[dev.clone(), json!({"size": 32, "usage": 128 | 4 | 8})]).unwrap();
    let data: Vec<u8> = (1u32..=8).flat_map(u32::to_le_bytes).collect();
    s.call("writeBuffer", &[b.clone(), json!(0), J::String(latin1(&data))]).unwrap();
    let layout = s.call("getBindGroupLayout", &[p.clone(), json!(0)]).unwrap();
    let g = s.call("createBindGroup", &[dev.clone(), json!({"layout": layout, "entries": [{"binding": 0, "resource": {"kind": "buffer", "id": b, "offset": 0}}]})]).unwrap();
    let enc = s.call("createCommandEncoder", &[dev.clone(), json!({})]).unwrap();
    s.call("computePass", &[enc.clone(), json!({}), json!([["setPipeline", p], ["setBindGroup", 0, g, []], ["dispatchWorkgroups", 2]])]).unwrap();
    let cb = s.call("finish", &[enc]).unwrap();
    s.call("submit", &[dev.clone(), json!([cb])]).unwrap();
    let out = read(&mut s, &dev, &b, 32);
    let v: Vec<u32> = out.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    assert_eq!(v, [2, 5, 8, 11, 14, 17, 20, 23]);
    assert!(s.take_errors().is_empty(), "{:?}", s.take_errors());
}
