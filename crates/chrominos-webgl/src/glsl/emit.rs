//! Type checking and WGSL generation for a parsed GLSL ES shader.
//!
//! The generated module keeps GLSL's model: every global (attributes,
//! varyings, `gl_Position`, `gl_FragColor`, …) is a `var<private>`, `main`
//! becomes `gl_main`, and an entry point copies the stage's inputs in, calls
//! it and returns the outputs. User identifiers are prefixed with `g_`, so
//! none clashes with WGSL's keywords or the generated names.
//!
//! * Default-block uniforms live in one read-only storage buffer per stage
//!   (`glu`, group 0, binding 0 for the vertex stage and 1 for the
//!   fragment stage): storage layout allows the tightly packed arrays that
//!   uniform layout forbids. Bools are stored as `u32`.
//! * Each sampler uniform is a texture and a sampler in group 1 (bindings
//!   `2k` and `2k + 1`), shared by both stages.
//! * Uniform blocks are `var<uniform>` in group 2, laid out as std140.
//! * Vertex positions are rewritten for the GL viewport and depth range,
//!   and flipped in y, so texel rows are GL's window rows everywhere
//!   (the caller flips the default framebuffer when presenting it).

use super::parse::{Block, Dim, Expr, Function, Global, Kind, ParamQual, S, Sampler, Shader, Stage, Stmt, Storage, StructDef, Ty, VarDecl};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

/// Where the linker put the shader's interface.
#[derive(Clone, Debug, Default)]
pub struct Link {
    /// Vertex attribute locations by name.
    pub attribs: HashMap<String, u32>,
    /// Varying locations by name.
    pub varyings: HashMap<String, u32>,
    /// Sampler uniforms' binding slots by name (bindings 2k and 2k + 1).
    pub samplers: HashMap<String, u32>,
    /// Uniform blocks' bindings by block name.
    pub blocks: HashMap<String, u32>,
    /// Fragment outputs' locations by name (ES 3.00 `out`s).
    pub outputs: HashMap<String, u32>,
    /// Varyings the fragment shader reads that the vertex shader declares
    /// as `flat`.
    pub flat: HashSet<String>,
}

/// A translated shader.
#[derive(Clone, Debug, Default)]
pub struct Translated {
    pub wgsl: String,
    /// Globals (and `gl_` built-ins) reachable from `main`.
    pub used: HashSet<String>,
}

/// A value: WGSL text and its GLSL type, plus the swizzle that reads an
/// element of a std140 array padded to `vec4`s.
#[derive(Clone, Debug)]
struct V {
    t: String,
    ty: Ty,
    lvalue: bool,
    pad: Option<&'static str>,
}

impl V {
    fn new(t: impl Into<String>, ty: Ty) -> Self {
        V { t: t.into(), ty, lvalue: false, pad: None }
    }
}

#[derive(Clone, Debug)]
struct Var {
    ty: Ty,
    text: String,
    lvalue: bool,
    pad: Option<&'static str>,
    /// For a global: its name, for static-use tracking.
    global: Option<String>,
}

struct FnSig {
    params: Vec<(Ty, ParamQual)>,
    ret: Ty,
    wgsl: String,
}

/// Translates `sh` with the interface `link`.
pub fn translate(sh: &Shader, link: &Link) -> Result<Translated, String> {
    let mut tr = Tr::new(sh, link)?;
    tr.run()?;
    let used = tr.reachable();
    Ok(Translated { wgsl: tr.finish(), used })
}

struct Tr<'a> {
    sh: &'a Shader,
    link: &'a Link,
    structs: Vec<StructDef>,
    /// std140 element swizzles of block members, by (struct, field).
    pads: HashMap<(usize, String), &'static str>,
    globals: HashMap<String, Var>,
    scopes: Vec<HashMap<String, Var>>,
    fns: HashMap<String, Vec<FnSig>>,
    out: String,
    decls: String,
    pre: Vec<String>,
    post: Vec<String>,
    /// Whether statements may be hoisted (inside a function body).
    in_fn: bool,
    tmp: u32,
    line: u32,
    helpers: BTreeSet<&'static str>,
    /// Per function (by WGSL name): globals referenced and functions
    /// called.
    uses: HashMap<String, (HashSet<String>, HashSet<String>)>,
    cur_fn: String,
    ret: Ty,
    es3: bool,
    stage: Stage,
}

const SWZ: [char; 4] = ['x', 'y', 'z', 'w'];

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::F => "f32",
        Kind::I => "i32",
        Kind::U => "u32",
        Kind::B => "bool",
    }
}

/// A GLSL type's name, for messages.
fn glsl_name(ty: &Ty, structs: &[StructDef]) -> String {
    match ty {
        Ty::Void => "void".into(),
        Ty::Scalar(Kind::F) => "float".into(),
        Ty::Scalar(Kind::I) => "int".into(),
        Ty::Scalar(Kind::U) => "uint".into(),
        Ty::Scalar(Kind::B) => "bool".into(),
        Ty::Vec(n, k) => format!("{}vec{n}", match k {
            Kind::F => "",
            Kind::I => "i",
            Kind::U => "u",
            Kind::B => "b",
        }),
        Ty::Mat(c, r) if c == r => format!("mat{c}"),
        Ty::Mat(c, r) => format!("mat{c}x{r}"),
        Ty::Sampler(_) => "sampler".into(),
        Ty::Struct(i) => structs.get(*i).map_or("struct".into(), |s| s.name.clone()),
        Ty::Array(e, n) => format!("{}[{n}]", glsl_name(e, structs)),
    }
}

/// Storage-buffer layout (WGSL §14.4): `(align, size)`.
#[must_use]
pub fn storage_layout(ty: &Ty, structs: &[StructDef]) -> (u32, u32) {
    match ty {
        Ty::Scalar(_) => (4, 4),
        Ty::Vec(2, _) => (8, 8),
        Ty::Vec(3, _) => (16, 12),
        Ty::Vec(..) => (16, 16),
        Ty::Mat(c, r) => {
            let (a, s) = storage_layout(&Ty::Vec(*r, Kind::F), structs);
            (a, s.next_multiple_of(a) * u32::from(*c))
        }
        Ty::Array(e, n) => {
            let (a, s) = storage_layout(e, structs);
            (a, s.next_multiple_of(a) * n)
        }
        Ty::Struct(i) => {
            let mut align = 4u32;
            let mut off = 0u32;
            for (_, f) in &structs[*i].fields {
                let (a, s) = storage_layout(f, structs);
                align = align.max(a);
                off = off.next_multiple_of(a) + s;
            }
            (align, off.next_multiple_of(align))
        }
        _ => (4, 0),
    }
}

/// std140 layout (ES 3.00 §2.11.4 rules 1–10): `(align, size)`.
#[must_use]
pub fn std140_layout(ty: &Ty, structs: &[StructDef]) -> (u32, u32) {
    match ty {
        Ty::Scalar(_) => (4, 4),
        Ty::Vec(2, _) => (8, 8),
        Ty::Vec(3, _) => (16, 12),
        Ty::Vec(..) => (16, 16),
        Ty::Mat(c, _) => (16, 16 * u32::from(*c)),
        Ty::Array(e, n) => {
            let (a, s) = std140_layout(e, structs);
            let stride = s.next_multiple_of(a.max(16));
            (a.max(16), stride * n)
        }
        Ty::Struct(i) => {
            let mut align = 4u32;
            let mut off = 0u32;
            for (_, f) in &structs[*i].fields {
                let (a, s) = std140_layout(f, structs);
                align = align.max(a);
                off = off.next_multiple_of(a) + s;
            }
            let align = align.max(16);
            (align, off.next_multiple_of(align))
        }
        _ => (4, 0),
    }
}

/// The swizzle reading an element of a std140 array of `ty` stored as
/// `vec4`s, or `None` when the element type is stored as is.
fn std140_pad(ty: &Ty) -> Option<&'static str> {
    match ty {
        Ty::Scalar(_) => Some(".x"),
        Ty::Vec(2, _) => Some(".xy"),
        Ty::Vec(3, _) => Some(".xyz"),
        _ => None,
    }
}

/// Whether `t` is a name, member or element access (safe to repeat).
fn simple(t: &str) -> bool {
    t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '[' | ']'))
}

impl<'a> Tr<'a> {
    fn new(sh: &'a Shader, link: &'a Link) -> Result<Self, String> {
        let mut tr = Tr {
            sh,
            link,
            structs: sh.structs.clone(),
            pads: HashMap::new(),
            globals: HashMap::new(),
            scopes: Vec::new(),
            fns: HashMap::new(),
            out: String::new(),
            decls: String::new(),
            pre: Vec::new(),
            post: Vec::new(),
            in_fn: false,
            tmp: 0,
            line: 0,
            helpers: BTreeSet::new(),
            uses: HashMap::new(),
            cur_fn: String::new(),
            ret: Ty::Void,
            es3: sh.version == 300,
            stage: sh.stage,
        };
        tr.declare_functions()?;
        Ok(tr)
    }

    fn err<X>(&self, msg: impl AsRef<str>) -> Result<X, String> {
        Err(format!("{}: {}", self.line, msg.as_ref()))
    }

    fn wty(&self, ty: &Ty) -> Result<String, String> {
        Ok(match ty {
            Ty::Scalar(k) => kind_name(*k).to_owned(),
            Ty::Vec(n, k) => format!("vec{n}<{}>", kind_name(*k)),
            Ty::Mat(c, r) => format!("mat{c}x{r}<f32>"),
            Ty::Struct(i) => self.struct_name(*i),
            Ty::Array(e, n) => format!("array<{}, {n}>", self.wty(e)?),
            Ty::Void => return self.err("'void' : illegal use of type 'void'"),
            Ty::Sampler(_) => return self.err("sampler types can only be uniforms or function parameters"),
        })
    }

    fn struct_name(&self, i: usize) -> String {
        match self.structs.get(i) {
            Some(s) if !s.name.is_empty() && i < self.sh.structs.len() => format!("g_{}", s.name),
            _ => format!("GlStruct{i}"),
        }
    }

    fn name(&self, ty: &Ty) -> String {
        glsl_name(ty, &self.structs)
    }

    fn temp_name(&mut self) -> String {
        self.tmp += 1;
        format!("gl_t{}", self.tmp)
    }

    /// Binds a non-trivial value to a `let` so it can be used twice.
    fn hold(&mut self, v: V) -> V {
        if simple(&v.t) || !self.in_fn {
            return v;
        }
        let n = self.temp_name();
        self.pre.push(format!("let {n} = {};", v.t));
        V { t: n, ..v }
    }

    // ---- declarations -------------------------------------------------------------

    fn declare_functions(&mut self) -> Result<(), String> {
        let mut by_name: HashMap<&str, Vec<&Function>> = HashMap::new();
        for f in &self.sh.functions {
            by_name.entry(f.name.as_str()).or_default().push(f);
        }
        for (name, list) in by_name {
            let mut sigs: Vec<FnSig> = Vec::new();
            for f in list {
                let params: Vec<(Ty, ParamQual)> = f.params.iter().map(|p| (p.1.clone(), p.2)).collect();
                if let Some(s) = sigs.iter().find(|s| s.params.iter().map(|p| &p.0).eq(params.iter().map(|p| &p.0))) {
                    if s.ret != f.ret {
                        self.line = f.line;
                        return self.err(format!("'{name}' : function return is not matching type"));
                    }
                    continue;
                }
                sigs.push(FnSig { params, ret: f.ret.clone(), wgsl: String::new() });
            }
            let many = sigs.len() > 1;
            for (k, s) in sigs.iter_mut().enumerate() {
                s.wgsl = if name == "main" { "gl_main".into() } else if many { format!("g_{name}_{k}") } else { format!("g_{name}") };
            }
            self.fns.insert(name.to_owned(), sigs);
        }
        match self.fns.get("main") {
            Some(m) if m.len() == 1 && m[0].params.is_empty() && m[0].ret == Ty::Void => {}
            Some(_) => return Err("0: 'main' : function cannot take any parameter(s)".into()),
            None => return Err("0: '' : Missing main()".into()),
        }
        if !self.sh.functions.iter().any(|f| f.name == "main" && f.body.is_some()) {
            return Err("0: '' : Missing main()".into());
        }
        Ok(())
    }

    fn run(&mut self) -> Result<(), String> {
        // Uniform blocks become structs of their own.
        for (bi, b) in self.sh.blocks.iter().enumerate() {
            self.declare_block(bi, b)?;
        }
        let globals: Vec<Global> = self.sh.globals.clone();
        let mut uniforms: Vec<&Global> = Vec::new();
        for g in &globals {
            self.line = g.line;
            if self.globals.contains_key(&g.name) {
                return self.err(format!("'{}' : redefinition", g.name));
            }
            if g.ty.has_sampler(&self.structs) && !matches!(g.ty, Ty::Sampler(_)) {
                return self.err(format!("'{}' : arrays and structures of samplers are not supported", g.name));
            }
            match g.storage {
                Storage::Uniform => {
                    if let Ty::Sampler(s) = g.ty {
                        let k = self.link.samplers.get(&g.name).copied().unwrap_or(0);
                        let (tex, smp) = sampler_types(s);
                        let _ = writeln!(self.decls, "@group(1) @binding({}) var g_{}_t: {tex};", 2 * k, g.name);
                        let _ = writeln!(self.decls, "@group(1) @binding({}) var g_{}_s: {smp};", 2 * k + 1, g.name);
                        self.globals.insert(g.name.clone(), Var { ty: g.ty.clone(), text: format!("g_{0}_t\u{1}g_{0}_s", g.name), lvalue: false, pad: None, global: Some(g.name.clone()) });
                    } else {
                        uniforms.push(g);
                        let text = match &g.ty {
                            Ty::Scalar(Kind::B) => format!("(glu.g_{} != 0u)", g.name),
                            Ty::Vec(n, Kind::B) => format!("(glu.g_{} != vec{n}<u32>())", g.name),
                            _ => format!("glu.g_{}", g.name),
                        };
                        if let Ty::Struct(_) | Ty::Array(..) = &g.ty
                            && self.contains_bool(&g.ty)
                        {
                            return self.err(format!("'{}' : bool members in uniform structures and arrays are not supported", g.name));
                        }
                        self.globals.insert(g.name.clone(), Var { ty: g.ty.clone(), text, lvalue: false, pad: None, global: Some(g.name.clone()) });
                    }
                }
                Storage::Const => {
                    let init = g.init.clone().unwrap_or(Expr::Int(0));
                    let v = self.expr(&init)?;
                    let v = self.coerce_init(v, &g.ty)?;
                    let wt = self.wty(&g.ty)?;
                    // Arrays and structs stay addressable (WGSL indexes
                    // only references dynamically).
                    if g.ty.is_numeric() {
                        let _ = writeln!(self.decls, "const g_{}: {wt} = {};", g.name, v.t);
                    } else {
                        let _ = writeln!(self.decls, "var<private> g_{}: {wt} = {};", g.name, v.t);
                    }
                    self.globals.insert(g.name.clone(), Var { ty: g.ty.clone(), text: format!("g_{}", g.name), lvalue: false, pad: None, global: Some(g.name.clone()) });
                }
                _ => {
                    if g.storage == Storage::Input && !matches!(g.ty, Ty::Scalar(Kind::F | Kind::I | Kind::U) | Ty::Vec(_, Kind::F | Kind::I | Kind::U) | Ty::Mat(..)) {
                        return self.err(format!("'{}' : cannot be bool or a structure or an array", g.name));
                    }
                    let wt = self.wty(&g.ty)?;
                    let init = match &g.init {
                        Some(e) if g.storage == Storage::Private => {
                            let v = self.expr(e)?;
                            let v = self.coerce_init(v, &g.ty)?;
                            format!(" = {}", v.t)
                        }
                        Some(_) => return self.err(format!("'{}' : cannot initialize this type of qualifier", g.name)),
                        None => String::new(),
                    };
                    let _ = writeln!(self.decls, "var<private> g_{}: {wt}{init};", g.name);
                    let lvalue = !matches!(g.storage, Storage::Input | Storage::VaryingIn);
                    self.globals.insert(g.name.clone(), Var { ty: g.ty.clone(), text: format!("g_{}", g.name), lvalue, pad: None, global: Some(g.name.clone()) });
                }
            }
        }
        // The stage's uniform struct, with the viewport transform first.
        let mut s = String::from("struct GlUniforms {\n  _vp: vec4<f32>,\n  _dr: vec4<f32>,\n");
        for g in &uniforms {
            let _ = writeln!(s, "  g_{}: {},", g.name, self.host_ty(&g.ty)?);
        }
        s.push_str("}\n");
        let binding = u32::from(self.stage == Stage::Fragment);
        let _ = writeln!(s, "@group(0) @binding({binding}) var<storage, read> glu: GlUniforms;");
        self.decls.insert_str(0, &s);
        self.builtins();
        // Function bodies.
        let functions: Vec<Function> = self.sh.functions.clone();
        let mut defined = HashSet::new();
        for f in &functions {
            let Some(body) = &f.body else { continue };
            self.line = f.line;
            let sig_idx = self.fns[&f.name].iter().position(|s| s.params.iter().map(|p| &p.0).eq(f.params.iter().map(|p| &p.1))).unwrap_or(0);
            let wname = self.fns[&f.name][sig_idx].wgsl.clone();
            if !defined.insert(wname.clone()) {
                return self.err(format!("'{}' : function already has a body", f.name));
            }
            self.function(f, body, &wname)?;
        }
        // Prototypes without bodies that are called fail at link in GL; a
        // call reports it here.
        for sigs in self.fns.values() {
            for s in sigs {
                if !defined.contains(&s.wgsl) && self.uses.values().any(|(_, calls)| calls.contains(&s.wgsl)) {
                    return Err(format!("0: '{}' : function is declared but never defined", s.wgsl.trim_start_matches("g_")));
                }
            }
        }
        self.entry_point()?;
        Ok(())
    }

    fn contains_bool(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Scalar(Kind::B) | Ty::Vec(_, Kind::B) => true,
            Ty::Array(e, _) => self.contains_bool(e),
            Ty::Struct(i) => self.structs[*i].fields.iter().any(|(_, t)| self.contains_bool(t)),
            _ => false,
        }
    }

    /// The type a uniform is stored as (bools as `u32`).
    fn host_ty(&self, ty: &Ty) -> Result<String, String> {
        Ok(match ty {
            Ty::Scalar(Kind::B) => "u32".into(),
            Ty::Vec(n, Kind::B) => format!("vec{n}<u32>"),
            _ => self.wty(ty)?,
        })
    }

    fn declare_block(&mut self, bi: usize, b: &Block) -> Result<(), String> {
        let binding = self.link.blocks.get(&b.name).copied().unwrap_or(u32::try_from(bi).unwrap_or(0));
        let si = self.structs.len();
        self.structs.push(StructDef { name: String::new(), fields: b.members.clone() });
        // std140 offsets, enforced with @align/@size.
        let mut s = format!("struct {} {{\n", self.struct_name(si));
        let mut off = 0u32;
        let layouts: Vec<(u32, u32)> = b.members.iter().map(|(_, t)| std140_layout(t, &self.structs)).collect();
        let (total_align, total) = std140_layout(&Ty::Struct(si), &self.structs);
        let _ = total_align;
        let mut offsets = Vec::new();
        for (a, sz) in &layouts {
            off = off.next_multiple_of(*a);
            offsets.push(off);
            off += sz;
        }
        for (k, (name, ty)) in b.members.iter().enumerate() {
            let next = offsets.get(k + 1).copied().unwrap_or(total);
            let (wt, pad) = match ty {
                Ty::Array(e, n) if std140_pad(e).is_some() => {
                    let kind = e.kind().unwrap_or(Kind::F);
                    let kind = if kind == Kind::B { Kind::U } else { kind };
                    (format!("array<vec4<{}>, {n}>", kind_name(kind)), std140_pad(e))
                }
                Ty::Mat(c, 2) => (format!("array<vec4<f32>, {c}>"), None),
                Ty::Scalar(Kind::B) | Ty::Vec(_, Kind::B) => (self.host_ty(ty)?, None),
                Ty::Array(..) | Ty::Struct(_) if self.contains_bool(ty) => return self.err(format!("'{name}' : bool members in uniform block structures are not supported")),
                Ty::Struct(_) | Ty::Array(..) if self.has_std140_mismatch(ty) => return self.err(format!("'{name}' : this uniform block member layout is not supported")),
                _ => (self.wty(ty)?, None),
            };
            let _ = writeln!(s, "  @size({}) g_{name}: {wt},", next - offsets[k]);
            if let Some(p) = pad {
                self.pads.insert((si, name.clone()), p);
            }
        }
        s.push_str("}\n");
        let _ = writeln!(s, "@group(2) @binding({binding}) var<uniform> glb{binding}: {};", self.struct_name(si));
        self.decls.push_str(&s);
        let base = format!("glb{binding}");
        match &b.instance {
            Some(inst) => {
                self.globals.insert(inst.clone(), Var { ty: Ty::Struct(si), text: base, lvalue: false, pad: None, global: Some(b.name.clone()) });
            }
            None => {
                for (name, ty) in &b.members {
                    let text = match ty {
                        Ty::Mat(c, 2) => format!("mat{c}x2<f32>({})", (0..*c).map(|i| format!("{base}.g_{name}[{i}].xy")).collect::<Vec<_>>().join(", ")),
                        Ty::Scalar(Kind::B) => format!("({base}.g_{name} != 0u)"),
                        Ty::Vec(n, Kind::B) => format!("({base}.g_{name} != vec{n}<u32>())"),
                        _ => format!("{base}.g_{name}"),
                    };
                    let pad = self.pads.get(&(si, name.clone())).copied();
                    self.globals.insert(name.clone(), Var { ty: ty.clone(), text, lvalue: false, pad, global: Some(b.name.clone()) });
                }
            }
        }
        Ok(())
    }

    /// Whether a struct or array (inside a block) has members whose WGSL
    /// uniform layout differs from std140 in ways not rewritten.
    fn has_std140_mismatch(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Array(e, _) => matches!(**e, Ty::Mat(_, 2)) || self.has_std140_mismatch(e),
            Ty::Struct(i) => self.structs[*i].fields.iter().any(|(_, t)| matches!(t, Ty::Mat(_, 2)) || matches!(t, Ty::Array(e, _) if std140_pad(e).is_some()) || self.has_std140_mismatch(t)),
            _ => false,
        }
    }

    /// The `gl_` built-in variables of the stage.
    fn builtins(&mut self) {
        let add = |name: &str, ty: Ty, lvalue: bool, decl: Option<&str>, tr: &mut Self| {
            tr.globals.insert(name.into(), Var { ty, text: name.into(), lvalue, pad: None, global: Some(name.into()) });
            if let Some(d) = decl {
                let _ = writeln!(tr.decls, "var<private> {name}: {d};");
            }
        };
        match self.stage {
            Stage::Vertex => {
                add("gl_Position", Ty::Vec(4, Kind::F), true, Some("vec4<f32>"), self);
                add("gl_PointSize", Ty::FLOAT, true, Some("f32"), self);
                if self.es3 {
                    add("gl_VertexID", Ty::INT, false, Some("i32"), self);
                    add("gl_InstanceID", Ty::INT, false, Some("i32"), self);
                }
            }
            Stage::Fragment => {
                add("gl_FragCoord", Ty::Vec(4, Kind::F), false, Some("vec4<f32>"), self);
                add("gl_FrontFacing", Ty::BOOL, false, Some("bool"), self);
                add("gl_PointCoord", Ty::Vec(2, Kind::F), false, Some("vec2<f32>"), self);
                if self.es3 {
                    add("gl_FragDepth", Ty::FLOAT, true, Some("f32"), self);
                } else {
                    add("gl_FragColor", Ty::Vec(4, Kind::F), true, Some("vec4<f32>"), self);
                    add("gl_FragData", Ty::Array(Box::new(Ty::Vec(4, Kind::F)), 8), true, Some("array<vec4<f32>, 8>"), self);
                    add("gl_FragDepthEXT", Ty::FLOAT, true, Some("f32"), self);
                }
            }
        }
        let consts: [(&str, i64); 11] = [
            ("gl_MaxVertexAttribs", 16),
            ("gl_MaxVertexUniformVectors", 1024),
            ("gl_MaxVaryingVectors", 15),
            ("gl_MaxVertexTextureImageUnits", 16),
            ("gl_MaxCombinedTextureImageUnits", 32),
            ("gl_MaxTextureImageUnits", 16),
            ("gl_MaxFragmentUniformVectors", 1024),
            ("gl_MaxDrawBuffers", 8),
            ("gl_MaxVertexOutputVectors", 15),
            ("gl_MinProgramTexelOffset", -8),
            ("gl_MaxProgramTexelOffset", 7),
        ];
        for (n, v) in consts {
            self.globals.insert(n.into(), Var { ty: Ty::INT, text: format!("{v}i"), lvalue: false, pad: None, global: None });
        }
    }

    // ---- functions and statements --------------------------------------------------

    fn function(&mut self, f: &Function, body: &[Stmt], wname: &str) -> Result<(), String> {
        self.cur_fn = wname.to_owned();
        self.uses.entry(wname.to_owned()).or_default();
        self.ret = f.ret.clone();
        self.in_fn = true;
        let mut scope = HashMap::new();
        let mut params = Vec::new();
        let mut copies = String::new();
        for (name, ty, qual) in &f.params {
            if name.is_empty() {
                continue;
            }
            if let Ty::Sampler(s) = ty {
                let (tex, smp) = sampler_types(*s);
                params.push(format!("g_{name}_t: {tex}, g_{name}_s: {smp}"));
                scope.insert(name.clone(), Var { ty: ty.clone(), text: format!("g_{name}_t\u{1}g_{name}_s"), lvalue: false, pad: None, global: None });
                continue;
            }
            let wt = self.wty(ty)?;
            match qual {
                ParamQual::In => {
                    params.push(format!("p_{name}: {wt}"));
                    let _ = writeln!(copies, "  var g_{name}: {wt} = p_{name};");
                    scope.insert(name.clone(), Var { ty: ty.clone(), text: format!("g_{name}"), lvalue: true, pad: None, global: None });
                }
                ParamQual::Out | ParamQual::InOut => {
                    params.push(format!("g_{name}: ptr<function, {wt}>"));
                    scope.insert(name.clone(), Var { ty: ty.clone(), text: format!("(*g_{name})"), lvalue: true, pad: None, global: None });
                }
            }
        }
        self.scopes = vec![scope];
        let ret = if f.ret == Ty::Void { String::new() } else { format!(" -> {}", self.wty(&f.ret)?) };
        let mut text = format!("fn {wname}({}){ret} {{\n{copies}", params.join(", "));
        for s in body {
            self.stmt(s, &mut text, 1)?;
        }
        // WGSL needs every path to return; GLSL leaves falling off the
        // end undefined.
        if f.ret != Ty::Void {
            let _ = writeln!(text, "  return {}();", self.wty(&f.ret)?);
        }
        text.push_str("}\n");
        self.out.push_str(&text);
        self.in_fn = false;
        self.scopes.clear();
        Ok(())
    }

    fn lookup(&mut self, name: &str) -> Option<Var> {
        for s in self.scopes.iter().rev() {
            if let Some(v) = s.get(name) {
                return Some(v.clone());
            }
        }
        let v = self.globals.get(name).cloned()?;
        if let Some(g) = &v.global {
            let f = self.cur_fn.clone();
            self.uses.entry(f).or_default().0.insert(g.clone());
        }
        Some(v)
    }

    fn indent(n: usize) -> String {
        "  ".repeat(n)
    }

    /// Emits a statement with the hoisted statements its expressions
    /// needed.
    fn flush(&mut self, out: &mut String, ind: usize, stmt: &str) {
        let pad = Self::indent(ind);
        for p in std::mem::take(&mut self.pre) {
            let _ = writeln!(out, "{pad}{p}");
        }
        if !stmt.is_empty() {
            let _ = writeln!(out, "{pad}{stmt}");
        }
        for p in std::mem::take(&mut self.post) {
            let _ = writeln!(out, "{pad}{p}");
        }
    }

    fn block(&mut self, s: &Stmt, out: &mut String, ind: usize) -> Result<(), String> {
        self.scopes.push(HashMap::new());
        match &s.kind {
            S::Block(list) => {
                for st in list {
                    self.stmt(st, out, ind)?;
                }
            }
            _ => self.stmt(s, out, ind)?,
        }
        self.scopes.pop();
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    fn stmt(&mut self, s: &Stmt, out: &mut String, ind: usize) -> Result<(), String> {
        self.line = s.line;
        let pad = Self::indent(ind);
        match &s.kind {
            S::Empty => {}
            S::Block(_) => {
                let _ = writeln!(out, "{pad}{{");
                self.block(s, out, ind + 1)?;
                let _ = writeln!(out, "{pad}}}");
            }
            S::Decl(list) => {
                for d in list {
                    self.local(d, out, ind)?;
                }
            }
            S::Expr(e) => self.expr_stmt(e, out, ind)?,
            S::If(c, then, els) => {
                let c = self.expr(c)?;
                if c.ty != Ty::BOOL {
                    return self.err("boolean expression expected");
                }
                self.flush(out, ind, &format!("if ({}) {{", c.t));
                self.block(then, out, ind + 1)?;
                if let Some(e) = els {
                    let _ = writeln!(out, "{pad}}} else {{");
                    self.block(e, out, ind + 1)?;
                }
                let _ = writeln!(out, "{pad}}}");
            }
            S::While(c, body) => {
                let _ = writeln!(out, "{pad}loop {{");
                let cv = self.expr(c)?;
                if cv.ty != Ty::BOOL {
                    return self.err("boolean expression expected");
                }
                self.flush(out, ind + 1, &format!("if !({}) {{ break; }}", cv.t));
                self.block(body, out, ind + 1)?;
                let _ = writeln!(out, "{pad}}}");
            }
            S::DoWhile(body, c) => {
                let _ = writeln!(out, "{pad}loop {{");
                self.block(body, out, ind + 1)?;
                let _ = writeln!(out, "{pad}  continuing {{");
                let cv = self.expr(c)?;
                if cv.ty != Ty::BOOL {
                    return self.err("boolean expression expected");
                }
                self.flush(out, ind + 2, &format!("break if !({});", cv.t));
                let _ = writeln!(out, "{pad}  }}");
                let _ = writeln!(out, "{pad}}}");
            }
            S::For(init, cond, inc, body) => {
                let _ = writeln!(out, "{pad}{{");
                self.scopes.push(HashMap::new());
                if let Some(i) = init {
                    self.stmt(i, out, ind + 1)?;
                }
                let _ = writeln!(out, "{pad}  loop {{");
                if let Some(c) = cond {
                    self.line = s.line;
                    let cv = self.expr(c)?;
                    if cv.ty != Ty::BOOL {
                        return self.err("boolean expression expected");
                    }
                    self.flush(out, ind + 2, &format!("if !({}) {{ break; }}", cv.t));
                }
                self.block(body, out, ind + 2)?;
                if let Some(e) = inc {
                    let mut cont = String::new();
                    self.line = s.line;
                    self.expr_stmt(e, &mut cont, ind + 3)?;
                    let _ = writeln!(out, "{pad}    continuing {{");
                    out.push_str(&cont);
                    let _ = writeln!(out, "{pad}    }}");
                }
                let _ = writeln!(out, "{pad}  }}");
                self.scopes.pop();
                let _ = writeln!(out, "{pad}}}");
            }
            S::Switch(sel, cases) => {
                let sv = self.expr(sel)?;
                if !matches!(sv.ty, Ty::Scalar(Kind::I | Kind::U)) {
                    return self.err("init-expression in a switch statement must be a scalar integer");
                }
                self.flush(out, ind, &format!("switch ({}) {{", sv.t));
                // WGSL has no fall-through: a case that does not end in a
                // jump takes the bodies after it.
                let mut has_default = false;
                for (k, (label, _)) in cases.iter().enumerate() {
                    let head = match label {
                        Some(l) => {
                            let lv = self.expr(l)?;
                            if lv.ty != sv.ty {
                                return self.err("case label type does not match the switch's");
                            }
                            format!("case {}: {{", lv.t)
                        }
                        None => {
                            has_default = true;
                            "default: {".to_owned()
                        }
                    };
                    let _ = writeln!(out, "{pad}  {head}");
                    self.scopes.push(HashMap::new());
                    'bodies: for (_, body) in &cases[k..] {
                        for st in body {
                            if matches!(st.kind, S::Break) {
                                break 'bodies;
                            }
                            self.stmt(st, out, ind + 2)?;
                            if matches!(st.kind, S::Return(_) | S::Continue | S::Discard) {
                                break 'bodies;
                            }
                        }
                    }
                    self.scopes.pop();
                    let _ = writeln!(out, "{pad}  }}");
                }
                if !has_default {
                    let _ = writeln!(out, "{pad}  default: {{}}");
                }
                let _ = writeln!(out, "{pad}}}");
            }
            S::Break => {
                let _ = writeln!(out, "{pad}break;");
            }
            S::Continue => {
                let _ = writeln!(out, "{pad}continue;");
            }
            S::Discard => {
                let _ = writeln!(out, "{pad}discard;");
            }
            S::Return(e) => match e {
                None => {
                    if self.ret != Ty::Void {
                        return self.err("'return' : non-void function must return a value");
                    }
                    let _ = writeln!(out, "{pad}return;");
                }
                Some(e) => {
                    let v = self.expr(e)?;
                    if v.ty != self.ret {
                        return self.err(format!("'return' : function return is not matching type: '{}' and '{}'", self.name(&v.ty), self.name(&self.ret)));
                    }
                    self.flush(out, ind, &format!("return {};", v.t));
                }
            },
        }
        Ok(())
    }

    fn local(&mut self, d: &VarDecl, out: &mut String, ind: usize) -> Result<(), String> {
        if matches!(d.ty, Ty::Sampler(_)) {
            return self.err(format!("'{}' : samplers cannot be local variables", d.name));
        }
        if self.scopes.last().is_some_and(|s| s.contains_key(&d.name)) {
            return self.err(format!("'{}' : redefinition", d.name));
        }
        let wt = self.wty(&d.ty)?;
        let init = match &d.init {
            Some(e) => {
                let v = self.expr(e)?;
                let v = self.coerce_init(v, &d.ty)?;
                format!(" = {}", v.t)
            }
            None => String::new(),
        };
        let kw = if d.is_const && d.ty.is_numeric() { "let" } else { "var" };
        self.flush(out, ind, &format!("{kw} g_{}: {wt}{init};", d.name));
        if let Some(s) = self.scopes.last_mut() {
            s.insert(d.name.clone(), Var { ty: d.ty.clone(), text: format!("g_{}", d.name), lvalue: !d.is_const, pad: None, global: None });
        }
        Ok(())
    }

    /// An initializer must have the declared type exactly.
    fn coerce_init(&self, v: V, ty: &Ty) -> Result<V, String> {
        if &v.ty == ty {
            return Ok(v);
        }
        self.err(format!("'=' : cannot convert from '{}' to '{}'", self.name(&v.ty), self.name(ty)))
    }

    fn expr_stmt(&mut self, e: &Expr, out: &mut String, ind: usize) -> Result<(), String> {
        match e {
            Expr::Assign(op, l, r) => {
                let s = self.assign(op, l, r)?;
                self.flush(out, ind, &s);
            }
            Expr::Inc(op, _, x) => {
                let v = self.expr(x)?;
                self.check_inc(&v)?;
                let s = inc_stmt(&v, op);
                self.flush(out, ind, &s);
            }
            Expr::Comma(a, b) => {
                self.expr_stmt(a, out, ind)?;
                self.expr_stmt(b, out, ind)?;
            }
            Expr::Call(name, _) if self.fns.contains_key(name) => {
                let v = self.expr(e)?;
                self.flush(out, ind, &format!("{};", v.t));
            }
            _ => {
                let v = self.expr(e)?;
                if v.ty == Ty::Void {
                    self.flush(out, ind, &format!("{};", v.t));
                } else {
                    self.flush(out, ind, &format!("_ = {};", v.t));
                }
            }
        }
        Ok(())
    }

    fn check_inc(&self, v: &V) -> Result<(), String> {
        if !v.lvalue {
            return self.err("'++' : l-value required");
        }
        if !matches!(v.ty, Ty::Scalar(Kind::F | Kind::I | Kind::U) | Ty::Vec(_, Kind::F | Kind::I | Kind::U)) {
            return self.err("'++' : wrong operand type");
        }
        Ok(())
    }

    /// An assignment statement (`lhs op= rhs;`).
    fn assign(&mut self, op: &'static str, l: &Expr, r: &Expr) -> Result<String, String> {
        // A swizzle of several components is assigned one by one.
        if let Expr::Field(base, sw) = l
            && sw.len() > 1
        {
            let b = self.expr(base)?;
            if let Ty::Vec(n, k) = b.ty {
                if !b.lvalue {
                    return self.err(format!("'{op}' : l-value required"));
                }
                let idx = swizzle(sw, n).ok_or_else(|| format!("{}: '{sw}' : vector field selection out of range", self.line))?;
                let mut seen = HashSet::new();
                if !idx.iter().all(|i| seen.insert(*i)) {
                    return self.err(format!("'{op}' : l-value of swizzle cannot have duplicate components"));
                }
                let target = Ty::Vec(u8::try_from(idx.len()).unwrap_or(4), k);
                let rv = self.expr(r)?;
                let scalar_rhs = matches!(rv.ty, Ty::Scalar(_)) && op != "=";
                if !scalar_rhs {
                    let res = if op == "=" { rv.ty.clone() } else { self.arith(&op[..op.len() - 1], &V::new("", target.clone()), &rv)?.ty };
                    if res != target || (op == "=" && rv.ty != target) {
                        return self.err(format!("'{op}' : cannot convert from '{}' to '{}'", self.name(&rv.ty), self.name(&target)));
                    }
                } else if rv.ty != Ty::Scalar(k) {
                    return self.err(format!("'{op}' : wrong operand types"));
                }
                let rv = self.hold_always(rv);
                let parts: Vec<String> = idx
                    .iter()
                    .enumerate()
                    .map(|(j, &c)| if scalar_rhs { format!("{}.{} {op} {};", b.t, SWZ[c], rv.t) } else { format!("{}.{} {op} {}.{};", b.t, SWZ[c], rv.t, SWZ[j]) })
                    .collect();
                return Ok(parts.join(" "));
            }
        }
        let lv = self.expr(l)?;
        if !lv.lvalue {
            return self.err(format!("'{op}' : l-value required"));
        }
        let rv = self.expr(r)?;
        if op == "=" {
            if lv.ty != rv.ty {
                return self.err(format!("'=' : cannot convert from '{}' to '{}'", self.name(&rv.ty), self.name(&lv.ty)));
            }
            return Ok(format!("{} = {};", lv.t, rv.t));
        }
        let bop = &op[..op.len() - 1];
        let res = self.binary_typed(bop, &lv, &rv)?;
        if res.ty != lv.ty {
            return self.err(format!("'{op}' : cannot convert from '{}' to '{}'", self.name(&res.ty), self.name(&lv.ty)));
        }
        // Rewritten operators (matrix division, shifts, `%` on floats)
        // become a plain assignment.
        let plain = format!("{} {bop} {}", lv.t, rv.t);
        if res.t.trim_matches(|c| c == '(' || c == ')') == plain {
            Ok(format!("{} {op} {};", lv.t, rv.t))
        } else {
            Ok(format!("{} = {};", lv.t, res.t))
        }
    }

    fn hold_always(&mut self, v: V) -> V {
        if simple(&v.t) {
            return v;
        }
        let n = self.temp_name();
        self.pre.push(format!("let {n} = {};", v.t));
        V { t: n, ..v }
    }

    // ---- expressions ---------------------------------------------------------------

    #[allow(clippy::too_many_lines)]
    fn expr(&mut self, e: &Expr) -> Result<V, String> {
        Ok(match e {
            Expr::Int(v) => V::new(format!("{v}i"), Ty::INT),
            Expr::Uint(v) => V::new(format!("{v}u"), Ty::Scalar(Kind::U)),
            Expr::Float(f) => V::new(float_lit(*f), Ty::FLOAT),
            Expr::Bool(b) => V::new(b.to_string(), Ty::BOOL),
            Expr::Ident(n) => {
                let Some(v) = self.lookup(n) else { return self.err(format!("'{n}' : undeclared identifier")) };
                V { t: v.text, ty: v.ty, lvalue: v.lvalue, pad: v.pad }
            }
            Expr::Field(base, f) => {
                let b = self.expr(base)?;
                match &b.ty {
                    Ty::Struct(i) => {
                        let i = *i;
                        let Some((_, ft)) = self.structs[i].fields.iter().find(|(n, _)| n == f) else {
                            return self.err(format!("'{f}' : no such field in structure"));
                        };
                        let ft = ft.clone();
                        let pad = self.pads.get(&(i, f.clone())).copied();
                        let t = match &ft {
                            Ty::Scalar(Kind::B) if i >= self.sh.structs.len() => format!("({}.g_{f} != 0u)", b.t),
                            Ty::Vec(n, Kind::B) if i >= self.sh.structs.len() => format!("({}.g_{f} != vec{n}<u32>())", b.t),
                            Ty::Mat(c, 2) if i >= self.sh.structs.len() => {
                                format!("mat{c}x2<f32>({})", (0..*c).map(|k| format!("{}.g_{f}[{k}].xy", b.t)).collect::<Vec<_>>().join(", "))
                            }
                            _ => format!("{}.g_{f}", b.t),
                        };
                        V { t, ty: ft, lvalue: b.lvalue, pad }
                    }
                    Ty::Vec(n, k) => {
                        let (n, k) = (*n, *k);
                        let idx = swizzle(f, n).ok_or_else(|| format!("{}: '{f}' : vector field selection out of range", self.line))?;
                        if idx.len() > 4 {
                            return self.err(format!("'{f}' : illegal vector field selection"));
                        }
                        let sw: String = idx.iter().map(|&i| SWZ[i]).collect();
                        let ty = if idx.len() == 1 { Ty::Scalar(k) } else { Ty::Vec(u8::try_from(idx.len()).unwrap_or(4), k) };
                        let base = if simple(&b.t) || b.t.starts_with('(') { b.t } else { format!("({})", b.t) };
                        V { t: format!("{base}.{sw}"), ty, lvalue: b.lvalue && idx.len() == 1, pad: None }
                    }
                    _ => return self.err(format!("'{f}' : field selection requires structure or vector on left hand side")),
                }
            }
            Expr::Index(base, idx) => {
                let b = self.expr(base)?;
                let i = self.expr(idx)?;
                if !matches!(i.ty, Ty::Scalar(Kind::I | Kind::U)) {
                    return self.err("'[]' : integer expression required");
                }
                let elem = match &b.ty {
                    Ty::Array(e, n) => {
                        if let Expr::Int(c) = **idx
                            && (c < 0 || c >= i64::from(*n))
                        {
                            return self.err("'[]' : array index out of range");
                        }
                        (**e).clone()
                    }
                    Ty::Vec(_, k) => Ty::Scalar(*k),
                    Ty::Mat(_, r) => Ty::Vec(*r, Kind::F),
                    _ => return self.err("'[]' : left of '[' is not of type array, matrix, or vector"),
                };
                V { t: format!("{}[{}]{}", b.t, i.t, b.pad.unwrap_or("")), ty: elem, lvalue: b.lvalue, pad: None }
            }
            Expr::Length(base) => {
                let b = self.expr(base)?;
                match b.ty {
                    Ty::Array(_, n) => V::new(format!("{n}i"), Ty::INT),
                    Ty::Vec(n, _) => V::new(format!("{n}i"), Ty::INT),
                    Ty::Mat(c, _) => V::new(format!("{c}i"), Ty::INT),
                    _ => return self.err("'length' : methods are supported only on arrays"),
                }
            }
            Expr::Unary(op, a) => {
                let v = self.expr(a)?;
                match *op {
                    "+" => {
                        if !matches!(v.ty.kind(), Some(Kind::F | Kind::I | Kind::U)) {
                            return self.err("'+' : wrong operand type");
                        }
                        V::new(v.t, v.ty)
                    }
                    "-" => match v.ty {
                        Ty::Mat(..) => V::new(format!("({} * -1.0)", v.t), v.ty),
                        Ty::Scalar(Kind::F | Kind::I | Kind::U) | Ty::Vec(_, Kind::F | Kind::I | Kind::U) => V::new(format!("(-{})", v.t), v.ty),
                        _ => return self.err("'-' : wrong operand type"),
                    },
                    "!" => {
                        if v.ty != Ty::BOOL {
                            return self.err(format!("'!' : wrong operand type - no operation '!' exists that takes an operand of type {}", self.name(&v.ty)));
                        }
                        V::new(format!("(!{})", v.t), v.ty)
                    }
                    _ => {
                        if !matches!(v.ty.kind(), Some(Kind::I | Kind::U)) || matches!(v.ty, Ty::Mat(..)) {
                            return self.err("'~' : wrong operand type");
                        }
                        V::new(format!("(~{})", v.t), v.ty)
                    }
                }
            }
            Expr::Inc(op, pre, x) => {
                let v = self.expr(x)?;
                self.check_inc(&v)?;
                if !self.in_fn {
                    return self.err("'++' : not allowed here");
                }
                if *pre {
                    self.pre.push(inc_stmt(&v, op));
                    V::new(v.t.clone(), v.ty)
                } else {
                    // The value before: read into a temporary first.
                    let n = self.temp_name();
                    self.pre.push(format!("let {n} = {};", v.t));
                    self.pre.push(inc_stmt(&v, op));
                    V::new(n, v.ty)
                }
            }
            Expr::Binary(op, a, b) => {
                let av = self.expr(a)?;
                let bv = self.expr(b)?;
                self.binary_typed(op, &av, &bv)?
            }
            Expr::Ternary(c, a, b) => {
                let cv = self.expr(c)?;
                if cv.ty != Ty::BOOL {
                    return self.err("'?:' : boolean expression expected");
                }
                let av = self.expr(a)?;
                let bv = self.expr(b)?;
                if av.ty != bv.ty {
                    return self.err(format!("'?:' : wrong operand types - no operation '?:' exists that takes a left-hand operand of type '{}' and a right operand of type '{}'", self.name(&av.ty), self.name(&bv.ty)));
                }
                if !matches!(av.ty, Ty::Scalar(_) | Ty::Vec(..)) {
                    if !self.in_fn {
                        return self.err("'?:' : not supported for this type here");
                    }
                    // select() takes scalars and vectors only.
                    let n = self.temp_name();
                    let wt = self.wty(&av.ty)?;
                    self.pre.push(format!("var {n}: {wt};"));
                    self.pre.push(format!("if ({}) {{ {n} = {}; }} else {{ {n} = {}; }}", cv.t, av.t, bv.t));
                    V::new(n, av.ty)
                } else {
                    V::new(format!("select({}, {}, {})", bv.t, av.t, cv.t), av.ty)
                }
            }
            Expr::Assign(op, l, r) => {
                if !self.in_fn {
                    return self.err("assignment not allowed here");
                }
                let s = self.assign(op, l, r)?;
                self.pre.push(s);
                let v = self.expr(l)?;
                V::new(v.t, v.ty)
            }
            Expr::Comma(a, b) => {
                if !self.in_fn {
                    return self.err("',' : not allowed here");
                }
                let mut s = String::new();
                self.expr_stmt(a, &mut s, 0)?;
                self.pre.extend(s.lines().map(str::to_owned));
                self.expr(b)?
            }
            Expr::ArrayCtor(ty, args) => {
                let Ty::Array(elem, n) = ty else { return self.err("array constructor expected") };
                if args.len() != *n as usize {
                    return self.err("'constructor' : array constructor needs one argument per array element");
                }
                let mut parts = Vec::new();
                for a in args {
                    let v = self.expr(a)?;
                    if v.ty != **elem {
                        return self.err("'constructor' : array constructor argument not correct type to construct array element");
                    }
                    parts.push(v.t);
                }
                V::new(format!("{}({})", self.wty(ty)?, parts.join(", ")), ty.clone())
            }
            Expr::Call(name, args) => self.call(name, args)?,
        })
    }

    #[allow(clippy::too_many_lines)]
    fn binary_typed(&mut self, op: &str, a: &V, b: &V) -> Result<V, String> {
        let bad = |s: &Self| s.err(format!("'{op}' : wrong operand types - no operation '{op}' exists that takes a left-hand operand of type '{}' and a right operand of type '{}' (or there is no acceptable conversion)", s.name(&a.ty), s.name(&b.ty)));
        match op {
            "+" | "-" | "*" | "/" | "%" => self.arith(op, a, b),
            "<" | ">" | "<=" | ">=" => {
                if a.ty != b.ty || !matches!(a.ty, Ty::Scalar(Kind::F | Kind::I | Kind::U)) {
                    return bad(self);
                }
                Ok(V::new(format!("({} {op} {})", a.t, b.t), Ty::BOOL))
            }
            "==" | "!=" => {
                if a.ty != b.ty {
                    return bad(self);
                }
                let t = match &a.ty {
                    Ty::Scalar(_) => format!("({} {op} {})", a.t, b.t),
                    Ty::Vec(..) => {
                        if op == "==" {
                            format!("all({} == {})", a.t, b.t)
                        } else {
                            format!("any({} != {})", a.t, b.t)
                        }
                    }
                    Ty::Mat(c, _) => {
                        let (a2, b2) = (self.hold(a.clone()), self.hold(b.clone()));
                        let cols: Vec<String> = (0..*c).map(|i| format!("all({}[{i}] == {}[{i}])", a2.t, b2.t)).collect();
                        let all = format!("({})", cols.join(" && "));
                        if op == "==" { all } else { format!("(!{all})") }
                    }
                    _ => return self.err(format!("'{op}' : comparison of structures and arrays is not supported")),
                };
                Ok(V::new(t, Ty::BOOL))
            }
            "&&" | "||" | "^^" => {
                if a.ty != Ty::BOOL || b.ty != Ty::BOOL {
                    return bad(self);
                }
                let wop = if op == "^^" { "!=" } else { op };
                Ok(V::new(format!("({} {wop} {})", a.t, b.t), Ty::BOOL))
            }
            "&" | "|" | "^" => {
                let ok = |t: &Ty| matches!(t, Ty::Scalar(Kind::I | Kind::U) | Ty::Vec(_, Kind::I | Kind::U));
                if !ok(&a.ty) || !ok(&b.ty) || a.ty.kind() != b.ty.kind() {
                    return bad(self);
                }
                let ty = if let Ty::Vec(..) = a.ty { a.ty.clone() } else { b.ty.clone() };
                let (at, bt) = splat_pair(a, b);
                Ok(V::new(format!("({at} {op} {bt})"), ty))
            }
            "<<" | ">>" => {
                let ok = |t: &Ty| matches!(t, Ty::Scalar(Kind::I | Kind::U) | Ty::Vec(_, Kind::I | Kind::U));
                if !ok(&a.ty) || !ok(&b.ty) {
                    return bad(self);
                }
                let shift = match (&a.ty, &b.ty) {
                    (Ty::Vec(n, _), Ty::Scalar(_)) => format!("vec{n}<u32>(u32({}))", b.t),
                    (Ty::Scalar(_), Ty::Vec(..)) => return bad(self),
                    (Ty::Vec(n, _), Ty::Vec(m, _)) if n == m => format!("vec{n}<u32>({})", b.t),
                    (Ty::Vec(..), Ty::Vec(..)) => return bad(self),
                    _ => format!("u32({})", b.t),
                };
                Ok(V::new(format!("({} {op} {shift})", a.t), a.ty.clone()))
            }
            _ => bad(self),
        }
    }

    /// `+ - * / %` with GLSL's operand rules.
    fn arith(&mut self, op: &str, a: &V, b: &V) -> Result<V, String> {
        let bad = |s: &Self| s.err(format!("'{op}' : wrong operand types - no operation '{op}' exists that takes a left-hand operand of type '{}' and a right operand of type '{}' (or there is no acceptable conversion)", s.name(&a.ty), s.name(&b.ty)));
        let (ka, kb) = (a.ty.kind(), b.ty.kind());
        if ka.is_none() || ka != kb || ka == Some(Kind::B) {
            return bad(self);
        }
        if op == "%" && ka == Some(Kind::F) {
            return bad(self);
        }
        let plain = |ty: Ty| Ok(V::new(format!("({} {op} {})", a.t, b.t), ty));
        match (&a.ty, &b.ty) {
            (Ty::Scalar(_), Ty::Scalar(_)) => plain(a.ty.clone()),
            (Ty::Vec(n, _), Ty::Vec(m, _)) if n == m => plain(a.ty.clone()),
            (Ty::Vec(..), Ty::Scalar(_)) => plain(a.ty.clone()),
            (Ty::Scalar(_), Ty::Vec(..)) => plain(b.ty.clone()),
            (Ty::Mat(c1, r1), Ty::Mat(c2, r2)) => match op {
                "*" if c1 == r2 => plain(Ty::Mat(*c2, *r1)),
                "+" | "-" if c1 == c2 && r1 == r2 => plain(a.ty.clone()),
                "/" if c1 == c2 && r1 == r2 => {
                    let (a2, b2) = (self.hold(a.clone()), self.hold(b.clone()));
                    let cols: Vec<String> = (0..*c1).map(|i| format!("{}[{i}] / {}[{i}]", a2.t, b2.t)).collect();
                    Ok(V::new(format!("mat{c1}x{r1}<f32>({})", cols.join(", ")), a.ty.clone()))
                }
                _ => bad(self),
            },
            (Ty::Mat(c, _), Ty::Vec(n, _)) if op == "*" && c == n => {
                let Ty::Mat(_, r) = a.ty else { unreachable!() };
                plain(Ty::Vec(r, Kind::F))
            }
            (Ty::Vec(n, _), Ty::Mat(_, r)) if op == "*" && r == n => {
                let Ty::Mat(c, _) = b.ty else { unreachable!() };
                plain(Ty::Vec(c, Kind::F))
            }
            (Ty::Mat(..), Ty::Scalar(_)) => match op {
                "*" => plain(a.ty.clone()),
                "/" => Ok(V::new(format!("({} * (1.0 / {}))", a.t, b.t), a.ty.clone())),
                _ => self.mat_scalar(op, a, b, false),
            },
            (Ty::Scalar(_), Ty::Mat(..)) => match op {
                "*" => plain(b.ty.clone()),
                _ => self.mat_scalar(op, b, a, true),
            },
            _ => bad(self),
        }
    }

    /// `mat ± s`, `s / mat`, … component-wise, column by column.
    fn mat_scalar(&mut self, op: &str, m: &V, s: &V, scalar_first: bool) -> Result<V, String> {
        let Ty::Mat(c, r) = m.ty else { return self.err("matrix expected") };
        let (m2, s2) = (self.hold(m.clone()), self.hold(s.clone()));
        let cols: Vec<String> = (0..c).map(|i| if scalar_first { format!("{} {op} {}[{i}]", s2.t, m2.t) } else { format!("{}[{i}] {op} {}", m2.t, s2.t) }).collect();
        Ok(V::new(format!("mat{c}x{r}<f32>({})", cols.join(", ")), m.ty.clone()))
    }

    /// Converts a scalar or vector to `kind`.
    fn conv(&self, v: &V, kind: Kind) -> String {
        match &v.ty {
            Ty::Scalar(k) if *k == kind => v.t.clone(),
            Ty::Scalar(_) => format!("{}({})", kind_name(kind), v.t),
            Ty::Vec(_, k) if *k == kind => v.t.clone(),
            Ty::Vec(n, _) => format!("vec{n}<{}>({})", kind_name(kind), v.t),
            _ => v.t.clone(),
        }
    }

    /// The scalar components of a value, as WGSL expressions.
    fn components(&mut self, v: V) -> Vec<String> {
        match v.ty {
            Ty::Scalar(_) => vec![v.t],
            Ty::Vec(n, _) => {
                let v = self.hold(v);
                (0..n).map(|i| format!("{}.{}", v.t, SWZ[i as usize])).collect()
            }
            Ty::Mat(c, r) => {
                let v = self.hold(v);
                (0..c).flat_map(|i| (0..r).map(move |j| (i, j))).map(|(i, j)| format!("{}[{i}][{j}]", v.t)).collect()
            }
            _ => Vec::new(),
        }
    }

    #[allow(clippy::too_many_lines)]
    fn construct(&mut self, ty: Ty, args: Vec<V>) -> Result<V, String> {
        if args.is_empty() {
            return self.err("'constructor' : constructor does not have any arguments");
        }
        for a in &args {
            if !a.ty.is_numeric() && !matches!(ty, Ty::Struct(_)) {
                return self.err(format!("'constructor' : cannot convert a variable of type '{}'", self.name(&a.ty)));
            }
        }
        match &ty {
            Ty::Scalar(k) => {
                if args.len() > 1 {
                    return self.err("'constructor' : too many arguments");
                }
                let a = &args[0];
                let first = match &a.ty {
                    Ty::Scalar(_) => a.clone(),
                    Ty::Vec(_, kk) => V::new(format!("{}.x", paren(&a.t)), Ty::Scalar(*kk)),
                    Ty::Mat(..) => V::new(format!("{}[0][0]", paren(&a.t)), Ty::FLOAT),
                    _ => unreachable!(),
                };
                Ok(V::new(self.conv(&first, *k), ty))
            }
            Ty::Vec(n, k) => {
                let (n, k) = (*n, *k);
                let wt = format!("vec{n}<{}>", kind_name(k));
                if args.len() == 1 {
                    let a = args[0].clone();
                    return Ok(match &a.ty {
                        Ty::Scalar(_) => V::new(format!("{wt}({})", self.conv(&a, k)), ty),
                        Ty::Vec(m, _) if *m == n => V::new(self.conv(&a, k), ty),
                        Ty::Vec(m, kk) if *m > n => {
                            let sw: String = SWZ[..n as usize].iter().collect();
                            let part = V::new(format!("{}.{sw}", paren(&a.t)), Ty::Vec(n, *kk));
                            V::new(self.conv(&part, k), ty)
                        }
                        Ty::Vec(..) => return self.err("'constructor' : not enough data provided for construction"),
                        Ty::Mat(..) => {
                            let comps = self.components(a);
                            if comps.len() < n as usize {
                                return self.err("'constructor' : not enough data provided for construction");
                            }
                            let parts: Vec<String> = comps[..n as usize].iter().map(|c| if k == Kind::F { c.clone() } else { format!("{}({c})", kind_name(k)) }).collect();
                            V::new(format!("{wt}({})", parts.join(", ")), ty)
                        }
                        _ => unreachable!(),
                    });
                }
                let mut parts = Vec::new();
                let mut count = 0u32;
                let total = args.len();
                for (i, a) in args.into_iter().enumerate() {
                    if count >= u32::from(n) {
                        return self.err("'constructor' : too many arguments");
                    }
                    let need = u32::from(n) - count;
                    let c = a.ty.components();
                    if let Ty::Mat(..) = a.ty {
                        for comp in self.components(a).into_iter().take(need as usize) {
                            parts.push(if k == Kind::F { comp } else { format!("{}({comp})", kind_name(k)) });
                            count += 1;
                        }
                        continue;
                    }
                    if c > need {
                        if i + 1 != total {
                            return self.err("'constructor' : too many arguments");
                        }
                        let sw: String = SWZ[..need as usize].iter().collect();
                        let kk = a.ty.kind().unwrap_or(Kind::F);
                        let part = if need == 1 { V::new(format!("{}.x", paren(&a.t)), Ty::Scalar(kk)) } else { V::new(format!("{}.{sw}", paren(&a.t)), Ty::Vec(u8::try_from(need).unwrap_or(4), kk)) };
                        parts.push(self.conv(&part, k));
                        count += need;
                    } else {
                        parts.push(self.conv(&a, k));
                        count += c;
                    }
                }
                if count < u32::from(n) {
                    return self.err("'constructor' : not enough data provided for construction");
                }
                Ok(V::new(format!("{wt}({})", parts.join(", ")), ty))
            }
            Ty::Mat(c, r) => {
                let (c, r) = (*c, *r);
                let wt = format!("mat{c}x{r}<f32>");
                if args.len() == 1 {
                    let a = args[0].clone();
                    match &a.ty {
                        Ty::Scalar(_) => {
                            let s = self.hold(V::new(self.conv(&a, Kind::F), Ty::FLOAT));
                            let cols: Vec<String> = (0..c).map(|i| format!("vec{r}<f32>({})", (0..r).map(|j| if i == j { s.t.clone() } else { "0.0".into() }).collect::<Vec<_>>().join(", "))).collect();
                            return Ok(V::new(format!("{wt}({})", cols.join(", ")), ty));
                        }
                        Ty::Mat(sc, sr) => {
                            let (sc, sr) = (*sc, *sr);
                            let m = self.hold(a);
                            let cols: Vec<String> = (0..c)
                                .map(|i| {
                                    let comps: Vec<String> = (0..r)
                                        .map(|j| {
                                            if i < sc && j < sr {
                                                format!("{}[{i}][{j}]", m.t)
                                            } else if i == j {
                                                "1.0".into()
                                            } else {
                                                "0.0".into()
                                            }
                                        })
                                        .collect();
                                    format!("vec{r}<f32>({})", comps.join(", "))
                                })
                                .collect();
                            return Ok(V::new(format!("{wt}({})", cols.join(", ")), ty));
                        }
                        _ => {}
                    }
                }
                // Columns given as vectors of the right size.
                if args.len() == c as usize && args.iter().all(|a| a.ty == Ty::Vec(r, Kind::F)) {
                    let cols: Vec<String> = args.into_iter().map(|a| a.t).collect();
                    return Ok(V::new(format!("{wt}({})", cols.join(", ")), ty));
                }
                let mut comps = Vec::new();
                for a in args {
                    if a.ty.kind() != Some(Kind::F) {
                        let k = a.ty.clone();
                        let cv = self.conv(&a, Kind::F);
                        comps.extend(self.components(V::new(cv, match k {
                            Ty::Vec(n, _) => Ty::Vec(n, Kind::F),
                            _ => Ty::FLOAT,
                        })));
                    } else {
                        comps.extend(self.components(a));
                    }
                }
                let need = (u32::from(c) * u32::from(r)) as usize;
                if comps.len() < need {
                    return self.err("'constructor' : not enough data provided for construction");
                }
                comps.truncate(need);
                Ok(V::new(format!("{wt}({})", comps.join(", ")), ty))
            }
            Ty::Struct(i) => {
                let fields = self.structs[*i].fields.clone();
                if fields.len() != args.len() {
                    return self.err("'constructor' : Number of constructor parameters does not match the number of structure fields");
                }
                let mut parts = Vec::new();
                for ((_, ft), a) in fields.iter().zip(args) {
                    if &a.ty != ft {
                        return self.err("'constructor' : cannot convert parameter");
                    }
                    parts.push(a.t);
                }
                Ok(V::new(format!("{}({})", self.struct_name(*i), parts.join(", ")), ty))
            }
            _ => self.err("'constructor' : cannot construct this type"),
        }
    }

    #[allow(clippy::too_many_lines)]
    fn call(&mut self, name: &str, args: &[Expr]) -> Result<V, String> {
        // Constructors.
        let ctor = super::parse::basic_type(name, self.es3).or_else(|| self.sh.structs.iter().position(|s| s.name == name).map(Ty::Struct));
        if let Some(ty) = ctor {
            let mut vals = Vec::new();
            for a in args {
                vals.push(self.expr(a)?);
            }
            return self.construct(ty, vals);
        }
        // User functions (they may overload built-in names in ES 1.00).
        if self.fns.contains_key(name) {
            let mut vals = Vec::new();
            for a in args {
                vals.push(self.expr(a)?);
            }
            let sigs = &self.fns[name];
            let Some(sig) = sigs.iter().find(|s| s.params.len() == vals.len() && s.params.iter().zip(&vals).all(|(p, v)| p.0 == v.ty)) else {
                if builtin_name(name) {
                    return self.builtin(name, vals);
                }
                return self.err(format!("'{name}' : no matching overloaded function found"));
            };
            let (wname, ret, params) = (sig.wgsl.clone(), sig.ret.clone(), sig.params.iter().map(|p| p.1).collect::<Vec<_>>());
            let f = self.cur_fn.clone();
            self.uses.entry(f).or_default().1.insert(wname.clone());
            let mut parts = Vec::new();
            for (v, q) in vals.into_iter().zip(params) {
                if let Ty::Sampler(_) = v.ty {
                    parts.push(v.t.replace('\u{1}', ", "));
                    continue;
                }
                match q {
                    ParamQual::In => parts.push(v.t),
                    ParamQual::Out | ParamQual::InOut => {
                        if !v.lvalue {
                            return self.err(format!("'{name}' : l-value required for out parameter"));
                        }
                        if !self.in_fn {
                            return self.err("out parameters are not allowed here");
                        }
                        // Through a local: WGSL pointers can't point into
                        // swizzles or private variables of function
                        // parameters.
                        let n = self.temp_name();
                        let wt = self.wty(&v.ty)?;
                        self.pre.push(format!("var {n}: {wt} = {};", v.t));
                        self.post.push(format!("{} = {n};", v.t));
                        parts.push(format!("&{n}"));
                    }
                }
            }
            return Ok(V::new(format!("{wname}({})", parts.join(", ")), ret));
        }
        let mut vals = Vec::new();
        for a in args {
            vals.push(self.expr(a)?);
        }
        self.builtin(name, vals)
    }

    fn need(&self, name: &str, args: &[V], n: usize) -> Result<(), String> {
        if args.len() == n { Ok(()) } else { self.err(format!("'{name}' : no matching overloaded function found")) }
    }

    /// Checks that `args` are all the same float genType.
    fn gen_f(&self, name: &str, args: &[V]) -> Result<Ty, String> {
        let t = &args[0].ty;
        if !matches!(t, Ty::Scalar(Kind::F) | Ty::Vec(_, Kind::F)) || args.iter().any(|a| &a.ty != t) {
            return self.err(format!("'{name}' : no matching overloaded function found"));
        }
        Ok(t.clone())
    }

    /// A scalar argument splatted to `ty` (a vector), or the value as is.
    fn splat(&self, v: &V, ty: &Ty) -> String {
        match (ty, &v.ty) {
            (Ty::Vec(n, k), Ty::Scalar(_)) => format!("vec{n}<{}>({})", kind_name(*k), v.t),
            _ => v.t.clone(),
        }
    }

    #[allow(clippy::too_many_lines)]
    fn builtin(&mut self, name: &str, args: Vec<V>) -> Result<V, String> {
        let nomatch = |s: &Self| s.err(format!("'{name}' : no matching overloaded function found"));
        if let Some(r) = self.texture_fn(name, &args)? {
            return Ok(r);
        }
        let fl = |t: &Ty| matches!(t, Ty::Scalar(Kind::F) | Ty::Vec(_, Kind::F));
        let num = |t: &Ty| matches!(t, Ty::Scalar(Kind::F | Kind::I | Kind::U) | Ty::Vec(_, Kind::F | Kind::I | Kind::U));
        let simple1 = |s: &Self, w: &str, args: &[V]| -> Result<V, String> {
            s.need(name, args, 1)?;
            if !fl(&args[0].ty) {
                return nomatch(s);
            }
            Ok(V::new(format!("{w}({})", args[0].t), args[0].ty.clone()))
        };
        match name {
            "radians" | "degrees" | "sin" | "cos" | "tan" | "asin" | "acos" | "exp" | "log" | "exp2" | "log2" | "sqrt" | "floor" | "ceil" | "fract" | "normalize" | "sinh" | "cosh"
            | "tanh" | "asinh" | "acosh" | "atanh" | "trunc" => simple1(self, name, &args),
            "dFdx" | "dFdy" | "fwidth" => {
                if self.stage != Stage::Fragment {
                    return self.err(format!("'{name}' : no matching overloaded function found"));
                }
                simple1(self, match name {
                    "dFdx" => "dpdx",
                    "dFdy" => "dpdy",
                    _ => "fwidth",
                }, &args)
            }
            "inversesqrt" => simple1(self, "inverseSqrt", &args),
            "round" | "roundEven" => simple1(self, "round", &args),
            "atan" => match args.len() {
                1 => simple1(self, "atan", &args),
                2 => {
                    let t = self.gen_f(name, &args)?;
                    Ok(V::new(format!("atan2({}, {})", args[0].t, args[1].t), t))
                }
                _ => nomatch(self),
            },
            "pow" => {
                self.need(name, &args, 2)?;
                let t = self.gen_f(name, &args)?;
                Ok(V::new(format!("pow({}, {})", args[0].t, args[1].t), t))
            }
            "abs" | "sign" => {
                self.need(name, &args, 1)?;
                if !matches!(args[0].ty, Ty::Scalar(Kind::F | Kind::I) | Ty::Vec(_, Kind::F | Kind::I)) {
                    return nomatch(self);
                }
                Ok(V::new(format!("{name}({})", args[0].t), args[0].ty.clone()))
            }
            "mod" => {
                self.need(name, &args, 2)?;
                let t = args[0].ty.clone();
                if !fl(&t) || !(args[1].ty == t || args[1].ty == Ty::FLOAT) {
                    return nomatch(self);
                }
                let (x, y) = (self.hold(args[0].clone()), self.hold(args[1].clone()));
                Ok(V::new(format!("({0} - {1} * floor({0} / {1}))", x.t, y.t), t))
            }
            "min" | "max" => {
                self.need(name, &args, 2)?;
                let t = args[0].ty.clone();
                if !num(&t) || !(args[1].ty == t || (matches!(t, Ty::Vec(..)) && Some(args[1].ty.clone()) == t.kind().map(Ty::Scalar))) {
                    return nomatch(self);
                }
                Ok(V::new(format!("{name}({}, {})", args[0].t, self.splat(&args[1], &t)), t))
            }
            "clamp" => {
                self.need(name, &args, 3)?;
                let t = args[0].ty.clone();
                let ok = |v: &V| v.ty == t || (matches!(t, Ty::Vec(..)) && Some(v.ty.clone()) == t.kind().map(Ty::Scalar));
                if !num(&t) || !ok(&args[1]) || !ok(&args[2]) || args[1].ty != args[2].ty {
                    return nomatch(self);
                }
                Ok(V::new(format!("clamp({}, {}, {})", args[0].t, self.splat(&args[1], &t), self.splat(&args[2], &t)), t))
            }
            "mix" => {
                self.need(name, &args, 3)?;
                let t = args[0].ty.clone();
                if args[1].ty != t {
                    return nomatch(self);
                }
                match &args[2].ty {
                    a if a.kind() == Some(Kind::B) && (a == &t || (matches!(t, Ty::Scalar(_)) && a == &Ty::BOOL) || matches!((a, &t), (Ty::Vec(n, _), Ty::Vec(m, _)) if n == m)) => {
                        Ok(V::new(format!("select({}, {}, {})", args[0].t, args[1].t, args[2].t), t))
                    }
                    a if fl(&t) && (a == &t || a == &Ty::FLOAT) => Ok(V::new(format!("mix({}, {}, {})", args[0].t, args[1].t, args[2].t), t)),
                    _ => nomatch(self),
                }
            }
            "step" => {
                self.need(name, &args, 2)?;
                let t = args[1].ty.clone();
                if !fl(&t) || !(args[0].ty == t || args[0].ty == Ty::FLOAT) {
                    return nomatch(self);
                }
                Ok(V::new(format!("step({}, {})", self.splat(&args[0], &t), args[1].t), t))
            }
            "smoothstep" => {
                self.need(name, &args, 3)?;
                let t = args[2].ty.clone();
                if !fl(&t) || args[0].ty != args[1].ty || !(args[0].ty == t || args[0].ty == Ty::FLOAT) {
                    return nomatch(self);
                }
                Ok(V::new(format!("smoothstep({}, {}, {})", self.splat(&args[0], &t), self.splat(&args[1], &t), args[2].t), t))
            }
            "length" => {
                self.need(name, &args, 1)?;
                if !fl(&args[0].ty) {
                    return nomatch(self);
                }
                Ok(V::new(format!("length({})", args[0].t), Ty::FLOAT))
            }
            "distance" | "dot" => {
                self.need(name, &args, 2)?;
                self.gen_f(name, &args)?;
                if args[0].ty == Ty::FLOAT {
                    // WGSL's dot takes vectors only.
                    return Ok(V::new(if name == "dot" { format!("({} * {})", args[0].t, args[1].t) } else { format!("abs({} - {})", args[0].t, args[1].t) }, Ty::FLOAT));
                }
                Ok(V::new(format!("{name}({}, {})", args[0].t, args[1].t), Ty::FLOAT))
            }
            "cross" => {
                self.need(name, &args, 2)?;
                if args[0].ty != Ty::Vec(3, Kind::F) || args[1].ty != args[0].ty {
                    return nomatch(self);
                }
                Ok(V::new(format!("cross({}, {})", args[0].t, args[1].t), args[0].ty.clone()))
            }
            "faceforward" => {
                self.need(name, &args, 3)?;
                let t = self.gen_f(name, &args)?;
                if t == Ty::FLOAT {
                    return Ok(V::new(format!("select(-{0}, {0}, ({2} * {1}) < 0.0)", args[0].t, args[1].t, args[2].t), t));
                }
                Ok(V::new(format!("faceForward({}, {}, {})", args[0].t, args[1].t, args[2].t), t))
            }
            "reflect" => {
                self.need(name, &args, 2)?;
                let t = self.gen_f(name, &args)?;
                if t == Ty::FLOAT {
                    let (i, n) = (self.hold(args[0].clone()), self.hold(args[1].clone()));
                    return Ok(V::new(format!("({0} - 2.0 * {1} * {0} * {1})", i.t, n.t), t));
                }
                Ok(V::new(format!("reflect({}, {})", args[0].t, args[1].t), t))
            }
            "refract" => {
                self.need(name, &args, 3)?;
                let t = args[0].ty.clone();
                if !fl(&t) || args[1].ty != t || args[2].ty != Ty::FLOAT || t == Ty::FLOAT {
                    return nomatch(self);
                }
                Ok(V::new(format!("refract({}, {}, {})", args[0].t, args[1].t, args[2].t), t))
            }
            "matrixCompMult" => {
                self.need(name, &args, 2)?;
                let Ty::Mat(c, r) = args[0].ty else { return nomatch(self) };
                if args[1].ty != args[0].ty {
                    return nomatch(self);
                }
                let (a, b) = (self.hold(args[0].clone()), self.hold(args[1].clone()));
                let cols: Vec<String> = (0..c).map(|i| format!("{}[{i}] * {}[{i}]", a.t, b.t)).collect();
                Ok(V::new(format!("mat{c}x{r}<f32>({})", cols.join(", ")), args[0].ty.clone()))
            }
            "outerProduct" => {
                self.need(name, &args, 2)?;
                let (Ty::Vec(r, Kind::F), Ty::Vec(c, Kind::F)) = (&args[0].ty, &args[1].ty) else { return nomatch(self) };
                let (r, c) = (*r, *c);
                let (a, b) = (self.hold(args[0].clone()), self.hold(args[1].clone()));
                let cols: Vec<String> = (0..c).map(|i| format!("{} * {}.{}", a.t, b.t, SWZ[i as usize])).collect();
                Ok(V::new(format!("mat{c}x{r}<f32>({})", cols.join(", ")), Ty::Mat(c, r)))
            }
            "transpose" => {
                self.need(name, &args, 1)?;
                let Ty::Mat(c, r) = args[0].ty else { return nomatch(self) };
                Ok(V::new(format!("transpose({})", args[0].t), Ty::Mat(r, c)))
            }
            "determinant" => {
                self.need(name, &args, 1)?;
                let Ty::Mat(c, r) = args[0].ty else { return nomatch(self) };
                if c != r {
                    return nomatch(self);
                }
                Ok(V::new(format!("determinant({})", args[0].t), Ty::FLOAT))
            }
            "inverse" => {
                self.need(name, &args, 1)?;
                let Ty::Mat(c, r) = args[0].ty else { return nomatch(self) };
                if c != r {
                    return nomatch(self);
                }
                self.helpers.insert(match c {
                    2 => "inverse2",
                    3 => "inverse3",
                    _ => "inverse4",
                });
                Ok(V::new(format!("gl_inverse{c}({})", args[0].t), args[0].ty.clone()))
            }
            "lessThan" | "lessThanEqual" | "greaterThan" | "greaterThanEqual" | "equal" | "notEqual" => {
                self.need(name, &args, 2)?;
                let Ty::Vec(n, k) = args[0].ty else { return nomatch(self) };
                if args[1].ty != args[0].ty || (k == Kind::B && !matches!(name, "equal" | "notEqual")) {
                    return nomatch(self);
                }
                let op = match name {
                    "lessThan" => "<",
                    "lessThanEqual" => "<=",
                    "greaterThan" => ">",
                    "greaterThanEqual" => ">=",
                    "equal" => "==",
                    _ => "!=",
                };
                Ok(V::new(format!("({} {op} {})", args[0].t, args[1].t), Ty::Vec(n, Kind::B)))
            }
            "any" | "all" => {
                self.need(name, &args, 1)?;
                if !matches!(args[0].ty, Ty::Vec(_, Kind::B)) {
                    return nomatch(self);
                }
                Ok(V::new(format!("{name}({})", args[0].t), Ty::BOOL))
            }
            "not" => {
                self.need(name, &args, 1)?;
                if !matches!(args[0].ty, Ty::Vec(_, Kind::B)) {
                    return nomatch(self);
                }
                Ok(V::new(format!("(!{})", args[0].t), args[0].ty.clone()))
            }
            "isnan" | "isinf" if self.es3 => {
                self.need(name, &args, 1)?;
                if !fl(&args[0].ty) {
                    return nomatch(self);
                }
                let bty = match args[0].ty {
                    Ty::Vec(n, _) => Ty::Vec(n, Kind::B),
                    _ => Ty::BOOL,
                };
                let x = self.hold(args[0].clone());
                let t = if name == "isnan" {
                    // Through the bits: fast math may assume x == x.
                    let u = match args[0].ty {
                        Ty::Vec(n, _) => format!("vec{n}<u32>"),
                        _ => "u32".into(),
                    };
                    format!("((bitcast<{u}>({0}) & {u}(0x7fffffffu)) > {u}(0x7f800000u))", x.t)
                } else {
                    let u = match args[0].ty {
                        Ty::Vec(n, _) => format!("vec{n}<u32>"),
                        _ => "u32".into(),
                    };
                    format!("((bitcast<{u}>({0}) & {u}(0x7fffffffu)) == {u}(0x7f800000u))", x.t)
                };
                Ok(V::new(t, bty))
            }
            "floatBitsToInt" | "floatBitsToUint" | "intBitsToFloat" | "uintBitsToFloat" if self.es3 => {
                self.need(name, &args, 1)?;
                let (from, to) = match name {
                    "floatBitsToInt" => (Kind::F, Kind::I),
                    "floatBitsToUint" => (Kind::F, Kind::U),
                    "intBitsToFloat" => (Kind::I, Kind::F),
                    _ => (Kind::U, Kind::F),
                };
                let ty = match args[0].ty {
                    Ty::Scalar(k) if k == from => Ty::Scalar(to),
                    Ty::Vec(n, k) if k == from => Ty::Vec(n, to),
                    _ => return nomatch(self),
                };
                Ok(V::new(format!("bitcast<{}>({})", self.wty(&ty)?, args[0].t), ty))
            }
            "packSnorm2x16" | "packUnorm2x16" | "packHalf2x16" if self.es3 => {
                self.need(name, &args, 1)?;
                if args[0].ty != Ty::Vec(2, Kind::F) {
                    return nomatch(self);
                }
                let w = match name {
                    "packSnorm2x16" => "pack2x16snorm",
                    "packUnorm2x16" => "pack2x16unorm",
                    _ => "pack2x16float",
                };
                Ok(V::new(format!("{w}({})", args[0].t), Ty::Scalar(Kind::U)))
            }
            "unpackSnorm2x16" | "unpackUnorm2x16" | "unpackHalf2x16" if self.es3 => {
                self.need(name, &args, 1)?;
                if args[0].ty != Ty::Scalar(Kind::U) {
                    return nomatch(self);
                }
                let w = match name {
                    "unpackSnorm2x16" => "unpack2x16snorm",
                    "unpackUnorm2x16" => "unpack2x16unorm",
                    _ => "unpack2x16float",
                };
                Ok(V::new(format!("{w}({})", args[0].t), Ty::Vec(2, Kind::F)))
            }
            "modf" if self.es3 => {
                self.need(name, &args, 2)?;
                if !fl(&args[0].ty) || args[1].ty != args[0].ty || !args[1].lvalue || !self.in_fn {
                    return nomatch(self);
                }
                let n = self.temp_name();
                self.pre.push(format!("let {n} = modf({});", args[0].t));
                self.pre.push(format!("{} = {n}.whole;", args[1].t));
                Ok(V::new(format!("{n}.fract"), args[0].ty.clone()))
            }
            _ => self.err(format!("'{name}' : no matching overloaded function found")),
        }
    }

    /// Texture lookups, or `None` for other names.
    #[allow(clippy::too_many_lines)]
    fn texture_fn(&mut self, name: &str, args: &[V]) -> Result<Option<V>, String> {
        let es1 = [
            "texture2D", "texture2DProj", "texture2DLod", "texture2DProjLod", "textureCube", "textureCubeLod", "texture2DLodEXT", "texture2DProjLodEXT", "textureCubeLodEXT", "texture2DGradEXT",
            "texture2DProjGradEXT", "textureCubeGradEXT",
        ];
        let es3 = ["texture", "textureProj", "textureLod", "textureOffset", "textureLodOffset", "textureGrad", "texelFetch", "texelFetchOffset", "textureSize", "textureProjLod", "textureGradOffset"];
        let is_es1 = es1.contains(&name);
        if !(is_es1 && !self.es3 || es3.contains(&name) && self.es3) {
            return Ok(None);
        }
        let line = self.line;
        let fail = || Err::<Option<V>, String>(format!("{line}: '{name}' : no matching overloaded function found"));
        let Some(Ty::Sampler(smp)) = args.first().map(|a| a.ty.clone()) else { return fail() };
        let (t, s) = args[0].t.split_once('\u{1}').map(|(a, b)| (a.to_owned(), b.to_owned())).unwrap_or_default();
        let coord_n = match smp.dim {
            Dim::D2 => 2,
            Dim::D3 | Dim::Cube | Dim::D2Array => 3,
        };
        let frag = self.stage == Stage::Fragment;
        let result_ty = if smp.shadow {
            Ty::FLOAT
        } else {
            Ty::Vec(4, smp.kind)
        };
        let arg = |i: usize| args.get(i);
        // The coordinate as WGSL arguments: (coords[, array index]).
        let coords = |s: &mut Self, p: &V, proj: bool| -> Result<(String, Option<String>, Option<String>), String> {
            // Returns (coords, array_index, depth_ref).
            let pn = match p.ty {
                Ty::Vec(n, Kind::F) => n,
                _ => return s.err(format!("'{name}' : no matching overloaded function found")),
            };
            let p = s.hold(p.clone());
            if proj {
                let last = SWZ[pn as usize - 1];
                let sw: String = SWZ[..coord_n].iter().collect();
                if smp.shadow {
                    return Ok((format!("({0}.xy / {0}.{last})", p.t), None, Some(format!("({0}.z / {0}.{last})", p.t))));
                }
                return Ok((format!("({0}.{sw} / {0}.{last})", p.t), None, None));
            }
            let need = coord_n + usize::from(smp.shadow);
            if (pn as usize) < need {
                return s.err(format!("'{name}' : no matching overloaded function found"));
            }
            match (smp.dim, smp.shadow) {
                (Dim::D2Array, false) => Ok((format!("{}.xy", p.t), Some(format!("i32(floor({}.z + 0.5))", p.t)), None)),
                (Dim::D2Array, true) => Ok((format!("{}.xy", p.t), Some(format!("i32(floor({}.z + 0.5))", p.t)), Some(format!("{}.w", p.t)))),
                (Dim::D2, true) => Ok((format!("{}.xy", p.t), None, Some(format!("{}.z", p.t)))),
                (Dim::Cube, true) => Ok((format!("{}.xyz", p.t), None, Some(format!("{}.w", p.t)))),
                (Dim::D2, false) if pn > 2 => Ok((format!("{}.xy", p.t), None, None)),
                _ => Ok((p.t.clone(), None, None)),
            }
        };
        let join = |parts: Vec<Option<String>>| parts.into_iter().flatten().collect::<Vec<_>>().join(", ");
        let int_tex = smp.kind != Kind::F;
        let v = match name {
            "textureSize" => {
                let lod = arg(1).map_or("0i".to_owned(), |l| l.t.clone());
                let (n, ty) = match smp.dim {
                    Dim::D2 | Dim::Cube => (2, Ty::Vec(2, Kind::I)),
                    _ => (3, Ty::Vec(3, Kind::I)),
                };
                let t2 = if smp.dim == Dim::D2Array { format!("vec3<i32>(vec2<i32>(textureDimensions({t}, {lod})), textureNumLayers({t}))") } else { format!("vec{n}<i32>(textureDimensions({t}, {lod}))") };
                V::new(t2, ty)
            }
            "texelFetch" | "texelFetchOffset" => {
                let (Some(p), Some(lod)) = (arg(1), arg(2)) else { return fail() };
                let p = if name == "texelFetchOffset" {
                    let off = arg(3).map_or_else(String::new, |o| o.t.clone());
                    V::new(format!("({} + {off})", p.t), p.ty.clone())
                } else {
                    p.clone()
                };
                let p = self.hold(p);
                let call = if smp.dim == Dim::D2Array { format!("textureLoad({t}, {0}.xy, {0}.z, {1})", p.t, lod.t) } else { format!("textureLoad({t}, {}, {})", p.t, lod.t) };
                V::new(call, result_ty)
            }
            _ => {
                let Some(p) = arg(1) else { return fail() };
                let proj = name.contains("Proj");
                let (c, layer, dref) = coords(self, p, proj)?;
                let lod_name = name.contains("Lod");
                let grad = name.contains("Grad");
                let offset_name = name.contains("Offset");
                let mut rest = 2;
                let level = if lod_name {
                    rest += 1;
                    Some(arg(2).map_or("0.0".into(), |l| l.t.clone()))
                } else {
                    None
                };
                let grads = if grad {
                    rest += 2;
                    Some((arg(2).map_or_else(String::new, |g| g.t.clone()), arg(3).map_or_else(String::new, |g| g.t.clone())))
                } else {
                    None
                };
                let offset = if offset_name {
                    rest += 1;
                    arg(rest - 1).map(|o| o.t.clone())
                } else {
                    None
                };
                let bias = arg(rest).map(|b| b.t.clone());
                if int_tex {
                    // Integer textures can't be filtered: the nearest texel.
                    let n = if smp.dim == Dim::D2 { 2 } else { 3 };
                    let dims = format!("vec{n}<f32>(textureDimensions({t}))");
                    let call = if let Some(l) = layer {
                        format!("textureLoad({t}, vec2<i32>({c} * vec2<f32>(textureDimensions({t}))), {l}, 0)")
                    } else {
                        format!("textureLoad({t}, vec{n}<i32>({c} * {dims}), 0)")
                    };
                    V::new(call, result_ty)
                } else if let Some(d) = dref {
                    let f = if frag && level.is_none() && grads.is_none() { "textureSampleCompare" } else { "textureSampleCompareLevel" };
                    V::new(format!("{f}({})", join(vec![Some(t), Some(s), Some(c), layer, Some(d), offset])), result_ty)
                } else if let Some((dx, dy)) = grads {
                    V::new(format!("textureSampleGrad({})", join(vec![Some(t), Some(s), Some(c), layer, Some(dx), Some(dy), offset])), result_ty)
                } else if let Some(l) = level {
                    V::new(format!("textureSampleLevel({})", join(vec![Some(t), Some(s), Some(c), layer, Some(l), offset])), result_ty)
                } else if !frag {
                    V::new(format!("textureSampleLevel({})", join(vec![Some(t), Some(s), Some(c), layer, Some("0.0".into()), offset])), result_ty)
                } else if let Some(b) = bias {
                    V::new(format!("textureSampleBias({})", join(vec![Some(t), Some(s), Some(c), layer, Some(b), offset])), result_ty)
                } else {
                    V::new(format!("textureSample({})", join(vec![Some(t), Some(s), Some(c), layer, offset])), result_ty)
                }
            }
        };
        Ok(Some(v))
    }

    // ---- entry points ----------------------------------------------------------

    /// Globals used from `main`, through the functions it calls.
    fn reachable(&self) -> HashSet<String> {
        let mut seen_fns = HashSet::new();
        let mut stack = vec!["gl_main".to_owned(), "gl_entry".to_owned()];
        let mut used = HashSet::new();
        while let Some(f) = stack.pop() {
            if !seen_fns.insert(f.clone()) {
                continue;
            }
            if let Some((g, calls)) = self.uses.get(&f) {
                used.extend(g.iter().cloned());
                stack.extend(calls.iter().cloned());
            }
        }
        used
    }

    #[allow(clippy::too_many_lines)]
    fn entry_point(&mut self) -> Result<(), String> {
        let used = self.reachable();
        let mut s = String::new();
        let globals: Vec<Global> = self.sh.globals.clone();
        match self.stage {
            Stage::Vertex => {
                let mut params = Vec::new();
                let mut copy = String::new();
                for g in globals.iter().filter(|g| g.storage == Storage::Input) {
                    let Some(&loc) = self.link.attribs.get(&g.name) else { continue };
                    if !used.contains(&g.name) {
                        continue;
                    }
                    match &g.ty {
                        Ty::Mat(c, r) => {
                            let cols: Vec<String> = (0..*c).map(|i| format!("gl_a{}_{i}", g.name)).collect();
                            for (i, col) in cols.iter().enumerate() {
                                params.push(format!("@location({}) {col}: vec{r}<f32>", loc + u32::try_from(i).unwrap_or(0)));
                            }
                            let _ = writeln!(copy, "  g_{} = mat{c}x{r}<f32>({});", g.name, cols.join(", "));
                        }
                        ty => {
                            params.push(format!("@location({loc}) gl_a{}: {}", g.name, self.wty(ty)?));
                            let _ = writeln!(copy, "  g_{0} = gl_a{0};", g.name);
                        }
                    }
                }
                if used.contains("gl_VertexID") {
                    params.push("@builtin(vertex_index) gl_vi: u32".into());
                    copy.push_str("  gl_VertexID = i32(gl_vi);\n");
                }
                if used.contains("gl_InstanceID") {
                    params.push("@builtin(instance_index) gl_ii: u32".into());
                    copy.push_str("  gl_InstanceID = i32(gl_ii);\n");
                }
                let mut fields = vec!["  @builtin(position) gl_Position: vec4<f32>,".to_owned()];
                let mut outs = String::new();
                for g in globals.iter().filter(|g| g.storage == Storage::VaryingOut) {
                    let Some(&loc) = self.link.varyings.get(&g.name) else { continue };
                    if !matches!(g.ty, Ty::Scalar(_) | Ty::Vec(..)) {
                        return Err(format!("{}: '{}' : varyings of this type are not supported", g.line, g.name));
                    }
                    let flat = if g.flat || matches!(g.ty.kind(), Some(Kind::I | Kind::U)) { " @interpolate(flat)" } else { "" };
                    fields.push(format!("  @location({loc}){flat} g_{}: {},", g.name, self.wty(&g.ty)?));
                    let _ = writeln!(outs, "  o.g_{0} = g_{0};", g.name);
                }
                let _ = writeln!(s, "struct GlVertexOut {{\n{}\n}}", fields.join("\n"));
                let _ = writeln!(
                    s,
                    "@vertex\nfn gl_entry({}) -> GlVertexOut {{\n{copy}  gl_main();\n  var o: GlVertexOut;\n  let p = gl_Position;\n  // The GL viewport and depth range, and y flipped (texel rows are GL rows).\n  o.gl_Position = vec4<f32>(p.x * glu._vp.x + p.w * glu._vp.z, -(p.y * glu._vp.y + p.w * glu._vp.w), glu._dr.x * p.w + glu._dr.y * (p.z + p.w), p.w);\n{outs}  return o;\n}}",
                    params.join(", ")
                );
            }
            Stage::Fragment => {
                let mut params = vec!["@builtin(position) gl_fc: vec4<f32>".to_owned()];
                let mut copy = String::from("  gl_FragCoord = gl_fc;\n  gl_PointCoord = vec2<f32>(0.5, 0.5);\n");
                if used.contains("gl_FrontFacing") {
                    params.push("@builtin(front_facing) gl_ff: bool".into());
                    copy.push_str("  gl_FrontFacing = gl_ff;\n");
                }
                for g in globals.iter().filter(|g| g.storage == Storage::VaryingIn) {
                    if !used.contains(&g.name) {
                        continue;
                    }
                    let Some(&loc) = self.link.varyings.get(&g.name) else {
                        return Err(format!("0: '{}' : Varying is used in fragment shader, but not declared in vertex shader", g.name));
                    };
                    if !matches!(g.ty, Ty::Scalar(_) | Ty::Vec(..)) {
                        return Err(format!("{}: '{}' : varyings of this type are not supported", g.line, g.name));
                    }
                    let flat = if g.flat || self.link.flat.contains(&g.name) || matches!(g.ty.kind(), Some(Kind::I | Kind::U)) { " @interpolate(flat)" } else { "" };
                    params.push(format!("@location({loc}){flat} gl_v{}: {}", g.name, self.wty(&g.ty)?));
                    let _ = writeln!(copy, "  g_{0} = gl_v{0};", g.name);
                }
                let mut fields = Vec::new();
                let mut outs = String::new();
                if used.contains("gl_FragColor") {
                    fields.push("  @location(0) gl_c0: vec4<f32>,".to_owned());
                    outs.push_str("  o.gl_c0 = gl_FragColor;\n");
                } else if used.contains("gl_FragData") {
                    for i in 0..8 {
                        fields.push(format!("  @location({i}) gl_c{i}: vec4<f32>,"));
                        let _ = writeln!(outs, "  o.gl_c{i} = gl_FragData[{i}];");
                    }
                }
                for g in globals.iter().filter(|g| g.storage == Storage::FragOut) {
                    let loc = self.link.outputs.get(&g.name).copied().or(g.location).unwrap_or(0);
                    match &g.ty {
                        Ty::Array(e, n) => {
                            for i in 0..*n {
                                fields.push(format!("  @location({}) gl_o{}_{i}: {},", loc + i, g.name, self.wty(e)?));
                                let _ = writeln!(outs, "  o.gl_o{0}_{i} = g_{0}[{i}];", g.name);
                            }
                        }
                        ty => {
                            fields.push(format!("  @location({loc}) gl_o{}: {},", g.name, self.wty(ty)?));
                            let _ = writeln!(outs, "  o.gl_o{0} = g_{0};", g.name);
                        }
                    }
                }
                let depth = ["gl_FragDepth", "gl_FragDepthEXT"].into_iter().find(|d| used.contains(*d));
                if let Some(d) = depth {
                    fields.push("  @builtin(frag_depth) gl_depth: f32,".to_owned());
                    let _ = writeln!(outs, "  o.gl_depth = {d};");
                    // Unwritten, the depth is the fragment's own.
                    let _ = writeln!(copy, "  {d} = gl_fc.z;");
                }
                if fields.is_empty() {
                    let _ = writeln!(s, "@fragment\nfn gl_entry({}) {{\n{copy}  gl_main();\n}}", params.join(", "));
                } else {
                    let _ = writeln!(s, "struct GlFragmentOut {{\n{}\n}}", fields.join("\n"));
                    let _ = writeln!(s, "@fragment\nfn gl_entry({}) -> GlFragmentOut {{\n{copy}  gl_main();\n  var o: GlFragmentOut;\n{outs}  return o;\n}}", params.join(", "));
                }
            }
        }
        self.out.push_str(&s);
        Ok(())
    }

    fn finish(&mut self) -> String {
        let mut w = String::from("diagnostic(off, derivative_uniformity);\n");
        // User structs (block structs were written with their blocks).
        for i in 0..self.sh.structs.len() {
            let fields: Vec<String> = self.structs[i].fields.iter().map(|(n, t)| format!("  g_{n}: {},", self.wty(t).unwrap_or_default())).collect();
            let _ = writeln!(w, "struct {} {{\n{}\n}}", self.struct_name(i), fields.join("\n"));
        }
        w.push_str(&self.decls);
        w.push_str(&self.out);
        for h in &self.helpers {
            w.push_str(helper(h));
        }
        w
    }
}

/// `x++;` as WGSL has it for integer scalars, `x += 1.0;` otherwise.
fn inc_stmt(v: &V, op: &str) -> String {
    let one = match v.ty.kind() {
        Some(Kind::I) => "1i",
        Some(Kind::U) => "1u",
        _ => "1.0",
    };
    match v.ty {
        Ty::Scalar(Kind::I | Kind::U) => format!("{}{op};", v.t),
        _ => format!("{} {}= {one};", v.t, &op[..1]),
    }
}

fn paren(t: &str) -> String {
    if simple(t) || (t.starts_with('(') && t.ends_with(')')) { t.to_owned() } else { format!("({t})") }
}

/// Swizzle letters as component indices, or `None` if invalid for an
/// `n`-vector (mixing sets is invalid).
fn swizzle(f: &str, n: u8) -> Option<Vec<usize>> {
    let sets = ["xyzw", "rgba", "stpq"];
    let set = sets.iter().find(|s| f.chars().all(|c| s.contains(c)))?;
    let idx: Vec<usize> = f.chars().map(|c| set.find(c).unwrap_or(9)).collect();
    if idx.is_empty() || idx.len() > 4 || idx.iter().any(|&i| i >= n as usize) {
        return None;
    }
    Some(idx)
}

fn splat_pair(a: &V, b: &V) -> (String, String) {
    match (&a.ty, &b.ty) {
        (Ty::Vec(n, k), Ty::Scalar(_)) => (a.t.clone(), format!("vec{n}<{}>({})", kind_name(*k), b.t)),
        (Ty::Scalar(_), Ty::Vec(n, k)) => (format!("vec{n}<{}>({})", kind_name(*k), a.t), b.t.clone()),
        _ => (a.t.clone(), b.t.clone()),
    }
}

/// WGSL's texture and sampler types for a GLSL sampler.
#[must_use]
pub fn sampler_types(s: Sampler) -> (String, &'static str) {
    if s.shadow {
        let t = match s.dim {
            Dim::Cube => "texture_depth_cube",
            Dim::D2Array => "texture_depth_2d_array",
            _ => "texture_depth_2d",
        };
        return (t.into(), "sampler_comparison");
    }
    let d = match s.dim {
        Dim::D2 => "texture_2d",
        Dim::D3 => "texture_3d",
        Dim::Cube => "texture_cube",
        Dim::D2Array => "texture_2d_array",
    };
    (format!("{d}<{}>", kind_name(s.kind)), "sampler")
}

fn builtin_name(n: &str) -> bool {
    matches!(
        n,
        "radians" | "degrees" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "pow" | "exp" | "log" | "exp2" | "log2" | "sqrt" | "inversesqrt" | "abs" | "sign" | "floor" | "ceil"
            | "fract" | "mod" | "min" | "max" | "clamp" | "mix" | "step" | "smoothstep" | "length" | "distance" | "dot" | "cross" | "normalize" | "faceforward" | "reflect"
            | "refract" | "matrixCompMult" | "lessThan" | "lessThanEqual" | "greaterThan" | "greaterThanEqual" | "equal" | "notEqual" | "any" | "all" | "not" | "texture2D"
            | "textureCube" | "texture"
    )
}

fn float_lit(f: f64) -> String {
    let s = format!("{f:?}");
    if s.contains('.') || s.contains('e') || s.contains("inf") || s.contains("NaN") { s } else { format!("{s}.0") }
}

fn helper(name: &str) -> &'static str {
    match name {
        "inverse2" => "fn gl_inverse2(m: mat2x2<f32>) -> mat2x2<f32> {\n  let d = determinant(m);\n  return mat2x2<f32>(m[1][1], -m[0][1], -m[1][0], m[0][0]) * (1.0 / d);\n}\n",
        "inverse3" => concat!(
            "fn gl_inverse3(m: mat3x3<f32>) -> mat3x3<f32> {\n",
            "  let a = m[0]; let b = m[1]; let c = m[2];\n",
            "  let r0 = cross(b, c); let r1 = cross(c, a); let r2 = cross(a, b);\n",
            "  let d = dot(a, r0);\n",
            "  return transpose(mat3x3<f32>(r0, r1, r2)) * (1.0 / d);\n}\n"
        ),
        _ => concat!(
            "fn gl_inverse4(m: mat4x4<f32>) -> mat4x4<f32> {\n",
            "  let a00 = m[0][0]; let a01 = m[0][1]; let a02 = m[0][2]; let a03 = m[0][3];\n",
            "  let a10 = m[1][0]; let a11 = m[1][1]; let a12 = m[1][2]; let a13 = m[1][3];\n",
            "  let a20 = m[2][0]; let a21 = m[2][1]; let a22 = m[2][2]; let a23 = m[2][3];\n",
            "  let a30 = m[3][0]; let a31 = m[3][1]; let a32 = m[3][2]; let a33 = m[3][3];\n",
            "  let b00 = a00 * a11 - a01 * a10; let b01 = a00 * a12 - a02 * a10; let b02 = a00 * a13 - a03 * a10;\n",
            "  let b03 = a01 * a12 - a02 * a11; let b04 = a01 * a13 - a03 * a11; let b05 = a02 * a13 - a03 * a12;\n",
            "  let b06 = a20 * a31 - a21 * a30; let b07 = a20 * a32 - a22 * a30; let b08 = a20 * a33 - a23 * a30;\n",
            "  let b09 = a21 * a32 - a22 * a31; let b10 = a21 * a33 - a23 * a31; let b11 = a22 * a33 - a23 * a32;\n",
            "  let det = b00 * b11 - b01 * b10 + b02 * b09 + b03 * b08 - b04 * b07 + b05 * b06;\n",
            "  return mat4x4<f32>(\n",
            "    a11 * b11 - a12 * b10 + a13 * b09, a02 * b10 - a01 * b11 - a03 * b09, a31 * b05 - a32 * b04 + a33 * b03, a22 * b04 - a21 * b05 - a23 * b03,\n",
            "    a12 * b08 - a10 * b11 - a13 * b07, a00 * b11 - a02 * b08 + a03 * b07, a32 * b02 - a30 * b05 - a33 * b01, a20 * b05 - a22 * b02 + a23 * b01,\n",
            "    a10 * b10 - a11 * b08 + a13 * b06, a01 * b08 - a00 * b10 - a03 * b06, a30 * b04 - a31 * b02 + a33 * b00, a21 * b02 - a20 * b04 - a23 * b00,\n",
            "    a11 * b07 - a10 * b09 - a12 * b06, a00 * b09 - a01 * b07 + a02 * b06, a31 * b01 - a30 * b03 - a32 * b00, a20 * b03 - a21 * b01 + a22 * b00) * (1.0 / det);\n}\n"
        ),
    }
}
