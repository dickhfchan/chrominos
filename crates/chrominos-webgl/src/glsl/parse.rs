//! The GLSL ES 1.00/3.00 parser: tokens to an untyped syntax tree.

use super::pre::{T, Tok};
use std::collections::HashMap;

/// A scalar kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    F,
    I,
    U,
    B,
}

/// A sampler's dimensionality.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dim {
    D2,
    D3,
    Cube,
    D2Array,
}

/// A sampler type: `sampler2D`, `isampler3D`, `sampler2DShadow`, ….
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Sampler {
    pub dim: Dim,
    /// The sampled kind (`F`, `I` or `U`).
    pub kind: Kind,
    pub shadow: bool,
}

/// A type.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Void,
    Scalar(Kind),
    /// `Vec(n, kind)`, n in 2..=4.
    Vec(u8, Kind),
    /// `Mat(columns, rows)`.
    Mat(u8, u8),
    Sampler(Sampler),
    /// An index into [`Shader::structs`].
    Struct(usize),
    /// An array with its length (0 while unsized, before its initializer).
    Array(Box<Ty>, u32),
}

impl Ty {
    pub const FLOAT: Ty = Ty::Scalar(Kind::F);
    pub const INT: Ty = Ty::Scalar(Kind::I);
    pub const BOOL: Ty = Ty::Scalar(Kind::B);

    /// The number of scalar components of a scalar, vector or matrix.
    #[must_use]
    pub fn components(&self) -> u32 {
        match self {
            Ty::Scalar(_) => 1,
            Ty::Vec(n, _) => u32::from(*n),
            Ty::Mat(c, r) => u32::from(*c) * u32::from(*r),
            _ => 0,
        }
    }

    /// The scalar kind of a scalar, vector or matrix.
    #[must_use]
    pub fn kind(&self) -> Option<Kind> {
        match self {
            Ty::Scalar(k) | Ty::Vec(_, k) => Some(*k),
            Ty::Mat(..) => Some(Kind::F),
            _ => None,
        }
    }

    /// Whether the type is a scalar, vector or matrix.
    #[must_use]
    pub fn is_numeric(&self) -> bool {
        matches!(self, Ty::Scalar(_) | Ty::Vec(..) | Ty::Mat(..))
    }

    /// Whether the type contains a sampler.
    #[must_use]
    pub fn has_sampler(&self, structs: &[StructDef]) -> bool {
        match self {
            Ty::Sampler(_) => true,
            Ty::Array(e, _) => e.has_sampler(structs),
            Ty::Struct(i) => structs[*i].fields.iter().any(|(_, t)| t.has_sampler(structs)),
            _ => false,
        }
    }
}

/// A `struct` definition.
#[derive(Clone, Debug)]
pub struct StructDef {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
}

/// An expression.
#[derive(Clone, Debug)]
pub enum Expr {
    Int(i64),
    Uint(u64),
    Float(f64),
    Bool(bool),
    Ident(String),
    /// A function call or a constructor named by a type keyword or struct.
    Call(String, Vec<Expr>),
    /// `T[n](…)`.
    ArrayCtor(Ty, Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    /// A struct member or a swizzle.
    Field(Box<Expr>, String),
    /// `.length()`.
    Length(Box<Expr>),
    Unary(&'static str, Box<Expr>),
    /// `++`/`--` (the operator) before (`true`) or after the operand.
    Inc(&'static str, bool, Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    /// An assignment operator (`=`, `+=`, …).
    Assign(&'static str, Box<Expr>, Box<Expr>),
    Comma(Box<Expr>, Box<Expr>),
}

/// A variable declarator.
#[derive(Clone, Debug)]
pub struct VarDecl {
    pub name: String,
    pub ty: Ty,
    pub init: Option<Expr>,
    pub is_const: bool,
}

/// A statement with its line.
#[derive(Clone, Debug)]
pub struct Stmt {
    pub line: u32,
    pub kind: S,
}

/// Statement kinds.
#[derive(Clone, Debug)]
pub enum S {
    Decl(Vec<VarDecl>),
    Expr(Expr),
    Block(Vec<Stmt>),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    For(Option<Box<Stmt>>, Option<Expr>, Option<Expr>, Box<Stmt>),
    While(Expr, Box<Stmt>),
    DoWhile(Box<Stmt>, Expr),
    /// The selector and its cases: labels (`None`: `default`) and bodies.
    Switch(Expr, Vec<(Option<Expr>, Vec<Stmt>)>),
    Break,
    Continue,
    Return(Option<Expr>),
    Discard,
    Empty,
}

/// What a global variable is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Storage {
    Private,
    Const,
    /// A vertex input (`attribute`, `in` in a vertex shader).
    Input,
    /// A varying the vertex shader writes (`varying`, `out`).
    VaryingOut,
    /// A varying the fragment shader reads (`varying`, `in`).
    VaryingIn,
    Uniform,
    /// A fragment shader `out`.
    FragOut,
}

/// A global variable.
#[derive(Clone, Debug)]
pub struct Global {
    pub name: String,
    pub ty: Ty,
    pub storage: Storage,
    pub init: Option<Expr>,
    pub location: Option<u32>,
    pub flat: bool,
    pub line: u32,
}

/// A uniform block (ES 3.00 §4.3.7).
#[derive(Clone, Debug)]
pub struct Block {
    pub name: String,
    pub instance: Option<String>,
    pub members: Vec<(String, Ty)>,
    /// Whether `layout(row_major)` applies to its matrices.
    pub row_major: bool,
}

/// A parameter qualifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamQual {
    In,
    Out,
    InOut,
}

/// A function definition or prototype.
#[derive(Clone, Debug)]
pub struct Function {
    pub name: String,
    pub ret: Ty,
    pub params: Vec<(String, Ty, ParamQual)>,
    pub body: Option<Vec<Stmt>>,
    pub line: u32,
}

/// The stage a shader is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Vertex,
    Fragment,
}

/// A parsed shader.
#[derive(Clone, Debug)]
pub struct Shader {
    pub stage: Stage,
    pub version: u32,
    pub structs: Vec<StructDef>,
    pub globals: Vec<Global>,
    pub blocks: Vec<Block>,
    pub functions: Vec<Function>,
    pub extensions: Vec<(String, String)>,
}

/// Parses preprocessed tokens.
pub fn parse(tokens: Vec<Tok>, stage: Stage, version: u32, extensions: Vec<(String, String)>) -> Result<Shader, String> {
    let mut p = Parser { t: tokens, i: 0, stage, es3: version == 300, sh: Shader { stage, version, structs: Vec::new(), globals: Vec::new(), blocks: Vec::new(), functions: Vec::new(), extensions }, consts: HashMap::new(), struct_names: HashMap::new() };
    while p.i < p.t.len() {
        p.external()?;
    }
    Ok(p.sh)
}

struct Parser {
    t: Vec<Tok>,
    i: usize,
    stage: Stage,
    es3: bool,
    sh: Shader,
    /// Integer constants, for array sizes.
    consts: HashMap<String, i64>,
    struct_names: HashMap<String, usize>,
}

#[derive(Default)]
struct Quals {
    is_const: bool,
    attribute: bool,
    varying: bool,
    uniform: bool,
    input: bool,
    output: bool,
    flat: bool,
    location: Option<u32>,
    row_major: bool,
    any: bool,
}

impl Parser {
    fn line(&self) -> u32 {
        self.t.get(self.i).or(self.t.last()).map_or(0, |t| t.line)
    }

    fn err<X>(&self, msg: impl AsRef<str>) -> Result<X, String> {
        let near = match self.t.get(self.i).map(|t| &t.kind) {
            Some(T::Ident(s)) => s.clone(),
            Some(T::Punct(p)) => (*p).to_owned(),
            Some(T::Int(v, _)) => v.to_string(),
            Some(T::Float(f)) => f.to_string(),
            None => String::new(),
        };
        Err(format!("{}: '{near}' : {}", self.line(), msg.as_ref()))
    }

    fn peek(&self) -> Option<&T> {
        self.t.get(self.i).map(|t| &t.kind)
    }

    fn peek_at(&self, k: usize) -> Option<&T> {
        self.t.get(self.i + k).map(|t| &t.kind)
    }

    fn is(&self, p: &str) -> bool {
        matches!(self.peek(), Some(T::Punct(x)) if *x == p)
    }

    fn is_word(&self, w: &str) -> bool {
        matches!(self.peek(), Some(T::Ident(x)) if x == w)
    }

    fn eat(&mut self, p: &str) -> bool {
        if self.is(p) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, p: &str) -> Result<(), String> {
        if self.eat(p) { Ok(()) } else { self.err(format!("syntax error: '{p}' expected")) }
    }

    fn ident(&mut self) -> Result<String, String> {
        match self.peek() {
            Some(T::Ident(s)) if !is_keyword(s) => {
                let s = s.clone();
                self.i += 1;
                if s.starts_with("gl_") {
                    return Err(format!("{}: '{s}' : identifiers starting with \"gl_\" are reserved", self.line()));
                }
                if s.contains("__") {
                    return Err(format!("{}: '{s}' : identifiers containing two consecutive underscores (__) are reserved as possible future keywords", self.line()));
                }
                Ok(s)
            }
            _ => self.err("syntax error"),
        }
    }

    /// A basic type keyword or struct name at the cursor.
    fn type_at(&self, k: usize) -> Option<Ty> {
        let Some(T::Ident(w)) = self.peek_at(k) else { return None };
        if let Some(&i) = self.struct_names.get(w) {
            return Some(Ty::Struct(i));
        }
        basic_type(w, self.es3)
    }

    fn qualifiers(&mut self) -> Result<Quals, String> {
        let mut q = Quals::default();
        while let Some(T::Ident(w)) = self.peek() {
            match w.as_str() {
                "const" => q.is_const = true,
                "attribute" => q.attribute = true,
                "varying" => q.varying = true,
                "uniform" => q.uniform = true,
                "in" => q.input = true,
                "out" => q.output = true,
                "flat" => q.flat = true,
                "smooth" | "centroid" | "invariant" | "highp" | "mediump" | "lowp" => {}
                "layout" => {
                    self.i += 1;
                    self.expect("(")?;
                    loop {
                        let name = match self.peek() {
                            Some(T::Ident(s)) => s.clone(),
                            _ => return self.err("syntax error in layout qualifier"),
                        };
                        self.i += 1;
                        if self.eat("=") {
                            let v = match self.peek() {
                                Some(T::Int(v, _)) => *v,
                                _ => return self.err("syntax error in layout qualifier"),
                            };
                            self.i += 1;
                            if name == "location" {
                                q.location = u32::try_from(v).ok();
                            }
                        } else if name == "row_major" {
                            q.row_major = true;
                        }
                        if !self.eat(",") {
                            break;
                        }
                    }
                    self.expect(")")?;
                    q.any = true;
                    continue;
                }
                _ => break,
            }
            q.any = true;
            self.i += 1;
        }
        Ok(q)
    }

    /// A type specifier, possibly an array (`float[3]`) or a struct
    /// definition.
    fn type_spec(&mut self) -> Result<Ty, String> {
        if self.is_word("struct") {
            return self.struct_def();
        }
        let Some(ty) = self.type_at(0) else { return self.err("syntax error: type expected") };
        self.i += 1;
        if self.is("[") {
            return self.array_suffix(ty);
        }
        Ok(ty)
    }

    fn array_suffix(&mut self, ty: Ty) -> Result<Ty, String> {
        self.expect("[")?;
        if self.eat("]") {
            return Ok(Ty::Array(Box::new(ty), 0));
        }
        let e = self.expr()?;
        self.expect("]")?;
        let Some(n) = self.const_int(&e) else { return self.err("array size must be a constant integer expression") };
        if n <= 0 {
            return self.err("array size must be greater than zero");
        }
        Ok(Ty::Array(Box::new(ty), u32::try_from(n).unwrap_or(0)))
    }

    fn const_int(&self, e: &Expr) -> Option<i64> {
        Some(match e {
            Expr::Int(v) => *v,
            Expr::Uint(v) => i64::try_from(*v).ok()?,
            Expr::Ident(n) => *self.consts.get(n)?,
            Expr::Unary("-", a) => -self.const_int(a)?,
            Expr::Unary("+", a) => self.const_int(a)?,
            Expr::Binary(op, a, b) => {
                let (a, b) = (self.const_int(a)?, self.const_int(b)?);
                match *op {
                    "+" => a + b,
                    "-" => a - b,
                    "*" => a * b,
                    "/" if b != 0 => a / b,
                    "%" if b != 0 => a % b,
                    "<<" => a << b,
                    ">>" => a >> b,
                    _ => return None,
                }
            }
            Expr::Call(f, args) if (f == "int" || f == "uint") && args.len() == 1 => self.const_int(&args[0])?,
            _ => return None,
        })
    }

    fn struct_def(&mut self) -> Result<Ty, String> {
        self.i += 1; // struct
        let name = if let Some(T::Ident(_)) = self.peek() { self.ident()? } else { String::new() };
        self.expect("{")?;
        let mut fields = Vec::new();
        while !self.eat("}") {
            let _ = self.qualifiers()?;
            let base = self.type_spec()?;
            loop {
                let fname = self.ident()?;
                let ty = if self.is("[") { self.array_suffix(base.clone())? } else { base.clone() };
                if fields.iter().any(|(n, _)| n == &fname) {
                    return self.err(format!("'{fname}' : duplicate field name in structure"));
                }
                fields.push((fname, ty));
                if !self.eat(",") {
                    break;
                }
            }
            self.expect(";")?;
        }
        if fields.is_empty() {
            return self.err("structure must have at least one member");
        }
        let idx = self.sh.structs.len();
        self.sh.structs.push(StructDef { name: name.clone(), fields });
        if !name.is_empty() {
            self.struct_names.insert(name, idx);
        }
        Ok(Ty::Struct(idx))
    }

    /// A top-level declaration or function.
    fn external(&mut self) -> Result<(), String> {
        let line = self.line();
        if self.eat(";") {
            return Ok(());
        }
        if self.is_word("precision") {
            while !self.eat(";") {
                if self.i >= self.t.len() {
                    return self.err("syntax error");
                }
                self.i += 1;
            }
            return Ok(());
        }
        // `invariant gl_Position;`
        if self.is_word("invariant") && matches!(self.peek_at(1), Some(T::Ident(s)) if s.starts_with("gl_")) {
            self.i += 2;
            return self.expect(";");
        }
        let q = self.qualifiers()?;
        // A uniform block: `uniform Name { … } [instance];`
        if q.uniform && matches!(self.peek(), Some(T::Ident(_))) && self.type_at(0).is_none() && self.peek_at(1) == Some(&T::Punct("{")) {
            let name = self.ident()?;
            self.expect("{")?;
            let mut members = Vec::new();
            while !self.eat("}") {
                let mq = self.qualifiers()?;
                let base = self.type_spec()?;
                loop {
                    let mname = self.ident()?;
                    let ty = if self.is("[") { self.array_suffix(base.clone())? } else { base.clone() };
                    let _ = mq.row_major;
                    members.push((mname, ty));
                    if !self.eat(",") {
                        break;
                    }
                }
                self.expect(";")?;
            }
            let instance = if let Some(T::Ident(_)) = self.peek() { Some(self.ident()?) } else { None };
            if self.is("[") {
                return self.err("arrays of uniform blocks are not supported");
            }
            self.expect(";")?;
            self.sh.blocks.push(Block { name, instance, members, row_major: q.row_major });
            return Ok(());
        }
        // `layout(location = 0) out;` and other bare qualifiers.
        if q.any && self.eat(";") {
            return Ok(());
        }
        let ty = self.type_spec()?;
        if self.eat(";") {
            return Ok(()); // a struct definition alone
        }
        let name = self.ident()?;
        if self.is("(") {
            if q.any {
                return self.err("no qualifiers allowed for function return");
            }
            return self.function(ty, name, line);
        }
        let storage = if q.is_const {
            Storage::Const
        } else if q.uniform {
            Storage::Uniform
        } else if q.attribute || (q.input && self.stage == Stage::Vertex) {
            if self.stage != Stage::Vertex {
                return self.err("cannot use attribute in a fragment shader");
            }
            Storage::Input
        } else if q.varying {
            if self.stage == Stage::Vertex { Storage::VaryingOut } else { Storage::VaryingIn }
        } else if q.input {
            Storage::VaryingIn
        } else if q.output {
            if self.stage == Stage::Vertex { Storage::VaryingOut } else { Storage::FragOut }
        } else {
            Storage::Private
        };
        let mut name = name;
        loop {
            let mut ty = if self.is("[") { self.array_suffix(ty.clone())? } else { ty.clone() };
            let init = if self.eat("=") { Some(self.assignment()?) } else { None };
            if let (Ty::Array(e, 0), Some(Expr::ArrayCtor(_, args) | Expr::Call(_, args))) = (&ty, &init) {
                ty = Ty::Array(e.clone(), u32::try_from(args.len()).unwrap_or(0));
            }
            if storage == Storage::Const {
                if init.is_none() {
                    return self.err(format!("'{name}' : variables with qualifier 'const' must be initialized"));
                }
                if let Some(v) = init.as_ref().and_then(|e| self.const_int(e)) {
                    self.consts.insert(name.clone(), v);
                }
            }
            self.sh.globals.push(Global { name: name.clone(), ty, storage, init, location: q.location, flat: q.flat, line });
            if !self.eat(",") {
                break;
            }
            name = self.ident()?;
        }
        self.expect(";")
    }

    fn function(&mut self, ret: Ty, name: String, line: u32) -> Result<(), String> {
        self.expect("(")?;
        let mut params = Vec::new();
        if self.is_word("void") && self.peek_at(1) == Some(&T::Punct(")")) {
            self.i += 1;
        }
        while !self.eat(")") {
            let mut qual = ParamQual::In;
            loop {
                match self.peek() {
                    Some(T::Ident(w)) if w == "in" => qual = ParamQual::In,
                    Some(T::Ident(w)) if w == "out" => qual = ParamQual::Out,
                    Some(T::Ident(w)) if w == "inout" => qual = ParamQual::InOut,
                    Some(T::Ident(w)) if matches!(w.as_str(), "const" | "highp" | "mediump" | "lowp") => {}
                    _ => break,
                }
                self.i += 1;
            }
            let mut ty = self.type_spec()?;
            let pname = if let Some(T::Ident(_)) = self.peek() { self.ident()? } else { String::new() };
            if self.is("[") {
                ty = self.array_suffix(ty)?;
            }
            params.push((pname, ty, qual));
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
        }
        let body = if self.eat(";") {
            None
        } else {
            self.expect("{")?;
            let mut stmts = Vec::new();
            while !self.eat("}") {
                if self.i >= self.t.len() {
                    return self.err("syntax error: unexpected end of file");
                }
                stmts.push(self.statement()?);
            }
            Some(stmts)
        };
        self.sh.functions.push(Function { name, ret, params, body, line });
        Ok(())
    }

    /// Whether a declaration starts at the cursor.
    fn decl_ahead(&self) -> bool {
        match self.peek() {
            Some(T::Ident(w)) if matches!(w.as_str(), "const" | "highp" | "mediump" | "lowp" | "struct" | "precision") => true,
            Some(T::Ident(_)) => {
                if self.type_at(0).is_none() {
                    return false;
                }
                // `vec3 x`, `float[2] y`, `S s` — not `vec3(…)`.
                matches!(self.peek_at(1), Some(T::Ident(_))) || (self.peek_at(1) == Some(&T::Punct("[")) && self.array_type_decl())
            }
            _ => false,
        }
    }

    /// `T[…] name`: an array type declaration rather than an expression.
    fn array_type_decl(&self) -> bool {
        let mut k = 1;
        let mut depth = 0;
        while let Some(t) = self.peek_at(k) {
            match t {
                T::Punct("[") => depth += 1,
                T::Punct("]") => {
                    depth -= 1;
                    if depth == 0 {
                        return matches!(self.peek_at(k + 1), Some(T::Ident(_)));
                    }
                }
                _ => {}
            }
            k += 1;
        }
        false
    }

    fn local_decl(&mut self) -> Result<Vec<VarDecl>, String> {
        if self.is_word("precision") {
            while !self.is(";") {
                self.i += 1;
            }
            return Ok(Vec::new());
        }
        let q = self.qualifiers()?;
        let base = self.type_spec()?;
        let mut out = Vec::new();
        if self.is(";") {
            return Ok(out);
        }
        loop {
            let name = self.ident()?;
            let mut ty = if self.is("[") { self.array_suffix(base.clone())? } else { base.clone() };
            let init = if self.eat("=") { Some(self.assignment()?) } else { None };
            if let (Ty::Array(e, 0), Some(Expr::ArrayCtor(_, args) | Expr::Call(_, args))) = (&ty, &init) {
                ty = Ty::Array(e.clone(), u32::try_from(args.len()).unwrap_or(0));
            }
            if q.is_const {
                if init.is_none() {
                    return self.err(format!("'{name}' : variables with qualifier 'const' must be initialized"));
                }
                if let Some(v) = init.as_ref().and_then(|e| self.const_int(e)) {
                    self.consts.insert(name.clone(), v);
                }
            }
            out.push(VarDecl { name, ty, init, is_const: q.is_const });
            if !self.eat(",") {
                break;
            }
        }
        Ok(out)
    }

    fn statement(&mut self) -> Result<Stmt, String> {
        let line = self.line();
        let kind = self.statement_kind()?;
        Ok(Stmt { line, kind })
    }

    fn block_or_stmt(&mut self) -> Result<Box<Stmt>, String> {
        Ok(Box::new(self.statement()?))
    }

    fn statement_kind(&mut self) -> Result<S, String> {
        if self.eat("{") {
            let mut stmts = Vec::new();
            while !self.eat("}") {
                if self.i >= self.t.len() {
                    return self.err("syntax error: unexpected end of file");
                }
                stmts.push(self.statement()?);
            }
            return Ok(S::Block(stmts));
        }
        if self.eat(";") {
            return Ok(S::Empty);
        }
        let word = match self.peek() {
            Some(T::Ident(w)) => w.clone(),
            _ => String::new(),
        };
        match word.as_str() {
            "if" => {
                self.i += 1;
                self.expect("(")?;
                let c = self.expr()?;
                self.expect(")")?;
                let then = self.block_or_stmt()?;
                let els = if self.is_word("else") {
                    self.i += 1;
                    Some(self.block_or_stmt()?)
                } else {
                    None
                };
                Ok(S::If(c, then, els))
            }
            "for" => {
                self.i += 1;
                self.expect("(")?;
                let line = self.line();
                let init = if self.eat(";") {
                    None
                } else if self.decl_ahead() {
                    let d = self.local_decl()?;
                    self.expect(";")?;
                    Some(Box::new(Stmt { line, kind: S::Decl(d) }))
                } else {
                    let e = self.expr()?;
                    self.expect(";")?;
                    Some(Box::new(Stmt { line, kind: S::Expr(e) }))
                };
                let cond = if self.is(";") { None } else { Some(self.expr()?) };
                self.expect(";")?;
                let inc = if self.is(")") { None } else { Some(self.expr()?) };
                self.expect(")")?;
                let body = self.block_or_stmt()?;
                Ok(S::For(init, cond, inc, body))
            }
            "while" => {
                self.i += 1;
                self.expect("(")?;
                let c = self.expr()?;
                self.expect(")")?;
                Ok(S::While(c, self.block_or_stmt()?))
            }
            "do" => {
                self.i += 1;
                let body = self.block_or_stmt()?;
                if !self.is_word("while") {
                    return self.err("syntax error: 'while' expected");
                }
                self.i += 1;
                self.expect("(")?;
                let c = self.expr()?;
                self.expect(")")?;
                self.expect(";")?;
                Ok(S::DoWhile(body, c))
            }
            "switch" => {
                self.i += 1;
                self.expect("(")?;
                let sel = self.expr()?;
                self.expect(")")?;
                self.expect("{")?;
                let mut cases: Vec<(Option<Expr>, Vec<Stmt>)> = Vec::new();
                while !self.eat("}") {
                    if self.is_word("case") {
                        self.i += 1;
                        let v = self.expr()?;
                        self.expect(":")?;
                        cases.push((Some(v), Vec::new()));
                    } else if self.is_word("default") {
                        self.i += 1;
                        self.expect(":")?;
                        cases.push((None, Vec::new()));
                    } else {
                        let s = self.statement()?;
                        match cases.last_mut() {
                            Some(c) => c.1.push(s),
                            None => return self.err("statement before the first case label in switch"),
                        }
                    }
                }
                Ok(S::Switch(sel, cases))
            }
            "break" => {
                self.i += 1;
                self.expect(";")?;
                Ok(S::Break)
            }
            "continue" => {
                self.i += 1;
                self.expect(";")?;
                Ok(S::Continue)
            }
            "discard" => {
                self.i += 1;
                self.expect(";")?;
                if self.stage != Stage::Fragment {
                    return self.err("discard is only allowed in fragment shaders");
                }
                Ok(S::Discard)
            }
            "return" => {
                self.i += 1;
                if self.eat(";") {
                    return Ok(S::Return(None));
                }
                let e = self.expr()?;
                self.expect(";")?;
                Ok(S::Return(Some(e)))
            }
            _ if self.decl_ahead() => {
                let d = self.local_decl()?;
                self.expect(";")?;
                Ok(S::Decl(d))
            }
            _ => {
                let e = self.expr()?;
                self.expect(";")?;
                Ok(S::Expr(e))
            }
        }
    }

    fn expr(&mut self) -> Result<Expr, String> {
        let mut e = self.assignment()?;
        while self.eat(",") {
            let r = self.assignment()?;
            e = Expr::Comma(Box::new(e), Box::new(r));
        }
        Ok(e)
    }

    fn assignment(&mut self) -> Result<Expr, String> {
        let lhs = self.ternary()?;
        if let Some(T::Punct(op)) = self.peek()
            && matches!(*op, "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "<<=" | ">>=" | "&=" | "^=" | "|=")
        {
            let op = *op;
            self.i += 1;
            let rhs = self.assignment()?;
            return Ok(Expr::Assign(op, Box::new(lhs), Box::new(rhs)));
        }
        Ok(lhs)
    }

    fn ternary(&mut self) -> Result<Expr, String> {
        let c = self.binary(1)?;
        if self.eat("?") {
            let a = self.expr()?;
            self.expect(":")?;
            let b = self.assignment()?;
            return Ok(Expr::Ternary(Box::new(c), Box::new(a), Box::new(b)));
        }
        Ok(c)
    }

    fn binary(&mut self, min: u8) -> Result<Expr, String> {
        let mut lhs = self.unary()?;
        while let Some(T::Punct(op)) = self.peek() {
            let op = *op;
            let p = match op {
                "||" => 1,
                "^^" => 2,
                "&&" => 3,
                "|" => 4,
                "^" => 5,
                "&" => 6,
                "==" | "!=" => 7,
                "<" | ">" | "<=" | ">=" => 8,
                "<<" | ">>" => 9,
                "+" | "-" => 10,
                "*" | "/" | "%" => 11,
                _ => break,
            };
            if p < min {
                break;
            }
            self.i += 1;
            let rhs = self.binary(p + 1)?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if let Some(T::Punct(op)) = self.peek() {
            let op = *op;
            match op {
                "++" | "--" => {
                    self.i += 1;
                    let e = self.unary()?;
                    return Ok(Expr::Inc(op, true, Box::new(e)));
                }
                "+" | "-" | "!" | "~" => {
                    self.i += 1;
                    let e = self.unary()?;
                    return Ok(Expr::Unary(op, Box::new(e)));
                }
                _ => {}
            }
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Expr, String> {
        let mut e = self.primary()?;
        loop {
            if self.eat("[") {
                let i = self.expr()?;
                self.expect("]")?;
                e = Expr::Index(Box::new(e), Box::new(i));
            } else if self.eat(".") {
                let name = match self.peek() {
                    Some(T::Ident(s)) => s.clone(),
                    _ => return self.err("syntax error: field name expected"),
                };
                self.i += 1;
                if name == "length" && self.is("(") {
                    self.expect("(")?;
                    self.expect(")")?;
                    e = Expr::Length(Box::new(e));
                } else {
                    e = Expr::Field(Box::new(e), name);
                }
            } else if let Some(T::Punct(op @ ("++" | "--"))) = self.peek() {
                let op = *op;
                self.i += 1;
                e = Expr::Inc(op, false, Box::new(e));
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn args(&mut self) -> Result<Vec<Expr>, String> {
        self.expect("(")?;
        let mut args = Vec::new();
        if self.is_word("void") && self.peek_at(1) == Some(&T::Punct(")")) {
            self.i += 1;
        }
        if self.eat(")") {
            return Ok(args);
        }
        loop {
            args.push(self.assignment()?);
            if self.eat(")") {
                return Ok(args);
            }
            self.expect(",")?;
        }
    }

    fn primary(&mut self) -> Result<Expr, String> {
        let Some(t) = self.peek().cloned() else { return self.err("syntax error: unexpected end of file") };
        match t {
            T::Int(v, unsigned) => {
                self.i += 1;
                if unsigned {
                    if !self.es3 {
                        return self.err("unsigned integers are not supported in GLSL ES 1.00");
                    }
                    Ok(Expr::Uint(v))
                } else {
                    // Literals above i32::MAX wrap, as `0xFFFFFFFF` is -1.
                    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
                    Ok(Expr::Int(i64::from(v as u32 as i32)))
                }
            }
            T::Float(f) => {
                self.i += 1;
                Ok(Expr::Float(f))
            }
            T::Punct("(") => {
                self.i += 1;
                let e = self.expr()?;
                self.expect(")")?;
                Ok(e)
            }
            T::Ident(w) => {
                if w == "true" || w == "false" {
                    self.i += 1;
                    return Ok(Expr::Bool(w == "true"));
                }
                // A constructor: `vec3(…)`, `S(…)`, `float[2](…)`.
                if let Some(ty) = self.type_at(0) {
                    self.i += 1;
                    if self.is("[") {
                        let aty = self.array_suffix(ty)?;
                        let args = self.args()?;
                        let aty = match aty {
                            Ty::Array(e, 0) => Ty::Array(e, u32::try_from(args.len()).unwrap_or(0)),
                            t => t,
                        };
                        return Ok(Expr::ArrayCtor(aty, args));
                    }
                    if !self.is("(") {
                        return self.err("syntax error: '(' expected after type in expression");
                    }
                    let args = self.args()?;
                    return Ok(Expr::Call(w, args));
                }
                if is_keyword(&w) {
                    return self.err("syntax error: unexpected keyword");
                }
                self.i += 1;
                if self.is("(") {
                    let args = self.args()?;
                    return Ok(Expr::Call(w, args));
                }
                Ok(Expr::Ident(w))
            }
            T::Punct(_) => self.err("syntax error"),
        }
    }
}

/// The type a basic type keyword names.
#[must_use]
pub fn basic_type(w: &str, es3: bool) -> Option<Ty> {
    let s = |dim, kind, shadow| Some(Ty::Sampler(Sampler { dim, kind, shadow }));
    let t = match w {
        "void" => Some(Ty::Void),
        "float" => Some(Ty::Scalar(Kind::F)),
        "int" => Some(Ty::Scalar(Kind::I)),
        "bool" => Some(Ty::Scalar(Kind::B)),
        "vec2" | "vec3" | "vec4" => Some(Ty::Vec(w.as_bytes()[3] - b'0', Kind::F)),
        "ivec2" | "ivec3" | "ivec4" => Some(Ty::Vec(w.as_bytes()[4] - b'0', Kind::I)),
        "bvec2" | "bvec3" | "bvec4" => Some(Ty::Vec(w.as_bytes()[4] - b'0', Kind::B)),
        "mat2" | "mat3" | "mat4" => {
            let n = w.as_bytes()[3] - b'0';
            Some(Ty::Mat(n, n))
        }
        "sampler2D" => s(Dim::D2, Kind::F, false),
        "samplerCube" => s(Dim::Cube, Kind::F, false),
        _ => None,
    };
    if t.is_some() || !es3 {
        return t;
    }
    match w {
        "uint" => Some(Ty::Scalar(Kind::U)),
        "uvec2" | "uvec3" | "uvec4" => Some(Ty::Vec(w.as_bytes()[4] - b'0', Kind::U)),
        "mat2x2" | "mat2x3" | "mat2x4" | "mat3x2" | "mat3x3" | "mat3x4" | "mat4x2" | "mat4x3" | "mat4x4" => Some(Ty::Mat(w.as_bytes()[3] - b'0', w.as_bytes()[5] - b'0')),
        "sampler3D" => s(Dim::D3, Kind::F, false),
        "sampler2DArray" => s(Dim::D2Array, Kind::F, false),
        "sampler2DShadow" => s(Dim::D2, Kind::F, true),
        "samplerCubeShadow" => s(Dim::Cube, Kind::F, true),
        "sampler2DArrayShadow" => s(Dim::D2Array, Kind::F, true),
        "isampler2D" => s(Dim::D2, Kind::I, false),
        "isampler3D" => s(Dim::D3, Kind::I, false),
        "isamplerCube" => s(Dim::Cube, Kind::I, false),
        "isampler2DArray" => s(Dim::D2Array, Kind::I, false),
        "usampler2D" => s(Dim::D2, Kind::U, false),
        "usampler3D" => s(Dim::D3, Kind::U, false),
        "usamplerCube" => s(Dim::Cube, Kind::U, false),
        "usampler2DArray" => s(Dim::D2Array, Kind::U, false),
        _ => None,
    }
}

fn is_keyword(w: &str) -> bool {
    matches!(
        w,
        "attribute" | "const" | "uniform" | "varying" | "break" | "continue" | "do" | "for" | "while" | "if" | "else" | "in" | "out" | "inout" | "true" | "false" | "lowp"
            | "mediump" | "highp" | "precision" | "invariant" | "discard" | "return" | "struct" | "switch" | "case" | "default" | "layout" | "flat" | "smooth" | "centroid"
            | "void"
    )
}
