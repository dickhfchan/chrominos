//! WebGL contexts drawing on the GPU (FR-WEBGL-1). Skipped without a GPU.

use chrominos_webgl::consts::*;
use chrominos_webgl::{Attrs, Context, Value, latin1};

fn ctx(webgl2: bool, w: u32, h: u32) -> Option<Context> {
    let attrs = Attrs { alpha: true, depth: true, stencil: false, antialias: false, premultiplied: true, preserve: false };
    Context::new(webgl2, attrs, w, h)
}

fn n(v: f64) -> Value {
    Value::Num(v)
}
fn s(v: &str) -> Value {
    Value::Str(v.into())
}
fn f32s(v: &[f32]) -> Value {
    latin1(&v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>())
}
fn id(v: Value) -> f64 {
    match v {
        Value::Num(x) => x,
        other => panic!("not an id: {other:?}"),
    }
}

fn program(c: &mut Context, vs: &str, fs: &str) -> f64 {
    let p = id(c.call("createProgram", &[]));
    for (ty, src) in [(VERTEX_SHADER, vs), (FRAGMENT_SHADER, fs)] {
        let sh = id(c.call("createShader", &[n(f64::from(ty))]));
        c.call("shaderSource", &[n(sh), s(src)]);
        c.call("compileShader", &[n(sh)]);
        assert_eq!(c.call("getShaderParameter", &[n(sh), n(f64::from(COMPILE_STATUS))]), Value::Bool(true), "{:?}", c.call("getShaderInfoLog", &[n(sh)]));
        c.call("attachShader", &[n(p), n(sh)]);
    }
    c.call("linkProgram", &[n(p)]);
    assert_eq!(c.call("getProgramParameter", &[n(p), n(f64::from(LINK_STATUS))]), Value::Bool(true), "{:?}", c.call("getProgramInfoLog", &[n(p)]));
    c.call("useProgram", &[n(p)]);
    p
}

fn pixel(c: &mut Context, x: i32, y: i32) -> Vec<u8> {
    let v = c.call("readPixels", &[n(f64::from(x)), n(f64::from(y)), n(1.0), n(1.0), n(f64::from(RGBA)), n(f64::from(UNSIGNED_BYTE))]);
    match v {
        Value::Str(s) => s.chars().map(|c| c as u32 as u8).collect(),
        other => panic!("readPixels: {other:?}"),
    }
}

#[test]
fn clear_and_triangle() {
    let Some(mut c) = ctx(false, 64, 64) else { return };
    c.call("clearColor", &[n(0.0), n(0.0), n(1.0), n(1.0)]);
    c.call("clear", &[n(f64::from(COLOR_BUFFER_BIT))]);
    assert_eq!(pixel(&mut c, 1, 1), [0, 0, 255, 255]);
    let p = program(
        &mut c,
        "attribute vec2 pos; void main() { gl_Position = vec4(pos, 0.0, 1.0); }",
        "precision mediump float; uniform vec4 color; void main() { gl_FragColor = color; }",
    );
    let b = id(c.call("createBuffer", &[]));
    c.call("bindBuffer", &[n(f64::from(ARRAY_BUFFER)), n(b)]);
    // The lower-left half of the canvas.
    c.call("bufferData", &[n(f64::from(ARRAY_BUFFER)), f32s(&[-1.0, -1.0, 1.0, -1.0, -1.0, 1.0]), n(f64::from(STATIC_DRAW))]);
    let loc = id(c.call("getAttribLocation", &[n(p), s("pos")]));
    c.call("enableVertexAttribArray", &[n(loc)]);
    c.call("vertexAttribPointer", &[n(loc), n(2.0), n(f64::from(FLOAT)), Value::Bool(false), n(0.0), n(0.0)]);
    let ul = c.call("getUniformLocation", &[n(p), s("color")]);
    let Value::Arr(ul) = ul else { panic!("no location") };
    c.call("uniform", &[n(p), ul[1].clone(), s("f"), n(4.0), n(1.0), Value::Arr(vec![n(1.0), n(0.0), n(0.0), n(1.0)])]);
    c.call("drawArrays", &[n(f64::from(TRIANGLES)), n(0.0), n(3.0)]);
    assert_eq!(c.call("getError", &[]), n(0.0));
    // GL rows count from the bottom: (2, 2) is inside, (60, 60) outside.
    assert_eq!(pixel(&mut c, 2, 2), [255, 0, 0, 255]);
    assert_eq!(pixel(&mut c, 60, 60), [0, 0, 255, 255]);
    // The page sees the top row first: the red corner is bottom-left.
    let (w, _, px) = c.snapshot();
    let at = |x: u32, y: u32| px[((y * w + x) * 4) as usize..][..4].to_vec();
    assert_eq!(at(2, 61), [255, 0, 0, 255]);
    assert_eq!(at(61, 2), [0, 0, 255, 255]);
}

#[test]
fn textures_and_framebuffers() {
    let Some(mut c) = ctx(true, 16, 16) else { return };
    // A 2×2 texture: red, green / blue, white.
    let t = id(c.call("createTexture", &[]));
    c.call("bindTexture", &[n(f64::from(TEXTURE_2D)), n(t)]);
    let texels = [255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255];
    c.call("texImage", &[n(f64::from(TEXTURE_2D)), n(0.0), n(f64::from(RGBA)), n(2.0), n(2.0), n(1.0), n(0.0), n(f64::from(RGBA)), n(f64::from(UNSIGNED_BYTE)), latin1(&texels)]);
    c.call("texParameter", &[n(f64::from(TEXTURE_2D)), n(f64::from(TEXTURE_MIN_FILTER)), n(f64::from(NEAREST))]);
    c.call("texParameter", &[n(f64::from(TEXTURE_2D)), n(f64::from(TEXTURE_MAG_FILTER)), n(f64::from(NEAREST))]);
    // Render into a texture through a framebuffer.
    let target = id(c.call("createTexture", &[]));
    c.call("bindTexture", &[n(f64::from(TEXTURE_2D)), n(target)]);
    c.call("texImage", &[n(f64::from(TEXTURE_2D)), n(0.0), n(f64::from(RGBA)), n(16.0), n(16.0), n(1.0), n(0.0), n(f64::from(RGBA)), n(f64::from(UNSIGNED_BYTE)), Value::Null]);
    let fb = id(c.call("createFramebuffer", &[]));
    c.call("bindFramebuffer", &[n(f64::from(FRAMEBUFFER)), n(fb)]);
    c.call("framebufferTexture2D", &[n(f64::from(FRAMEBUFFER)), n(f64::from(COLOR_ATTACHMENT0)), n(f64::from(TEXTURE_2D)), n(target), n(0.0)]);
    assert_eq!(c.call("checkFramebufferStatus", &[n(f64::from(FRAMEBUFFER))]), n(f64::from(FRAMEBUFFER_COMPLETE)));
    c.call("bindTexture", &[n(f64::from(TEXTURE_2D)), n(t)]);
    program(
        &mut c,
        "#version 300 es\nin vec2 pos; out vec2 uv; void main() { uv = pos * 0.5 + 0.5; gl_Position = vec4(pos, 0, 1); }",
        "#version 300 es\nprecision highp float; in vec2 uv; uniform sampler2D tex; out vec4 o; void main() { o = texture(tex, uv); }",
    );
    let b = id(c.call("createBuffer", &[]));
    c.call("bindBuffer", &[n(f64::from(ARRAY_BUFFER)), n(b)]);
    c.call("bufferData", &[n(f64::from(ARRAY_BUFFER)), f32s(&[-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0]), n(f64::from(STATIC_DRAW))]);
    c.call("enableVertexAttribArray", &[n(0.0)]);
    c.call("vertexAttribPointer", &[n(0.0), n(2.0), n(f64::from(FLOAT)), Value::Bool(false), n(0.0), n(0.0)]);
    c.call("drawArrays", &[n(f64::from(TRIANGLE_STRIP)), n(0.0), n(4.0)]);
    assert_eq!(c.call("getError", &[]), n(0.0));
    // Texel row 0 is the bottom: red, green; row 1: blue, white.
    assert_eq!(pixel(&mut c, 2, 2), [255, 0, 0, 255]);
    assert_eq!(pixel(&mut c, 13, 2), [0, 255, 0, 255]);
    assert_eq!(pixel(&mut c, 2, 13), [0, 0, 255, 255]);
    assert_eq!(pixel(&mut c, 13, 13), [255, 255, 255, 255]);
}

#[test]
fn errors_and_parameters() {
    let Some(mut c) = ctx(false, 8, 8) else { return };
    c.call("enable", &[n(12345.0)]);
    assert_eq!(c.call("getError", &[]), n(f64::from(INVALID_ENUM)));
    assert_eq!(c.call("getError", &[]), n(0.0));
    c.call("drawArrays", &[n(f64::from(TRIANGLES)), n(0.0), n(3.0)]);
    assert_eq!(c.call("getError", &[]), n(f64::from(INVALID_OPERATION)));
    assert_eq!(c.call("getParameter", &[n(f64::from(VERSION))]), s("WebGL 1.0 (OpenGL ES 2.0 Chromium)"));
    assert_eq!(c.call("getParameter", &[n(f64::from(MAX_TEXTURE_SIZE))]), n(16384.0));
}

#[test]
fn interleaved_attributes() {
    let Some(mut c) = ctx(false, 16, 16) else { return };
    let p = program(
        &mut c,
        "attribute vec2 pos; attribute vec3 col; varying vec3 v; void main() { v = col; gl_Position = vec4(pos, 0.0, 1.0); }",
        "precision mediump float; varying vec3 v; void main() { gl_FragColor = vec4(v, 1.0); }",
    );
    let b = id(c.call("createBuffer", &[]));
    c.call("bindBuffer", &[n(f64::from(ARRAY_BUFFER)), n(b)]);
    // A full-screen triangle pair, every vertex (0.2, 0.4, 0.6).
    let v = |x: f32, y: f32| [x, y, 0.2, 0.4, 0.6];
    let data: Vec<f32> = [v(-1.0, -1.0), v(3.0, -1.0), v(-1.0, 3.0)].concat();
    c.call("bufferData", &[n(f64::from(ARRAY_BUFFER)), f32s(&data), n(f64::from(STATIC_DRAW))]);
    for (name, size, off) in [("pos", 2.0, 0.0), ("col", 3.0, 8.0)] {
        let loc = id(c.call("getAttribLocation", &[n(p), s(name)]));
        c.call("enableVertexAttribArray", &[n(loc)]);
        c.call("vertexAttribPointer", &[n(loc), n(size), n(f64::from(FLOAT)), Value::Bool(false), n(20.0), n(off)]);
    }
    c.call("drawArrays", &[n(f64::from(TRIANGLES)), n(0.0), n(3.0)]);
    assert_eq!(pixel(&mut c, 8, 8), [51, 102, 153, 255]);
}

