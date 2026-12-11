// GPU rasterisation of the display list (ADR-0036).
//
// Three pipelines share the coverage functions below:
// * `shape`: rectangles, rounded rectangles and rings with analytic
//   coverage (the area of each pixel a rectangle covers; an estimated
//   distance to an elliptical corner);
// * `tex`: textured quads, either premultiplied colour (images, patches the
//   CPU drew, layers) or a coverage mask tinted with a colour (glyphs);
// * `path`: paths (polygons, stroke outlines) as edges, each pixel's
//   coverage the share of 4×4 samples inside by the fill rule.
// Both are clipped by an optional rounded rectangle; rectangular clips are
// scissor rectangles.

struct Target {
    // Target size and the device position of its top left.
    size: vec2f,
    origin: vec2f,
};
@group(0) @binding(0) var<uniform> target_info: Target;

fn to_clip(p: vec2f) -> vec4f {
    let n = (p - target_info.origin) / target_info.size;
    return vec4f(n.x * 2.0 - 1.0, 1.0 - n.y * 2.0, 0.0, 1.0);
}

fn rect_cov(p: vec2f, r: vec4f) -> f32 {
    let cx = clamp(min(p.x + 0.5, r.z) - max(p.x - 0.5, r.x), 0.0, 1.0);
    let cy = clamp(min(p.y + 0.5, r.w) - max(p.y - 0.5, r.y), 0.0, 1.0);
    return cx * cy;
}

// Coverage of a rounded rectangle `r` (x0, y0, x1, y1) whose corners (top
// left, top right, bottom right, bottom left) have radii `rx`, `ry`.
fn rrect_cov(p: vec2f, r: vec4f, rx: vec4f, ry: vec4f) -> f32 {
    let c = rect_cov(p, r);
    var center = vec2f(0.0);
    var rad = vec2f(0.0);
    if (p.x < r.x + rx.x && p.y < r.y + ry.x) {
        center = vec2f(r.x + rx.x, r.y + ry.x); rad = vec2f(rx.x, ry.x);
    } else if (p.x > r.z - rx.y && p.y < r.y + ry.y) {
        center = vec2f(r.z - rx.y, r.y + ry.y); rad = vec2f(rx.y, ry.y);
    } else if (p.x > r.z - rx.z && p.y > r.w - ry.z) {
        center = vec2f(r.z - rx.z, r.w - ry.z); rad = vec2f(rx.z, ry.z);
    } else if (p.x < r.x + rx.w && p.y > r.w - ry.w) {
        center = vec2f(r.x + rx.w, r.w - ry.w); rad = vec2f(rx.w, ry.w);
    } else {
        return c;
    }
    if (rad.x <= 0.0 || rad.y <= 0.0) {
        return c;
    }
    // Distance to the ellipse, from its implicit function and gradient.
    let q = p - center;
    let f = (q.x * q.x) / (rad.x * rad.x) + (q.y * q.y) / (rad.y * rad.y) - 1.0;
    let g = 2.0 * length(vec2f(q.x / (rad.x * rad.x), q.y / (rad.y * rad.y)));
    if (g < 1e-6) {
        return c;
    }
    return min(c, clamp(0.5 - f / g, 0.0, 1.0));
}

fn clip_cov(p: vec2f, on: f32, r: vec4f, rx: vec4f, ry: vec4f) -> f32 {
    if (on < 0.5) {
        return 1.0;
    }
    return rrect_cov(p, r, rx, ry);
}

const CORNERS = array<vec2f, 4>(vec2f(0.0, 0.0), vec2f(1.0, 0.0), vec2f(0.0, 1.0), vec2f(1.0, 1.0));

// ---- shapes ----------------------------------------------------------

struct Shape {
    @location(0) bounds: vec4f,
    @location(1) color: vec4f,
    @location(2) outer: vec4f,
    @location(3) outer_rx: vec4f,
    @location(4) outer_ry: vec4f,
    @location(5) inner: vec4f,
    @location(6) inner_rx: vec4f,
    @location(7) inner_ry: vec4f,
    @location(8) clip: vec4f,
    @location(9) clip_rx: vec4f,
    @location(10) clip_ry: vec4f,
    // x: has an inner shape (a ring), y: has a rounded clip.
    @location(11) flags: vec4f,
};

struct ShapeOut {
    @builtin(position) pos: vec4f,
    @location(0) @interpolate(flat) color: vec4f,
    @location(1) @interpolate(flat) outer: vec4f,
    @location(2) @interpolate(flat) outer_rx: vec4f,
    @location(3) @interpolate(flat) outer_ry: vec4f,
    @location(4) @interpolate(flat) inner: vec4f,
    @location(5) @interpolate(flat) inner_rx: vec4f,
    @location(6) @interpolate(flat) inner_ry: vec4f,
    @location(7) @interpolate(flat) clip: vec4f,
    @location(8) @interpolate(flat) clip_rx: vec4f,
    @location(9) @interpolate(flat) clip_ry: vec4f,
    @location(10) @interpolate(flat) flags: vec4f,
};

@vertex
fn shape_vs(@builtin(vertex_index) v: u32, s: Shape) -> ShapeOut {
    let c = CORNERS[v];
    let p = mix(s.bounds.xy, s.bounds.zw, c);
    var o: ShapeOut;
    o.pos = to_clip(p);
    o.color = s.color;
    o.outer = s.outer; o.outer_rx = s.outer_rx; o.outer_ry = s.outer_ry;
    o.inner = s.inner; o.inner_rx = s.inner_rx; o.inner_ry = s.inner_ry;
    o.clip = s.clip; o.clip_rx = s.clip_rx; o.clip_ry = s.clip_ry;
    o.flags = s.flags;
    return o;
}

@fragment
fn shape_fs(o: ShapeOut) -> @location(0) vec4f {
    // Device position: the fragment's, moved by the target's origin.
    let p = o.pos.xy + target_info.origin;
    var cov = rrect_cov(p, o.outer, o.outer_rx, o.outer_ry);
    if (o.flags.x > 0.5) {
        cov = clamp(cov - rrect_cov(p, o.inner, o.inner_rx, o.inner_ry), 0.0, 1.0);
    }
    cov = cov * clip_cov(p, o.flags.y, o.clip, o.clip_rx, o.clip_ry);
    return o.color * cov;
}

// ---- textured quads --------------------------------------------------

@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct Quad {
    // The quad (x0, y0, x1, y1) before `m`, an affine map (a, b, c, d)
    // and (e, f): p' = (a·x + c·y + e, b·x + d·y + f).
    @location(0) rect: vec4f,
    @location(1) m0: vec4f,
    @location(2) m1: vec4f,
    @location(3) uv: vec4f,
    @location(4) color: vec4f,
    @location(5) clip: vec4f,
    @location(6) clip_rx: vec4f,
    @location(7) clip_ry: vec4f,
    // x: 1 for a coverage mask, y: has a rounded clip.
    @location(8) flags: vec4f,
};

struct QuadOut {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) color: vec4f,
    @location(2) @interpolate(flat) clip: vec4f,
    @location(3) @interpolate(flat) clip_rx: vec4f,
    @location(4) @interpolate(flat) clip_ry: vec4f,
    @location(5) @interpolate(flat) flags: vec4f,
};

@vertex
fn tex_vs(@builtin(vertex_index) v: u32, q: Quad) -> QuadOut {
    let c = CORNERS[v];
    let p = mix(q.rect.xy, q.rect.zw, c);
    let d = vec2f(q.m0.x * p.x + q.m0.z * p.y + q.m1.x, q.m0.y * p.x + q.m0.w * p.y + q.m1.y);
    var o: QuadOut;
    o.pos = to_clip(d);
    o.uv = mix(q.uv.xy, q.uv.zw, c);
    o.color = q.color;
    o.clip = q.clip; o.clip_rx = q.clip_rx; o.clip_ry = q.clip_ry;
    o.flags = q.flags;
    return o;
}

@fragment
fn tex_fs(o: QuadOut) -> @location(0) vec4f {
    let p = o.pos.xy + target_info.origin;
    let t = textureSample(tex, samp, o.uv);
    var c: vec4f;
    if (o.flags.x > 0.5) {
        c = o.color * t.r;
    } else {
        c = t * o.color.a;
    }
    return c * clip_cov(p, o.flags.y, o.clip, o.clip_rx, o.clip_ry);
}

// ---- paths -----------------------------------------------------------

// Line segments (x0, y0, x1, y1) of the frame's paths, each path a range.
@group(1) @binding(0) var<storage, read> edges: array<vec4f>;

struct Path {
    @location(0) bounds: vec4f,
    @location(1) color: vec4f,
    @location(2) clip: vec4f,
    @location(3) clip_rx: vec4f,
    @location(4) clip_ry: vec4f,
    // The path's edges (first, count), the wedge's (first, count).
    @location(5) range: vec4f,
    // x: even-odd, y: has a rounded clip, z: has a wedge.
    @location(6) flags: vec4f,
};

struct PathOut {
    @builtin(position) pos: vec4f,
    @location(0) @interpolate(flat) color: vec4f,
    @location(1) @interpolate(flat) clip: vec4f,
    @location(2) @interpolate(flat) clip_rx: vec4f,
    @location(3) @interpolate(flat) clip_ry: vec4f,
    @location(4) @interpolate(flat) range: vec4f,
    @location(5) @interpolate(flat) flags: vec4f,
};

@vertex
fn path_vs(@builtin(vertex_index) v: u32, s: Path) -> PathOut {
    let p = mix(s.bounds.xy, s.bounds.zw, CORNERS[v]);
    var o: PathOut;
    o.pos = to_clip(p);
    o.color = s.color;
    o.clip = s.clip; o.clip_rx = s.clip_rx; o.clip_ry = s.clip_ry;
    o.range = s.range;
    o.flags = s.flags;
    return o;
}

// The share of the pixel centred at `p` inside edges [first, first + n):
// 4×4 samples, each inside by its winding number, as the CPU rasteriser
// supersamples four times in each direction.
fn path_cov(p: vec2f, first: u32, n: u32, even_odd: bool) -> f32 {
    let xs = p.x - 0.5 + (vec4f(0.0, 1.0, 2.0, 3.0) + 0.5) * 0.25;
    var inside = 0.0;
    for (var row = 0u; row < 4u; row++) {
        let y = p.y - 0.5 + (f32(row) + 0.5) * 0.25;
        var w = vec4i(0);
        for (var i = first; i < first + n; i++) {
            let e = edges[i];
            if ((y >= e.y && y < e.w) || (y >= e.w && y < e.y)) {
                let x = e.x + (y - e.y) / (e.w - e.y) * (e.z - e.x);
                let d = select(-1, 1, e.w > e.y);
                w += select(vec4i(0), vec4i(d), xs > vec4f(x));
            }
        }
        var on: vec4<bool>;
        if (even_odd) {
            on = (w & vec4i(1)) != vec4i(0);
        } else {
            on = w != vec4i(0);
        }
        inside += dot(select(vec4f(0.0), vec4f(1.0), on), vec4f(1.0));
    }
    return inside / 16.0;
}

@fragment
fn path_fs(o: PathOut) -> @location(0) vec4f {
    let p = o.pos.xy + target_info.origin;
    var cov = path_cov(p, u32(o.range.x), u32(o.range.y), o.flags.x > 0.5);
    if (o.flags.z > 0.5) {
        cov = cov * path_cov(p, u32(o.range.z), u32(o.range.w), false);
    }
    return o.color * cov * clip_cov(p, o.flags.y, o.clip, o.clip_rx, o.clip_ry);
}
