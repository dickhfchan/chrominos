use super::*;

fn prog(vs: &str, fs: &str, webgl2: bool) -> Program {
    let v = compile(vs, Stage::Vertex, webgl2).unwrap_or_else(|e| panic!("vertex: {e}"));
    let f = compile(fs, Stage::Fragment, webgl2).unwrap_or_else(|e| panic!("fragment: {e}"));
    link(&v, &f, &HashMap::new(), 16).unwrap_or_else(|e| panic!("link: {e}"))
}

const VS: &str = "attribute vec2 a_pos; varying vec2 v_uv; void main() { v_uv = a_pos * 0.5 + 0.5; gl_Position = vec4(a_pos, 0.0, 1.0); }";

#[test]
fn a_triangle_links() {
    let p = prog(VS, "precision mediump float; varying vec2 v_uv; uniform vec4 u_color; void main() { gl_FragColor = u_color * vec4(v_uv, 1.0, 1.0); }", false);
    assert_eq!(p.attribs.len(), 1);
    assert_eq!(p.attribs[0].location, 0);
    assert_eq!(p.uniforms.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["u_color"]);
    assert_eq!(p.outputs, [(0, Kind::F)]);
}

#[test]
fn textures_structs_loops_and_functions() {
    let fs = r"
        precision highp float;
        #define N 4
        struct Light { vec3 dir; vec3 color; float power; };
        uniform Light u_lights[N];
        uniform sampler2D u_tex;
        uniform samplerCube u_env;
        uniform mat3 u_nm;
        uniform bool u_on;
        uniform float u_weights[3];
        varying vec2 v_uv;
        float sq(float x) { return x * x; }
        vec3 shade(in Light l, vec3 n, out float k) { k = max(dot(n, l.dir), 0.0); return l.color * k * l.power; }
        void main() {
            vec4 base = texture2D(u_tex, v_uv);
            vec3 n = normalize(u_nm * vec3(v_uv, 1.0));
            vec3 c = vec3(0.0);
            for (int i = 0; i < N; i++) {
                float k;
                c += shade(u_lights[i], n, k);
                if (k > 0.99) break;
            }
            float w = 0.0;
            for (int i = 0; i < 3; ++i) w += u_weights[i];
            c *= w;
            if (!u_on) discard;
            c = mix(c, textureCube(u_env, n).rgb, 0.25);
            gl_FragColor = vec4(c * base.rgb, base.a);
            gl_FragColor.rg = clamp(gl_FragColor.gr, 0.0, 1.0);
            gl_FragColor.a *= sq(0.5) + mod(v_uv.x, 0.25) + step(0.5, v_uv).x + smoothstep(0.0, 1.0, v_uv.y);
        }";
    let p = prog(VS, fs, false);
    let names: Vec<&str> = p.uniforms.iter().map(|u| u.name.as_str()).collect();
    assert!(names.contains(&"u_lights[3].power"), "{names:?}");
    assert!(names.contains(&"u_weights[0]"), "{names:?}");
    assert_eq!(p.samplers.len(), 2);
}

#[test]
fn constructors_swizzles_and_matrices() {
    let vs = r"
        attribute vec4 a_pos; attribute mat4 a_inst; attribute vec3 a_n;
        uniform mat4 u_mvp; uniform mat3 u_m3;
        varying vec3 v_n; varying float v_d;
        void main() {
            mat3 m = mat3(u_mvp);
            mat2 m2 = mat2(1.0);
            vec4 p = u_mvp * a_inst * a_pos;
            vec2 q = vec2(p);
            vec3 r = vec3(q, 1);
            ivec2 iv = ivec2(r.xy);
            v_n = m * a_n + u_m3[1] + vec3(float(iv.x), m2[0]);
            v_d = p.w > 0.0 ? 1.0 : -1.0;
            gl_Position = p;
            gl_Position.xy += q * 0.0;
            gl_PointSize = 1.0;
        }";
    let fs = "precision mediump float; varying vec3 v_n; varying float v_d; void main() { gl_FragColor = vec4(v_n * v_d, 1.0); }";
    let p = prog(vs, fs, false);
    let a = p.attribs.iter().find(|a| a.name == "a_inst").unwrap();
    assert_eq!(a.ty, Ty::Mat(4, 4));
}

#[test]
fn webgl2_features() {
    let vs = r"#version 300 es
        layout(location = 1) in vec3 a_pos;
        in uint a_id;
        uniform Matrices { mat4 proj; mat4 view; float scales[4]; vec2 offs[2]; };
        out vec3 v_pos;
        flat out uint v_id;
        void main() {
            v_pos = a_pos * scales[gl_InstanceID % 4] + vec3(offs[1], 0.0);
            v_id = a_id + uint(gl_VertexID);
            gl_Position = proj * view * vec4(a_pos, 1.0);
        }";
    let fs = r"#version 300 es
        precision highp float;
        precision highp sampler2DArray;
        in vec3 v_pos;
        flat in uint v_id;
        uniform sampler2DArray u_arr;
        uniform highp isampler2D u_ints;
        uniform sampler2DShadow u_shadow;
        layout(location = 0) out vec4 o_color;
        layout(location = 1) out vec4 o_extra;
        void main() {
            vec4 c = texture(u_arr, vec3(v_pos.xy, 2.0));
            ivec4 i = texelFetch(u_ints, ivec2(1, 2), 0);
            float s = texture(u_shadow, vec3(v_pos.xy, 0.5));
            ivec2 size = textureSize(u_ints, 0);
            uint bits = v_id << 2u | 1u;
            switch (int(bits & 3u)) {
                case 0: c.r = 1.0; break;
                case 1:
                case 2: c.g = 1.0; break;
                default: c.b = float(size.x);
            }
            o_color = c * s + vec4(i) * 0.0;
            o_extra = vec4(inverse(mat2(1.0, 2.0, 3.0, 4.0))[0], transpose(mat2(1.0))[1]);
            float r = round(1.5) + trunc(-1.5) + float(isnan(c.x)) + float(floatBitsToInt(1.0));
            o_extra.x += r;
        }";
    let p = prog(vs, fs, true);
    assert_eq!(p.attribs.iter().find(|a| a.name == "a_pos").unwrap().location, 1);
    assert_eq!(p.blocks.len(), 1);
    assert_eq!(p.blocks[0].size, 4 * 16 * 2 + 4 * 16 + 2 * 16);
    assert_eq!(p.outputs, [(0, Kind::F), (1, Kind::F)]);
}

#[test]
fn errors_read_as_angles() {
    let e = compile("void main() { gl_FragColor = vec4(foo); }", Stage::Fragment, false).unwrap_err();
    assert_eq!(e, "ERROR: 0:1: 'foo' : undeclared identifier\n");
    let e = compile("void main() {\n float x = 1;\n}", Stage::Fragment, false).unwrap_err();
    assert!(e.starts_with("ERROR: 0:2: '=' : cannot convert from 'int' to 'float'"), "{e}");
    let e = compile("void main() { gl_FragColor = vec4(1.0) }", Stage::Fragment, false).unwrap_err();
    assert!(e.starts_with("ERROR: 0:1: '}' : syntax error"), "{e}");
    assert!(compile("void f() {}", Stage::Vertex, false).unwrap_err().contains("Missing main()"));
    assert!(compile("#version 300 es\nvoid main() {}", Stage::Vertex, false).is_err());
}

#[test]
fn varyings_must_match() {
    let v = compile("varying vec3 v; void main() { v = vec3(1.0); gl_Position = vec4(0.0); }", Stage::Vertex, false).unwrap();
    let f = compile("precision mediump float; varying vec2 v; void main() { gl_FragColor = vec4(v, 0.0, 1.0); }", Stage::Fragment, false).unwrap();
    assert!(link(&v, &f, &HashMap::new(), 16).unwrap_err().contains("Types of varying 'v' differ"));
    let f = compile("precision mediump float; varying vec2 w; void main() { gl_FragColor = vec4(w, 0.0, 1.0); }", Stage::Fragment, false).unwrap();
    assert!(link(&v, &f, &HashMap::new(), 16).is_err());
}

#[test]
fn bound_attribute_locations_and_unused_attributes() {
    let v = compile("attribute vec4 a; attribute vec4 b; attribute vec4 unused; void main() { gl_Position = a + b; }", Stage::Vertex, false).unwrap();
    let f = compile("void main() { gl_FragColor = vec4(1.0); }", Stage::Fragment, false).unwrap();
    let bound: HashMap<String, u32> = [("b".to_owned(), 0)].into();
    let p = link(&v, &f, &bound, 16).unwrap();
    let loc = |n: &str| p.attribs.iter().find(|a| a.name == n).map(|a| a.location);
    assert_eq!((loc("a"), loc("b"), loc("unused")), (Some(1), Some(0), None));
}

#[test]
#[ignore = "prints WGSL for inspection"]
fn print_wgsl() {
    let fs = std::fs::read_to_string(std::env::var("GLSL_FS").unwrap()).unwrap();
    let vs = std::env::var("GLSL_VS").map_or(VS.to_owned(), |p| std::fs::read_to_string(p).unwrap());
    let webgl2 = fs.starts_with("#version 300");
    let p = prog(&vs, &fs, webgl2);
    println!("{}\n----\n{}", p.vs_wgsl, p.fs_wgsl);
}
