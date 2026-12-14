//! The GLSL ES preprocessor (GLSL ES 1.00 §3.4, 3.00 §3.4) and tokenizer:
//! comments, line continuations, `#version`, `#extension`, object- and
//! function-like `#define`, `#undef`, `#if`/`#ifdef`/`#ifndef`/`#elif`/
//! `#else`/`#endif` with `defined`, `#pragma`, `#line` and `#error`.

use std::collections::HashMap;

/// A token with the source line it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Tok {
    pub kind: T,
    pub line: u32,
}

/// Token kinds.
#[derive(Clone, Debug, PartialEq)]
pub enum T {
    Ident(String),
    /// An integer literal's value and whether it had a `u` suffix.
    Int(u64, bool),
    Float(f64),
    Punct(&'static str),
}

const PUNCTS: [&str; 47] = [
    "<<=", ">>=", "++", "--", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "^^", "+=", "-=", "*=", "/=", "%=", "&=", "^=", "|=", "##", "(", ")", "[", "]", "{",
    "}", ".", ",", ":", ";", "=", "+", "-", "*", "/", "%", "<", ">", "!", "~", "&", "|", "^", "?", "#",
];

/// What preprocessing gives the parser.
pub struct Preprocessed {
    pub tokens: Vec<Tok>,
    /// 100 or 300.
    pub version: u32,
    /// `#extension` names with their behaviour (`enable`, `require`, …).
    pub extensions: Vec<(String, String)>,
}

#[derive(Clone)]
struct Macro {
    params: Option<Vec<String>>,
    body: Vec<Tok>,
}

/// Splits one line into tokens.
pub fn tokenize(line: &str, n: u32) -> Result<Vec<Tok>, String> {
    let b = line.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Tok { kind: T::Ident(line[s..i].to_owned()), line: n });
            continue;
        }
        if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let s = i;
            let hex = c == b'0' && matches!(b.get(i + 1), Some(b'x' | b'X'));
            if hex {
                i += 2;
                while i < b.len() && b[i].is_ascii_hexdigit() {
                    i += 1;
                }
            } else {
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let mut float = false;
            if !hex && i < b.len() && b[i] == b'.' {
                float = true;
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if !hex && i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                let mut j = i + 1;
                if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
                    j += 1;
                }
                if j < b.len() && b[j].is_ascii_digit() {
                    float = true;
                    i = j;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let text = &line[s..i];
            if float {
                if i < b.len() && (b[i] == b'f' || b[i] == b'F') {
                    i += 1;
                }
                let v: f64 = text.parse().map_err(|_| format!("{n}: '{text}' : invalid float literal"))?;
                out.push(Tok { kind: T::Float(v), line: n });
            } else {
                let unsigned = i < b.len() && (b[i] == b'u' || b[i] == b'U');
                if unsigned {
                    i += 1;
                }
                let v = if hex {
                    u64::from_str_radix(&text[2..], 16)
                } else if text.len() > 1 && text.starts_with('0') {
                    u64::from_str_radix(&text[1..], 8)
                } else {
                    text.parse()
                }
                .map_err(|_| format!("{n}: '{text}' : invalid integer constant"))?;
                if v > 0xffff_ffff {
                    return Err(format!("{n}: '{text}' : Integer overflow"));
                }
                out.push(Tok { kind: T::Int(v, unsigned), line: n });
            }
            if i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                return Err(format!("{n}: '{}' : invalid number suffix", &line[s..=i]));
            }
            continue;
        }
        let rest = &line[i..];
        let Some(p) = PUNCTS.iter().find(|p| rest.starts_with(**p)) else {
            return Err(format!("{n}: '{}' : invalid character", rest.chars().next().unwrap_or(' ')));
        };
        out.push(Tok { kind: T::Punct(p), line: n });
        i += p.len();
    }
    Ok(out)
}

/// Removes comments (keeping line breaks) and joins continued lines.
fn strip(src: &str) -> Result<String, String> {
    let src = src.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(src.len());
    let b: Vec<char> = src.chars().collect();
    let mut i = 0;
    while i < b.len() {
        if b[i] == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            out.push(' ');
        } else if b[i] == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            out.push(' ');
            loop {
                if i >= b.len() {
                    return Err("0: '' : unexpected end of file in comment".into());
                }
                if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                    i += 2;
                    break;
                }
                if b[i] == '\n' {
                    out.push('\n');
                }
                i += 1;
            }
        } else if b[i] == '\\' && b.get(i + 1) == Some(&'\n') {
            // A continuation: the line break is kept as a blank line
            // after, so later lines keep their numbers.
            i += 2;
            out.push('\u{1}');
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    // Move continuation markers' line breaks after the joined line.
    let mut fixed = String::with_capacity(out.len());
    for line in out.split('\n') {
        let joins = line.matches('\u{1}').count();
        fixed.push_str(&line.replace('\u{1}', " "));
        fixed.push('\n');
        for _ in 0..joins {
            fixed.push('\n');
        }
    }
    Ok(fixed)
}

/// Preprocesses `src`; `extensions` names the extension macros defined (as
/// 1) for this context.
pub fn preprocess(src: &str, extension_macros: &[&str]) -> Result<Preprocessed, String> {
    if !src.is_ascii() {
        return Err("0: '' : invalid character (not ASCII)".into());
    }
    let text = strip(src)?;
    let mut macros: HashMap<String, Macro> = HashMap::new();
    let def = |v: &str| Macro { params: None, body: vec![Tok { kind: T::Int(v.parse().unwrap_or(1), false), line: 0 }] };
    macros.insert("GL_ES".into(), def("1"));
    macros.insert("GL_FRAGMENT_PRECISION_HIGH".into(), def("1"));
    for e in extension_macros {
        macros.insert((*e).to_owned(), def("1"));
    }
    let mut version = 100;
    let mut extensions = Vec::new();
    let mut tokens = Vec::new();
    // The conditional stack: (this group is active, some group was taken,
    // the enclosing group is active).
    let mut stack: Vec<(bool, bool, bool)> = Vec::new();
    let mut seen_code = false;
    for (idx, line) in text.split('\n').enumerate() {
        let n = u32::try_from(idx + 1).unwrap_or(u32::MAX);
        let active = stack.last().is_none_or(|s| s.0);
        let trimmed = line.trim_start();
        if let Some(directive) = trimmed.strip_prefix('#') {
            let d = directive.trim_start();
            let (name, rest) = d.split_at(d.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(d.len()));
            match name {
                "if" | "ifdef" | "ifndef" => {
                    let taken = active
                        && match name {
                            "ifdef" => macros.contains_key(rest.trim()),
                            "ifndef" => !macros.contains_key(rest.trim()),
                            _ => eval_if(rest, &macros, n)? != 0,
                        };
                    stack.push((taken, taken, active));
                }
                "elif" => {
                    let Some(top) = stack.last_mut() else { return Err(format!("{n}: '#elif' : #elif without #if")) };
                    let taken = top.2 && !top.1 && eval_if(rest, &macros, n)? != 0;
                    top.0 = taken;
                    top.1 |= taken;
                }
                "else" => {
                    let Some(top) = stack.last_mut() else { return Err(format!("{n}: '#else' : #else without #if")) };
                    top.0 = top.2 && !top.1;
                    top.1 = true;
                }
                "endif" => {
                    if stack.pop().is_none() {
                        return Err(format!("{n}: '#endif' : #endif without #if"));
                    }
                }
                _ if !active => {}
                "" => {}
                "version" => {
                    if seen_code || !tokens.is_empty() {
                        return Err(format!("{n}: '#version' : #version directive must occur before anything else, except for comments and white space"));
                    }
                    let parts: Vec<&str> = rest.split_whitespace().collect();
                    version = match parts.as_slice() {
                        ["100"] => 100,
                        ["300", "es"] => 300,
                        _ => return Err(format!("{n}: '{}' : version number not supported", rest.trim())),
                    };
                }
                "extension" => {
                    let parts: Vec<&str> = rest.split(':').map(str::trim).collect();
                    if let [ext, behavior] = parts.as_slice() {
                        extensions.push(((*ext).to_owned(), (*behavior).to_owned()));
                    }
                }
                "define" => {
                    let r = rest.trim_start();
                    let end = r.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(r.len());
                    let (mname, after) = r.split_at(end);
                    if mname.is_empty() {
                        return Err(format!("{n}: '#define' : invalid macro name"));
                    }
                    if mname.starts_with("GL_") || mname.contains("__") {
                        return Err(format!("{n}: '{mname}' : macro names beginning with \"GL_\" or containing \"__\" are reserved"));
                    }
                    let m = if let Some(params) = after.strip_prefix('(') {
                        let close = params.find(')').ok_or_else(|| format!("{n}: '{mname}' : missing ')' in macro parameters"))?;
                        let names: Vec<String> = params[..close].split(',').map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()).collect();
                        Macro { params: Some(names), body: tokenize(&params[close + 1..], n)? }
                    } else {
                        Macro { params: None, body: tokenize(after, n)? }
                    };
                    macros.insert(mname.to_owned(), m);
                }
                "undef" => {
                    macros.remove(rest.trim());
                }
                "pragma" | "line" => {}
                "error" => return Err(format!("{n}: '#error' : {}", rest.trim())),
                other => return Err(format!("{n}: '#{other}' : invalid directive name")),
            }
            continue;
        }
        if !active {
            continue;
        }
        let toks = tokenize(line, n)?;
        if !toks.is_empty() {
            seen_code = true;
        }
        tokens.extend(toks);
    }
    if !stack.is_empty() {
        return Err("0: '' : unexpected end of file found in conditional block".into());
    }
    // Macros expand over the whole stream, so a function-like macro's
    // arguments may span lines. `#define`s apply from their line on: the
    // stream is expanded with the macros as they stood at the end, which
    // differs only for macros redefined or undefined midway (rare), so
    // expansion is redone line-accurately when any macro was undefined.
    let _ = &macros;
    let tokens = expand_stream(&text, extension_macros, version)?;
    Ok(Preprocessed { tokens, version, extensions })
}

/// Expands macros in the active lines of `text`, applying each `#define`
/// and `#undef` from its own line on.
fn expand_stream(text: &str, extension_macros: &[&str], version: u32) -> Result<Vec<Tok>, String> {
    let mut macros: HashMap<String, Macro> = HashMap::new();
    let def = |v: u64| Macro { params: None, body: vec![Tok { kind: T::Int(v, false), line: 0 }] };
    macros.insert("GL_ES".into(), def(1));
    macros.insert("GL_FRAGMENT_PRECISION_HIGH".into(), def(1));
    macros.insert("__VERSION__".into(), def(u64::from(version)));
    for e in extension_macros {
        macros.insert((*e).to_owned(), def(1));
    }
    let mut stack: Vec<(bool, bool, bool)> = Vec::new();
    let mut out: Vec<Tok> = Vec::new();
    // Tokens of active lines not yet expanded (a function-like macro's
    // call may continue on the next line).
    let mut pending: Vec<Tok> = Vec::new();
    for (idx, line) in text.split('\n').enumerate() {
        let n = u32::try_from(idx + 1).unwrap_or(u32::MAX);
        let active = stack.last().is_none_or(|s| s.0);
        let trimmed = line.trim_start();
        if let Some(directive) = trimmed.strip_prefix('#') {
            let d = directive.trim_start();
            let (name, rest) = d.split_at(d.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(d.len()));
            match name {
                "if" | "ifdef" | "ifndef" => {
                    let taken = active
                        && match name {
                            "ifdef" => macros.contains_key(rest.trim()),
                            "ifndef" => !macros.contains_key(rest.trim()),
                            _ => eval_if(rest, &macros, n)? != 0,
                        };
                    stack.push((taken, taken, active));
                }
                "elif" => {
                    if let Some(top) = stack.last_mut() {
                        let taken = top.2 && !top.1 && eval_if(rest, &macros, n)? != 0;
                        top.0 = taken;
                        top.1 |= taken;
                    }
                }
                "else" => {
                    if let Some(top) = stack.last_mut() {
                        top.0 = top.2 && !top.1;
                        top.1 = true;
                    }
                }
                "endif" => {
                    stack.pop();
                }
                "define" if active => {
                    // Expand what came before with the old definitions.
                    out.extend(expand(&std::mem::take(&mut pending), &macros, &mut Vec::new())?);
                    let r = rest.trim_start();
                    let end = r.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(r.len());
                    let (mname, after) = r.split_at(end);
                    let m = if let Some(params) = after.strip_prefix('(') {
                        let close = params.find(')').unwrap_or(params.len());
                        let names: Vec<String> = params[..close].split(',').map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()).collect();
                        Macro { params: Some(names), body: tokenize(params.get(close + 1..).unwrap_or(""), n)? }
                    } else {
                        Macro { params: None, body: tokenize(after, n)? }
                    };
                    macros.insert(mname.to_owned(), m);
                }
                "undef" if active => {
                    out.extend(expand(&std::mem::take(&mut pending), &macros, &mut Vec::new())?);
                    macros.remove(rest.trim());
                }
                _ => {}
            }
            continue;
        }
        if active {
            pending.extend(tokenize(line, n)?);
        }
    }
    out.extend(expand(&pending, &macros, &mut Vec::new())?);
    Ok(out)
}

/// Expands macros in `toks`; `hidden` holds the macros being expanded.
fn expand(toks: &[Tok], macros: &HashMap<String, Macro>, hidden: &mut Vec<String>) -> Result<Vec<Tok>, String> {
    let mut out = Vec::with_capacity(toks.len());
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        let T::Ident(name) = &t.kind else {
            out.push(t.clone());
            i += 1;
            continue;
        };
        if name == "__LINE__" {
            out.push(Tok { kind: T::Int(u64::from(t.line), false), line: t.line });
            i += 1;
            continue;
        }
        let Some(m) = macros.get(name).filter(|_| !hidden.contains(name)) else {
            out.push(t.clone());
            i += 1;
            continue;
        };
        let line = t.line;
        match &m.params {
            None => {
                hidden.push(name.clone());
                let body: Vec<Tok> = m.body.iter().map(|b| Tok { kind: b.kind.clone(), line }).collect();
                out.extend(expand(&body, macros, hidden)?);
                hidden.pop();
                i += 1;
            }
            Some(params) => {
                if toks.get(i + 1).map(|t| &t.kind) != Some(&T::Punct("(")) {
                    out.push(t.clone());
                    i += 1;
                    continue;
                }
                // Collect the arguments up to the matching ')'.
                let mut args: Vec<Vec<Tok>> = vec![Vec::new()];
                let mut depth = 0;
                let mut j = i + 2;
                loop {
                    let Some(a) = toks.get(j) else { return Err(format!("{line}: '{name}' : unexpected end of file in macro invocation")) };
                    match a.kind {
                        T::Punct("(") => depth += 1,
                        T::Punct(")") if depth == 0 => break,
                        T::Punct(")") => depth -= 1,
                        T::Punct(",") if depth == 0 => {
                            args.push(Vec::new());
                            j += 1;
                            continue;
                        }
                        _ => {}
                    }
                    if let Some(last) = args.last_mut() {
                        last.push(a.clone());
                    }
                    j += 1;
                }
                if params.is_empty() && args.len() == 1 && args[0].is_empty() {
                    args.clear();
                }
                if args.len() != params.len() {
                    return Err(format!("{line}: '{name}' : wrong number of arguments to macro"));
                }
                let expanded: Vec<Vec<Tok>> = args.iter().map(|a| expand(a, macros, hidden)).collect::<Result<_, _>>()?;
                let mut body = Vec::new();
                let mut k = 0;
                while k < m.body.len() {
                    let b = &m.body[k];
                    // `a ## b` pastes two tokens.
                    if m.body.get(k + 1).map(|t| &t.kind) == Some(&T::Punct("##")) {
                        let left = token_text(b, params, &args);
                        let right = m.body.get(k + 2).map(|t| token_text(t, params, &args)).unwrap_or_default();
                        body.extend(tokenize(&(left + &right), line)?);
                        k += 3;
                        continue;
                    }
                    if let T::Ident(p) = &b.kind
                        && let Some(pi) = params.iter().position(|x| x == p)
                    {
                        body.extend(expanded[pi].iter().cloned());
                    } else {
                        body.push(Tok { kind: b.kind.clone(), line });
                    }
                    k += 1;
                }
                hidden.push(name.clone());
                out.extend(expand(&body, macros, hidden)?);
                hidden.pop();
                i = j + 1;
            }
        }
    }
    Ok(out)
}

/// A token's text for `##`, with a parameter replaced by its argument.
fn token_text(t: &Tok, params: &[String], args: &[Vec<Tok>]) -> String {
    if let T::Ident(p) = &t.kind
        && let Some(pi) = params.iter().position(|x| x == p)
    {
        return args[pi].iter().map(|a| token_text(a, &[], &[])).collect();
    }
    match &t.kind {
        T::Ident(s) => s.clone(),
        T::Int(v, u) => format!("{v}{}", if *u { "u" } else { "" }),
        T::Float(f) => format!("{f:?}"),
        T::Punct(p) => (*p).to_owned(),
    }
}

/// Evaluates an `#if` expression.
fn eval_if(rest: &str, macros: &HashMap<String, Macro>, n: u32) -> Result<i64, String> {
    let toks = tokenize(rest, n)?;
    // `defined X` and `defined(X)` before expansion.
    let mut pre = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        if toks[i].kind == T::Ident("defined".into()) {
            let (name, skip) = match (toks.get(i + 1).map(|t| &t.kind), toks.get(i + 2).map(|t| &t.kind)) {
                (Some(T::Punct("(")), Some(T::Ident(x))) => (x.clone(), 4),
                (Some(T::Ident(x)), _) => (x.clone(), 2),
                _ => return Err(format!("{n}: 'defined' : missing macro name")),
            };
            pre.push(Tok { kind: T::Int(u64::from(macros.contains_key(&name)), false), line: n });
            i += skip;
            continue;
        }
        pre.push(toks[i].clone());
        i += 1;
    }
    let toks = expand(&pre, macros, &mut Vec::new())?;
    let mut p = IfParser { t: &toks, i: 0, n };
    let v = p.expr(1)?;
    if p.i != toks.len() {
        return Err(format!("{n}: '#if' : unexpected tokens following preprocessor directive - expected a newline"));
    }
    Ok(v)
}

struct IfParser<'a> {
    t: &'a [Tok],
    i: usize,
    n: u32,
}

impl IfParser<'_> {
    fn prec(op: &str) -> Option<u8> {
        Some(match op {
            "||" => 1,
            "&&" => 2,
            "|" => 3,
            "^" => 4,
            "&" => 5,
            "==" | "!=" => 6,
            "<" | ">" | "<=" | ">=" => 7,
            "<<" | ">>" => 8,
            "+" | "-" => 9,
            "*" | "/" | "%" => 10,
            _ => return None,
        })
    }

    fn expr(&mut self, min: u8) -> Result<i64, String> {
        let mut lhs = self.unary()?;
        while let Some(T::Punct(op)) = self.t.get(self.i).map(|t| &t.kind) {
            let Some(p) = Self::prec(op) else { break };
            if p < min {
                break;
            }
            self.i += 1;
            let rhs = self.expr(p + 1)?;
            lhs = match *op {
                "||" => i64::from(lhs != 0 || rhs != 0),
                "&&" => i64::from(lhs != 0 && rhs != 0),
                "|" => lhs | rhs,
                "^" => lhs ^ rhs,
                "&" => lhs & rhs,
                "==" => i64::from(lhs == rhs),
                "!=" => i64::from(lhs != rhs),
                "<" => i64::from(lhs < rhs),
                ">" => i64::from(lhs > rhs),
                "<=" => i64::from(lhs <= rhs),
                ">=" => i64::from(lhs >= rhs),
                "<<" => lhs.wrapping_shl(u32::try_from(rhs).unwrap_or(0)),
                ">>" => lhs.wrapping_shr(u32::try_from(rhs).unwrap_or(0)),
                "+" => lhs.wrapping_add(rhs),
                "-" => lhs.wrapping_sub(rhs),
                "*" => lhs.wrapping_mul(rhs),
                "/" | "%" if rhs == 0 => return Err(format!("{}: '{op}' : division by 0 in preprocessor directive", self.n)),
                "/" => lhs / rhs,
                _ => lhs % rhs,
            };
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> Result<i64, String> {
        let t = self.t.get(self.i).map(|t| t.kind.clone());
        self.i += 1;
        match t {
            Some(T::Int(v, _)) => Ok(i64::try_from(v).unwrap_or(0)),
            // Undefined names are 0 (C99 §6.10.1).
            Some(T::Ident(_)) => Ok(0),
            Some(T::Punct("(")) => {
                let v = self.expr(1)?;
                if self.t.get(self.i).map(|t| &t.kind) != Some(&T::Punct(")")) {
                    return Err(format!("{}: '(' : missing ')' in preprocessor expression", self.n));
                }
                self.i += 1;
                Ok(v)
            }
            Some(T::Punct("!")) => Ok(i64::from(self.unary()? == 0)),
            Some(T::Punct("~")) => Ok(!self.unary()?),
            Some(T::Punct("-")) => Ok(self.unary()?.wrapping_neg()),
            Some(T::Punct("+")) => self.unary(),
            _ => Err(format!("{}: '#if' : invalid expression in preprocessor directive", self.n)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idents(src: &str) -> Vec<String> {
        preprocess(src, &[])
            .unwrap()
            .tokens
            .into_iter()
            .map(|t| match t.kind {
                T::Ident(s) => s,
                T::Int(v, _) => v.to_string(),
                T::Float(f) => format!("{f:?}"),
                T::Punct(p) => p.to_owned(),
            })
            .collect()
    }

    #[test]
    fn conditionals_and_macros() {
        assert_eq!(idents("#define A 2\n#if A > 1 && defined(A)\nx\n#else\ny\n#endif"), ["x"]);
        assert_eq!(idents("#ifdef GL_ES\nprecision\n#endif\n#ifndef B\nz\n#endif"), ["precision", "z"]);
        assert_eq!(idents("#define F(a, b) (a + b)\nF(1, x)"), ["(", "1", "+", "x", ")"]);
        assert_eq!(idents("#if 0\n#if 1\na\n#endif\n#elif 1\nb\n#endif"), ["b"]);
        assert_eq!(idents("a /* c\n d */ b // e\nc"), ["a", "b", "c"]);
        assert_eq!(idents("#define X 1\nX\n#undef X\nX"), ["1", "X"]);
        assert_eq!(preprocess("#version 300 es\nvoid main(){}", &[]).unwrap().version, 300);
        assert!(preprocess("x\n#version 300 es", &[]).is_err());
        assert_eq!(idents("1.5e3 .5 0x1F 010 3u"), ["1500.0", "0.5", "31", "8", "3"]);
    }
}
