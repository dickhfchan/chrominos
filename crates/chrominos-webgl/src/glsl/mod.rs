//! GLSL ES 1.00 and 3.00 to WGSL (ADR-0056).
//!
//! [`compile`] preprocesses, parses and type-checks one shader (as
//! `compileShader` does); [`link`] matches a vertex and a fragment shader,
//! assigns attribute and varying locations, sampler and block bindings,
//! and translates both to WGSL, validated with naga. Errors read as
//! ANGLE's info logs (`ERROR: 0:LINE: 'token' : message`).

// The syntax tree's variants and fields are named after the grammar.
#[allow(missing_docs)]
pub mod emit;
#[allow(missing_docs)]
pub mod parse;
#[allow(missing_docs)]
pub mod pre;

pub use parse::{Dim, Kind, Sampler, Shader, Stage, StructDef, Ty};

use emit::{Link, std140_layout, storage_layout};
use parse::Storage;
use std::collections::{HashMap, HashSet};

/// Extension macros defined in WebGL 1 shaders (WebGL 1 §6.x: defined
/// when the implementation supports them).
const WEBGL1_MACROS: [&str; 4] = ["GL_OES_standard_derivatives", "GL_EXT_shader_texture_lod", "GL_EXT_frag_depth", "GL_EXT_draw_buffers"];

/// Compiles one shader; `Err` holds the info log.
pub fn compile(src: &str, stage: Stage, webgl2: bool) -> Result<Shader, String> {
    let run = || -> Result<Shader, String> {
        let p = pre::preprocess(src, if webgl2 { &[] } else { &WEBGL1_MACROS })?;
        if p.version == 300 && !webgl2 {
            return Err("1: '' : version number not supported".into());
        }
        let sh = parse::parse(p.tokens, stage, p.version, p.extensions)?;
        let link = provisional_link(&sh);
        let t = emit::translate(&sh, &link)?;
        validate(&t.wgsl).map_err(|e| format!("0: '' : internal error translating the shader: {e}"))?;
        Ok(sh)
    };
    run().map_err(|e| format!("ERROR: 0:{e}\n"))
}

/// A link made from one shader alone, to type-check it.
fn provisional_link(sh: &Shader) -> Link {
    let mut link = Link::default();
    let mut next = 0;
    for g in &sh.globals {
        match g.storage {
            Storage::Input => {
                link.attribs.insert(g.name.clone(), next);
                next += match g.ty {
                    Ty::Mat(c, _) => u32::from(c),
                    _ => 1,
                };
            }
            Storage::VaryingOut | Storage::VaryingIn => {
                let n = u32::try_from(link.varyings.len()).unwrap_or(0);
                link.varyings.insert(g.name.clone(), n);
            }
            Storage::Uniform if matches!(g.ty, Ty::Sampler(_)) => {
                let n = u32::try_from(link.samplers.len()).unwrap_or(0);
                link.samplers.insert(g.name.clone(), n);
            }
            _ => {}
        }
    }
    for (i, b) in sh.blocks.iter().enumerate() {
        link.blocks.insert(b.name.clone(), u32::try_from(i).unwrap_or(0));
    }
    link
}

/// Validates WGSL with naga, as wgpu will.
pub fn validate(wgsl: &str) -> Result<(), String> {
    use wgpu::naga;
    let module = naga::front::wgsl::parse_str(wgsl).map_err(|e| e.emit_to_string(wgsl))?;
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).map_err(|e| e.emit_to_string(wgsl))?;
    Ok(())
}

/// An active attribute.
#[derive(Clone, Debug)]
pub struct Attrib {
    /// Its name in the shader.
    pub name: String,
    /// Its type.
    pub ty: Ty,
    /// Its (first) location.
    pub location: u32,
}

/// Where one uniform's values live in a stage's storage buffer.
#[derive(Clone, Copy, Debug)]
pub struct Slot {
    /// The byte offset of element 0.
    pub offset: u32,
    /// The byte distance between elements.
    pub stride: u32,
}

/// An active uniform as `getActiveUniform` lists it: a basic type or an
/// array of one (`name` ends in `[0]` for arrays).
#[derive(Clone, Debug)]
pub struct Uniform {
    /// The name `getActiveUniform` reports.
    pub name: String,
    /// The name without `[0]`.
    pub base: String,
    /// The element type.
    pub ty: Ty,
    /// The array length (1 for a non-array).
    pub count: u32,
    /// Where the vertex stage keeps it, if the vertex stage uses it.
    pub vs: Option<Slot>,
    /// Where the fragment stage keeps it, if the fragment stage uses it.
    pub fs: Option<Slot>,
    /// A sampler's binding slot.
    pub sampler: Option<u32>,
    /// For a member of a uniform block: the block's index and the
    /// member's std140 offset and array stride.
    pub block: Option<(u32, u32, u32)>,
}

/// A sampler uniform's binding.
#[derive(Clone, Debug)]
pub struct SamplerBinding {
    /// The uniform's name.
    pub name: String,
    /// Its slot: texture at binding `2 * slot`, sampler at `2 * slot + 1`.
    pub slot: u32,
    /// The sampler type.
    pub sampler: Sampler,
}

/// A block's binding, members and the structs they use.
type BlockMembers = (u32, Vec<(String, Ty)>, Vec<StructDef>);

/// A uniform block.
#[derive(Clone, Debug)]
pub struct BlockInfo {
    /// The block's name.
    pub name: String,
    /// Its binding in group 2 (also its index).
    pub binding: u32,
    /// Its std140 data size in bytes (the end of its last member).
    pub size: u32,
    /// Whether the vertex shader declares it.
    pub vs: bool,
    /// Whether the fragment shader declares it.
    pub fs: bool,
}

/// A linked program.
#[derive(Clone, Debug)]
pub struct Program {
    /// The vertex stage's WGSL (entry point `gl_entry`).
    pub vs_wgsl: String,
    /// The fragment stage's WGSL (entry point `gl_entry`).
    pub fs_wgsl: String,
    /// Active attributes.
    pub attribs: Vec<Attrib>,
    /// Active uniforms, block members included.
    pub uniforms: Vec<Uniform>,
    /// Sampler bindings.
    pub samplers: Vec<SamplerBinding>,
    /// Uniform blocks.
    pub blocks: Vec<BlockInfo>,
    /// The sizes of the stages' uniform buffers.
    pub vs_size: u32,
    pub fs_size: u32,
    /// Fragment outputs: location and scalar kind.
    pub outputs: Vec<(u32, Kind)>,
    /// ES 3.00 outputs by name, for `getFragDataLocation`.
    pub output_names: Vec<(String, u32)>,
}

/// Links two compiled shaders. `bound` holds `bindAttribLocation`s.
/// `Err` holds the info log.
pub fn link(vs: &Shader, fs: &Shader, bound: &HashMap<String, u32>, max_attribs: u32) -> Result<Program, String> {
    link_inner(vs, fs, bound, max_attribs).map_err(|e| if e.starts_with("ERROR") { e } else { format!("ERROR: {e}\n") })
}

#[allow(clippy::too_many_lines)]
fn link_inner(vs: &Shader, fs: &Shader, bound: &HashMap<String, u32>, max_attribs: u32) -> Result<Program, String> {
    if vs.version != fs.version {
        return Err("Version mismatch between the vertex and fragment shaders".into());
    }
    let vs_used = emit::translate(vs, &provisional_link(vs)).map_err(|e| format!("0:{e}"))?.used;
    let fs_used = emit::translate(fs, &provisional_link(fs)).map_err(|e| format!("0:{e}"))?.used;
    let mut link = Link::default();
    // Attributes: explicit locations, then bound ones, then the lowest
    // free locations in declaration order.
    let mut taken: HashSet<u32> = HashSet::new();
    let mut attribs = Vec::new();
    let mut pending = Vec::new();
    for g in vs.globals.iter().filter(|g| g.storage == Storage::Input && vs_used.contains(&g.name)) {
        let slots = match g.ty {
            Ty::Mat(c, _) => u32::from(c),
            _ => 1,
        };
        match g.location.or_else(|| bound.get(&g.name).copied()) {
            Some(loc) => {
                if loc + slots > max_attribs {
                    return Err(format!("Attribute '{}' location exceeds the maximum", g.name));
                }
                for s in loc..loc + slots {
                    if !taken.insert(s) {
                        return Err(format!("Attribute '{}' aliases another attribute's location", g.name));
                    }
                }
                link.attribs.insert(g.name.clone(), loc);
                attribs.push(Attrib { name: g.name.clone(), ty: g.ty.clone(), location: loc });
            }
            None => pending.push((g, slots)),
        }
    }
    for (g, slots) in pending {
        let Some(loc) = (0..max_attribs).find(|&l| (l..l + slots).all(|s| s < max_attribs && !taken.contains(&s))) else {
            return Err("Too many attributes".into());
        };
        for s in loc..loc + slots {
            taken.insert(s);
        }
        link.attribs.insert(g.name.clone(), loc);
        attribs.push(Attrib { name: g.name.clone(), ty: g.ty.clone(), location: loc });
    }
    // Varyings, matched by name and type.
    for g in vs.globals.iter().filter(|g| g.storage == Storage::VaryingOut) {
        let n = u32::try_from(link.varyings.len()).unwrap_or(0);
        link.varyings.insert(g.name.clone(), n);
        if g.flat {
            link.flat.insert(g.name.clone());
        }
    }
    for g in fs.globals.iter().filter(|g| g.storage == Storage::VaryingIn) {
        match vs.globals.iter().find(|v| v.storage == Storage::VaryingOut && v.name == g.name) {
            Some(v) if v.ty != g.ty => return Err(format!("Types of varying '{}' differ between the vertex and fragment shaders", g.name)),
            None if fs_used.contains(&g.name) => return Err(format!("Varying '{}' is used in the fragment shader, but not declared in the vertex shader", g.name)),
            _ => {}
        }
    }
    if link.varyings.len() > 15 {
        return Err("Too many varyings".into());
    }
    // Uniforms of both stages: same name, same type.
    let mut decl: Vec<(String, Ty, &[StructDef])> = Vec::new();
    for sh in [vs, fs] {
        for g in sh.globals.iter().filter(|g| g.storage == Storage::Uniform) {
            if let Some((_, t, structs)) = decl.iter().find(|(n, _, _)| n == &g.name) {
                if !same_type(t, structs, &g.ty, &sh.structs) {
                    return Err(format!("Types of uniform '{}' differ between the vertex and fragment shaders", g.name));
                }
                continue;
            }
            decl.push((g.name.clone(), g.ty.clone(), &sh.structs));
        }
    }
    let mut samplers = Vec::new();
    for (name, ty, _) in &decl {
        if let Ty::Sampler(s) = ty {
            let slot = u32::try_from(samplers.len()).unwrap_or(0);
            link.samplers.insert(name.clone(), slot);
            samplers.push(SamplerBinding { name: name.clone(), slot, sampler: *s });
        }
    }
    if samplers.len() > 16 {
        return Err("Too many samplers".into());
    }
    // Blocks, by name.
    let mut blocks: Vec<BlockInfo> = Vec::new();
    let mut block_members: Vec<BlockMembers> = Vec::new();
    for (stage, sh) in [(0, vs), (1, fs)] {
        for b in &sh.blocks {
            if let Some(info) = blocks.iter_mut().find(|i| i.name == b.name) {
                if stage == 0 { info.vs = true } else { info.fs = true }
                continue;
            }
            let binding = u32::try_from(blocks.len()).unwrap_or(0);
            link.blocks.insert(b.name.clone(), binding);
            let mut structs = sh.structs.clone();
            structs.push(StructDef { name: String::new(), fields: b.members.clone() });
            // The data size ends at the last member, not rounded up to the
            // block's alignment (UNIFORM_BLOCK_DATA_SIZE as ANGLE gives it).
            let size = b.members.iter().fold(0u32, |off, (_, t)| {
                let (a, s) = std140_layout(t, &structs);
                off.next_multiple_of(a) + s
            });
            blocks.push(BlockInfo { name: b.name.clone(), binding, size, vs: stage == 0, fs: stage == 1 });
            block_members.push((binding, b.members.clone(), structs));
        }
    }
    // Fragment outputs.
    let mut outputs = Vec::new();
    let mut output_names = Vec::new();
    if fs.version == 300 {
        let outs: Vec<_> = fs.globals.iter().filter(|g| g.storage == Storage::FragOut).collect();
        if outs.len() > 1 && outs.iter().any(|g| g.location.is_none()) {
            return Err("Must use 'location' layout qualifier on all fragment shader outputs when there is more than one".into());
        }
        for g in outs {
            let loc = g.location.unwrap_or(0);
            link.outputs.insert(g.name.clone(), loc);
            output_names.push((g.name.clone(), loc));
            match &g.ty {
                Ty::Array(e, n) => {
                    for i in 0..*n {
                        outputs.push((loc + i, e.kind().unwrap_or(Kind::F)));
                    }
                }
                t => outputs.push((loc, t.kind().unwrap_or(Kind::F))),
            }
        }
    } else if fs_used.contains("gl_FragData") {
        outputs.extend((0..8).map(|i| (i, Kind::F)));
    } else if fs_used.contains("gl_FragColor") {
        outputs.push((0, Kind::F));
    }
    let vt = emit::translate(vs, &link).map_err(|e| format!("0:{e}"))?;
    let ft = emit::translate(fs, &link).map_err(|e| format!("0:{e}"))?;
    validate(&vt.wgsl).map_err(|e| format!("internal error translating the vertex shader: {e}"))?;
    validate(&ft.wgsl).map_err(|e| format!("internal error translating the fragment shader: {e}"))?;
    // Reflection: each stage's storage layout after the viewport words.
    let layout_of = |sh: &Shader| -> (HashMap<String, (u32, Ty)>, u32) {
        let mut off = 32u32;
        let mut align = 16u32;
        let mut map = HashMap::new();
        for g in sh.globals.iter().filter(|g| g.storage == Storage::Uniform && !matches!(g.ty, Ty::Sampler(_))) {
            let (a, s) = storage_layout(&g.ty, &sh.structs);
            off = off.next_multiple_of(a);
            map.insert(g.name.clone(), (off, g.ty.clone()));
            off += s;
            align = align.max(a);
        }
        (map, off.next_multiple_of(align))
    };
    let (vs_map, vs_size) = layout_of(vs);
    let (fs_map, fs_size) = layout_of(fs);
    let mut uniforms = Vec::new();
    for (name, ty, structs) in &decl {
        let active = vs_used.contains(name) || fs_used.contains(name);
        if !active {
            continue;
        }
        if let Ty::Sampler(_) = ty {
            uniforms.push(Uniform { name: name.clone(), base: name.clone(), ty: ty.clone(), count: 1, vs: None, fs: None, sampler: link.samplers.get(name).copied(), block: None });
            continue;
        }
        let vso = vs_map.get(name).filter(|_| vs_used.contains(name)).map(|(o, _)| *o);
        let fso = fs_map.get(name).filter(|_| fs_used.contains(name)).map(|(o, _)| *o);
        leaves(name, ty, structs, vso, fso, &mut uniforms);
    }
    // Block members are listed too, without locations.
    for (binding, members, structs) in &block_members {
        let mut off = 0u32;
        for (name, ty) in members {
            let (a, s) = std140_layout(ty, structs);
            off = off.next_multiple_of(a);
            let (base_ty, count, stride) = match ty {
                Ty::Array(e, n) => ((**e).clone(), *n, std140_layout(e, structs).1.next_multiple_of(16)),
                t => (t.clone(), 1, 0),
            };
            let shown = if count > 1 || matches!(ty, Ty::Array(..)) { format!("{name}[0]") } else { name.clone() };
            let block_name = &blocks[*binding as usize].name;
            let full = vs.blocks.iter().chain(&fs.blocks).find(|b| &b.name == block_name).and_then(|b| b.instance.as_ref()).map_or(shown.clone(), |_| format!("{block_name}.{shown}"));
            uniforms.push(Uniform { name: full.clone(), base: full.trim_end_matches("[0]").to_owned(), ty: base_ty, count, vs: None, fs: None, sampler: None, block: Some((*binding, off, stride)) });
            off += s;
        }
    }
    Ok(Program { vs_wgsl: vt.wgsl, fs_wgsl: ft.wgsl, attribs, uniforms, samplers, blocks, vs_size, fs_size, outputs, output_names })
}

/// Whether two types (each with its shader's structs) are the same.
fn same_type(a: &Ty, sa: &[StructDef], b: &Ty, sb: &[StructDef]) -> bool {
    match (a, b) {
        (Ty::Struct(i), Ty::Struct(j)) => {
            let (x, y) = (&sa[*i], &sb[*j]);
            x.name == y.name && x.fields.len() == y.fields.len() && x.fields.iter().zip(&y.fields).all(|((n1, t1), (n2, t2))| n1 == n2 && same_type(t1, sa, t2, sb))
        }
        (Ty::Array(e1, n1), Ty::Array(e2, n2)) => n1 == n2 && same_type(e1, sa, e2, sb),
        _ => a == b,
    }
}

/// Flattens a uniform into the entries `getActiveUniform` lists.
fn leaves(name: &str, ty: &Ty, structs: &[StructDef], vs: Option<u32>, fs: Option<u32>, out: &mut Vec<Uniform>) {
    match ty {
        Ty::Struct(i) => {
            let mut off = 0u32;
            for (f, ft) in &structs[*i].fields {
                let (a, s) = storage_layout(ft, structs);
                off = off.next_multiple_of(a);
                leaves(&format!("{name}.{f}"), ft, structs, vs.map(|o| o + off), fs.map(|o| o + off), out);
                off += s;
            }
        }
        Ty::Array(e, n) if matches!(**e, Ty::Struct(_)) => {
            let (a, s) = storage_layout(e, structs);
            let stride = s.next_multiple_of(a);
            for k in 0..*n {
                leaves(&format!("{name}[{k}]"), e, structs, vs.map(|o| o + k * stride), fs.map(|o| o + k * stride), out);
            }
        }
        Ty::Array(e, n) => {
            let (a, s) = storage_layout(e, structs);
            let stride = s.next_multiple_of(a);
            out.push(Uniform {
                name: format!("{name}[0]"),
                base: name.to_owned(),
                ty: (**e).clone(),
                count: *n,
                vs: vs.map(|offset| Slot { offset, stride }),
                fs: fs.map(|offset| Slot { offset, stride }),
                sampler: None,
                block: None,
            });
        }
        t => {
            let (_, s) = storage_layout(t, structs);
            out.push(Uniform { name: name.to_owned(), base: name.to_owned(), ty: t.clone(), count: 1, vs: vs.map(|offset| Slot { offset, stride: s }), fs: fs.map(|offset| Slot { offset, stride: s }), sampler: None, block: None });
        }
    }
}

#[cfg(test)]
mod tests;
