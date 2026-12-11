//! A disk cache of compiled scripts (ADR-0029), as Chrome keeps V8's code
//! cache: a large external script is parsed and compiled once, and later
//! loads read its bytecode instead. Parsing was a quarter of the script
//! thread's time on YouTube's home page.
//!
//! rquickjs has safe wrappers for the bytecode of modules only, so the
//! QuickJS calls for classic scripts are made here: with
//! [`mark_html_dda`](crate::quickjs) this module is the crate's `unsafe`
//! code. Each call states why it is sound.
//!
//! Reading bytecode trusts it: QuickJS does not verify what it reads. A
//! file is used only if it was written by this build of the engine for
//! this very source (its name is the hash of both) and its checksum holds;
//! the directory is the user's own cache, as writable by others as the
//! browser's binary and cookies are.
#![allow(unsafe_code)]

use ring::digest;
use rquickjs::{Ctx, Value, qjs};
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// Smaller sources are compiled every time: parsing them costs less than
/// a file would.
const MIN_SOURCE: usize = 16 * 1024;
/// The files' first bytes.
const MAGIC: &[u8; 8] = b"CHRQBC01";
/// The cache is pruned to `KEEP` bytes, oldest files first, when it is
/// over `LIMIT` at start.
const LIMIT: u64 = 512 << 20;
const KEEP: u64 = 384 << 20;

static DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Keeps compiled scripts in `dir/bytecode` from now on (the window does
/// this with its cache directory); `None` stops.
pub fn enable_bytecode_cache(dir: Option<&Path>) {
    let dir = dir.map(|d| d.join("bytecode"));
    if let Some(d) = &dir {
        if std::fs::create_dir_all(d).is_err() {
            return;
        }
        let d = d.clone();
        std::thread::spawn(move || prune(&d));
    }
    if let Ok(mut slot) = DIR.write() {
        *slot = dir;
    }
}

/// Deletes the oldest files of a cache grown over its limit.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> =
        entries.flatten().filter_map(|e| e.metadata().ok().and_then(|m| Some((m.modified().ok()?, m.len(), e.path())))).collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= LIMIT {
        return;
    }
    files.sort();
    for (_, len, path) in files {
        if total <= KEEP {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= len;
        }
    }
}

/// The engine build bytecode belongs to: another's is not read.
fn engine_tag() -> String {
    // SAFETY: `JS_GetVersion` returns a pointer to a static NUL-terminated
    // string of the library.
    let version = unsafe { CStr::from_ptr(qjs::JS_GetVersion()) }.to_string_lossy();
    format!("{version} {} {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::ARCH, usize::BITS)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The file for a script: named by the hash of the engine, the script's
/// name (bytecode holds it, for stack traces) and its source.
fn file_for(dir: &Path, name: &str, source: &str) -> PathBuf {
    let mut h = digest::Context::new(&digest::SHA256);
    h.update(engine_tag().as_bytes());
    h.update(&[0]);
    h.update(name.as_bytes());
    h.update(&[0]);
    h.update(source.as_bytes());
    dir.join(hex(h.finish().as_ref()))
}

/// The bytecode in a file, if the file is whole: `MAGIC`, the bytecode,
/// its SHA-256.
fn read(path: &Path) -> Option<Vec<u8>> {
    let mut bytes = std::fs::read(path).ok()?;
    let body = bytes.len().checked_sub(32)?;
    if body <= MAGIC.len() || &bytes[..MAGIC.len()] != MAGIC {
        return None;
    }
    if digest::digest(&digest::SHA256, &bytes[MAGIC.len()..body]).as_ref() != &bytes[body..] {
        return None;
    }
    bytes.truncate(body);
    bytes.drain(..MAGIC.len());
    Some(bytes)
}

/// Writes a file whole or not at all (a rename), off the script thread.
fn store(path: PathBuf, bytecode: Vec<u8>) {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::thread::spawn(move || {
        let mut out = Vec::with_capacity(bytecode.len() + 40);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&bytecode);
        out.extend_from_slice(digest::digest(&digest::SHA256, &bytecode).as_ref());
        let tmp = path.with_extension(format!("{}-{n}.tmp", std::process::id()));
        if std::fs::write(&tmp, out).is_ok() && std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    });
}

/// A value QuickJS returned, owned: the error if it is the exception
/// marker (the exception itself stays pending in the context, where
/// `Ctx::catch` finds it).
///
/// # Safety
/// `value` must be a live value of `ctx`'s runtime that the caller owns.
unsafe fn owned<'js>(ctx: &Ctx<'js>, value: qjs::JSValue) -> rquickjs::Result<Value<'js>> {
    // SAFETY: reading the tag of a value is always sound.
    if unsafe { qjs::JS_IsException(value) } {
        return Err(rquickjs::Error::Exception);
    }
    // SAFETY: the caller owns `value`, which belongs to `ctx`'s runtime;
    // the `Value` takes that ownership.
    Ok(unsafe { Value::from_raw(ctx.clone(), value) })
}

/// Runs a classic script through the cache, as `Ctx::eval` would run it:
/// from its kept bytecode, or compiling it and keeping the bytecode.
/// `None` when the cache does not apply (off, a small or inline script):
/// the caller evaluates the source itself.
pub(crate) fn eval<'js>(ctx: &Ctx<'js>, source: &str, name: &str) -> Option<rquickjs::Result<Value<'js>>> {
    if source.len() < MIN_SOURCE || !(name.starts_with("https://") || name.starts_with("http://")) {
        return None;
    }
    let dir = DIR.read().ok()?.clone()?;
    let file_name = CString::new(name).ok()?;
    let path = file_for(&dir, name, source);
    let raw = ctx.as_raw().as_ptr();

    if let Some(bytecode) = read(&path) {
        // SAFETY: `raw` is the live context of `ctx`. The buffer is valid
        // for its length during the call (QuickJS copies what it keeps),
        // and holds bytecode this engine build wrote for this source: the
        // file's name is the hash of both and its checksum held.
        let function = unsafe { qjs::JS_ReadObject(raw, bytecode.as_ptr(), bytecode.len() as _, qjs::JS_READ_OBJ_BYTECODE as i32) };
        // SAFETY: `function` was just returned to us by `ctx`'s runtime.
        if unsafe { qjs::JS_IsException(function) } {
            // Unreadable after all: forget it and compile.
            let _ = ctx.catch();
            let _ = std::fs::remove_file(&path);
        } else {
            // SAFETY: `function` is a script's function bytecode read in
            // this context; `JS_EvalFunction` takes ownership of it and
            // returns a value we own.
            return Some(unsafe { owned(ctx, qjs::JS_EvalFunction(raw, function)) });
        }
    }

    // `JS_Eval` wants the source NUL-terminated beyond its length.
    let mut text = Vec::with_capacity(source.len() + 1);
    text.extend_from_slice(source.as_bytes());
    text.push(0);
    let flags = (qjs::JS_EVAL_TYPE_GLOBAL | qjs::JS_EVAL_FLAG_COMPILE_ONLY) as i32;
    // SAFETY: `raw` is live; `text` is `source.len()` bytes followed by a
    // NUL and `file_name` a C string, both alive during the call.
    let function = unsafe { qjs::JS_Eval(raw, text.as_ptr().cast(), source.len() as _, file_name.as_ptr(), flags) };
    // SAFETY: `function` was just returned to us by `ctx`'s runtime.
    if unsafe { qjs::JS_IsException(function) } {
        return Some(Err(rquickjs::Error::Exception)); // a syntax error
    }
    let mut len = 0;
    // SAFETY: `function` is a live value of this context, borrowed by the
    // call; `len` receives the length of the buffer returned.
    let buf = unsafe { qjs::JS_WriteObject(raw, &raw mut len, function, qjs::JS_WRITE_OBJ_BYTECODE as i32) };
    if buf.is_null() {
        let _ = ctx.catch();
    } else {
        // SAFETY: QuickJS returned `buf` as an allocation of `len` bytes,
        // which is copied here and then freed with the context's
        // allocator, once.
        let bytecode = unsafe {
            let copy = std::slice::from_raw_parts(buf, len as usize).to_vec();
            qjs::js_free(raw, buf.cast());
            copy
        };
        store(path, bytecode);
    }
    // SAFETY: as above: `function` is the script's function, which
    // `JS_EvalFunction` takes ownership of.
    Some(unsafe { owned(ctx, qjs::JS_EvalFunction(raw, function)) })
}
