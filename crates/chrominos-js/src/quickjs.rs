//! [`ScriptEngine`] on QuickJS, through the `rquickjs` safe bindings
//! (ADR-0010). `unsafe` stays inside `rquickjs`, but for two things it
//! has no safe wrapper for: `mark_html_dda` here (ADR-0020) and the
//! bytecode cache (`bytecode.rs`, ADR-0029).

use crate::engine::{HostFn, HostValue, ModuleFailure, ModuleHost, ScriptEngine, ScriptError};
use rquickjs::context::EvalOptions;
use rquickjs::function::Rest;
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::{Array, Context, Ctx, Function, Module, Object, Persistent, Runtime, Value};
use std::collections::{HashMap, HashSet};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

/// Heap cap for one page's JavaScript.
const MEMORY_LIMIT: usize = 512 * 1024 * 1024;
/// Native stack cap (deep recursion throws a `RangeError`). QuickJS checks
/// it against its own frames only, so the thread running scripts needs
/// headroom beyond it: see [`THREAD_STACK`].
const STACK_LIMIT: usize = 4 * 1024 * 1024;
/// Stack size of the thread scripts run on: the cap plus room for host
/// calls, the prelude and Rust frames, whatever thread the caller is on.
pub(crate) const THREAD_STACK: usize = 4 * STACK_LIMIT;

/// Realms for the page's blank same-origin frames (HTML §7.3.1: each
/// browsing context has a window with built-ins of its own, and pages take
/// pristine `Array`, `JSON`, `eval`… from a blank `<iframe>`). A context
/// cannot be made while script runs (the runtime is locked), so a few are
/// kept ready and replaced between evaluations.
#[derive(Default)]
struct Realms {
    /// The global objects of realms not handed out yet.
    spare: Vec<Persistent<Object<'static>>>,
    /// Every realm made, alive as long as the page.
    contexts: Vec<Context>,
}

/// Realms kept ready, and the most one page may have.
const SPARE_REALMS: usize = 4;
const MAX_REALMS: usize = 64;

/// A QuickJS runtime and context for one document.
pub struct QuickJs {
    // Field order: realms and the context must drop before the runtime.
    realms: Rc<RefCell<Realms>>,
    context: Context,
    _runtime: Runtime,
    deadline: Rc<Cell<Instant>>,
    /// Promises rejected with no handler yet (HTML §8.1.7.3 "about-to-be-
    /// notified rejected promises"): id and description. Still unhandled
    /// when the microtask queue is empty, they are reported.
    rejections: Rc<RefCell<Vec<(u32, String)>>>,
    modules: Rc<Modules>,
}

/// Module scripts (ADR-0068). QuickJS keeps the module map (by module
/// name: the URL, `json:` before the URL of a JSON module); this keeps
/// what fetches modules and the names that are not URLs.
#[derive(Default)]
struct Modules {
    host: RefCell<Option<Box<dyn ModuleHost>>>,
    /// The URLs of inline module scripts, by their (unique) names.
    inline: RefCell<HashMap<String, String>>,
    /// Names of the one-line modules that import an external module
    /// script's URL (its graph's root goes into the module map that way).
    entries: RefCell<HashSet<String>>,
    /// Inline and entry modules named so far.
    count: Cell<u32>,
    /// Why the graph being linked could not be fetched.
    fetch_failed: RefCell<Option<String>>,
    /// Whether a module script's graph is being linked (else `import()`
    /// is, whose resolution failures Chrome words differently).
    linking: Cell<bool>,
}

/// The property tagging a rejected promise with its id in `rejections`
/// (no reference to the promise is kept outside the runtime).
const REJECTION_TAG: &str = "__chrominosRejection";

impl QuickJs {
    /// Creates a runtime with memory, stack and time limits.
    ///
    /// # Errors
    /// If QuickJS cannot allocate the runtime.
    pub fn new() -> Result<Self, ScriptError> {
        let err = |e: rquickjs::Error| ScriptError(format!("QuickJS: {e}"));
        let runtime = Runtime::new().map_err(err)?;
        runtime.set_memory_limit(MEMORY_LIMIT);
        runtime.set_max_stack_size(STACK_LIMIT);
        let deadline = Rc::new(Cell::new(Instant::now()));
        let d = Rc::clone(&deadline);
        // Polled by the interpreter; `true` throws an uncatchable
        // "interrupted" error, so a runaway script cannot hang the page.
        runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() > d.get())));
        let rejections: Rc<RefCell<Vec<(u32, String)>>> = Rc::default();
        let r = Rc::clone(&rejections);
        let next = Cell::new(0u32);
        runtime.set_host_promise_rejection_tracker(Some(Box::new(move |_ctx, promise, reason, handled| {
            let Some(obj) = promise.as_object() else { return };
            if handled {
                if let Ok(id) = obj.get::<_, u32>(REJECTION_TAG) {
                    r.borrow_mut().retain(|(i, _)| *i != id);
                }
            } else {
                let id = next.get().wrapping_add(1);
                next.set(id);
                if obj.set(REJECTION_TAG, id).is_ok() {
                    r.borrow_mut().push((id, describe(&reason).0));
                }
            }
        })));
        let context = Context::full(&runtime).map_err(err)?;
        let engine = Self { realms: Rc::default(), context, _runtime: runtime, deadline, rejections, modules: Rc::default() };
        engine.refill_realms();
        Ok(engine)
    }
}

impl QuickJs {
    /// Makes the realms script took since the last call good again.
    fn refill_realms(&self) {
        loop {
            {
                let r = self.realms.borrow();
                if r.spare.len() >= SPARE_REALMS || r.contexts.len() >= MAX_REALMS {
                    return;
                }
            }
            let Ok(context) = Context::full(&self._runtime) else { return };
            let global = context.with(|ctx| Persistent::save(&ctx, ctx.globals()));
            let mut r = self.realms.borrow_mut();
            r.spare.push(global);
            r.contexts.push(context);
        }
    }
}

impl ScriptEngine for QuickJs {
    fn install_host(&mut self, host: HostFn) {
        let host = Rc::new(RefCell::new(host));
        self.context.with(|ctx| {
            if let Err(e) = install(&ctx, host, Rc::clone(&self.deadline), Rc::downgrade(&self.realms)) {
                eprintln!("[js] cannot install the host function: {e}");
            }
        });
    }

    fn eval(&mut self, source: &str, name: &str, deadline: Instant) -> Result<HostValue, ScriptError> {
        self.deadline.set(deadline);
        let result = self.context.with(|ctx| {
            let mut opts = EvalOptions::default();
            opts.strict = false; // classic scripts are sloppy-mode
            opts.filename = Some(name.to_owned());
            // A large external script runs from the bytecode cache.
            let value = match crate::bytecode::eval(&ctx, source, name) {
                Some(r) => r,
                None => ctx.eval_with_options::<Value<'_>, _>(source, opts),
            };
            match value {
                Ok(v) => Ok(to_host(&v)),
                Err(rquickjs::Error::Exception) => Err(describe(&ctx.catch())),
                Err(e) => Err(ScriptError(e.to_string())),
            }
        });
        self.refill_realms();
        result
    }

    fn eval_keep(&mut self, source: &str, name: &str, deadline: Instant, slot: &str) -> Result<bool, ScriptError> {
        self.deadline.set(deadline);
        let result = self.context.with(|ctx| {
            let mut opts = EvalOptions::default();
            opts.strict = false;
            opts.filename = Some(name.to_owned());
            let (value, threw) = match ctx.eval_with_options::<Value<'_>, _>(source, opts) {
                Ok(v) => (v, false),
                Err(rquickjs::Error::Exception) => (ctx.catch(), true),
                Err(e) => return Err(ScriptError(e.to_string())),
            };
            ctx.globals().set(slot, value).map_err(|e| ScriptError(e.to_string()))?;
            Ok(threw)
        });
        self.refill_realms();
        result
    }

    fn deadline_cell(&self) -> Rc<Cell<Instant>> {
        Rc::clone(&self.deadline)
    }

    fn install_modules(&mut self, host: Box<dyn ModuleHost>) {
        *self.modules.host.borrow_mut() = Some(host);
        self._runtime.set_loader(PageResolver(Rc::clone(&self.modules)), PageLoader(Rc::clone(&self.modules)));
    }

    fn eval_module(&mut self, source: Option<&str>, url: &str, deadline: Instant, slot: &str) -> Result<(), ModuleFailure> {
        self.deadline.set(deadline);
        let modules = Rc::clone(&self.modules);
        let d = Rc::clone(&self.deadline);
        let result = self.context.with(|ctx| {
            let n = modules.count.get() + 1;
            modules.count.set(n);
            let (name, text) = match source {
                Some(text) => {
                    let name = format!("{url}#chrominos-inline-{n}");
                    modules.inline.borrow_mut().insert(name.clone(), url.to_owned());
                    (name, text.to_owned())
                }
                None => {
                    let name = format!("{url}#chrominos-entry-{n}");
                    modules.entries.borrow_mut().insert(name.clone());
                    (name, format!("import {};", serde_json::Value::String(url.to_owned())))
                }
            };
            *modules.fetch_failed.borrow_mut() = None;
            modules.linking.set(true);
            let evaluated = Module::declare(ctx.clone(), name, text).and_then(|m| {
                if source.is_some() {
                    set_meta(&ctx, &m, url, &modules)?;
                }
                m.eval().map(|(_, p)| p)
            });
            modules.linking.set(false);
            if let Some(message) = modules.fetch_failed.borrow_mut().take() {
                let _ = ctx.catch();
                return Ok(Err(message));
            }
            let promise = match evaluated {
                Ok(p) => p.into_value(),
                Err(rquickjs::Error::Exception) => {
                    let e = ctx.catch();
                    if Instant::now() > d.get() {
                        return Err(describe(&e));
                    }
                    let (p, _, reject) = ctx.promise().map_err(|e| ScriptError(e.to_string()))?;
                    reject.call::<_, ()>((e,)).map_err(|e| ScriptError(e.to_string()))?;
                    p.into_value()
                }
                Err(e) => return Err(ScriptError(e.to_string())),
            };
            ctx.globals().set(slot, promise).map_err(|e| ScriptError(e.to_string()))?;
            Ok(Ok(()))
        });
        self.refill_realms();
        match result {
            Ok(Ok(())) => Ok(()),
            Ok(Err(message)) => Err(ModuleFailure::Fetch(message)),
            Err(e) => Err(ModuleFailure::Fatal(e)),
        }
    }

    fn run_jobs(&mut self, deadline: Instant) -> Vec<ScriptError> {
        self.deadline.set(deadline);
        let mut errors = Vec::new();
        self.context.with(|ctx| {
            while let Err(job) = ctx.drain_jobs() {
                let msg = job.into_value(&ctx).map_or_else(|e| ScriptError(e.to_string()), |v| describe(&v));
                errors.push(msg);
                if Instant::now() > self.deadline.get() {
                    break;
                }
            }
        });
        // Rejections nobody handled by the end of the microtask checkpoint
        // (Chrome's console: "Uncaught (in promise)").
        for (_, msg) in self.rejections.borrow_mut().drain(..) {
            errors.push(ScriptError(format!("(in promise) {}", msg.strip_prefix("Uncaught ").unwrap_or(&msg))));
        }
        self.refill_realms();
        errors
    }
}

/// Resolves the specifiers QuickJS meets to module names.
struct PageResolver(Rc<Modules>);

impl Resolver for PageResolver {
    fn resolve<'js>(&mut self, ctx: &Ctx<'js>, base: &str, name: &str, attributes: Option<ImportAttributes<'js>>) -> rquickjs::Result<String> {
        let m = &self.0;
        // An external module script's root, imported by URL.
        if m.entries.borrow().contains(base) {
            return Ok(name.to_owned());
        }
        let referrer = m.inline.borrow().get(base).cloned().unwrap_or_else(|| base.to_owned());
        let json = attributes.and_then(|a| a.get_type().ok().flatten()).is_some_and(|t| t == "json");
        let resolved = m.host.borrow_mut().as_mut().map(|h| h.resolve(&referrer, name));
        match resolved {
            Some(Ok(url)) => Ok(if json { format!("json:{url}") } else { url }),
            Some(Err(message)) => {
                let message = if m.linking.get() { message } else { format!("Failed to resolve module specifier '{name}'") };
                Err(rquickjs::Exception::throw_type(ctx, &message))
            }
            None => Err(rquickjs::Exception::throw_type(ctx, &format!("Failed to resolve module specifier '{name}'"))),
        }
    }
}

/// Fetches and declares the modules QuickJS asks for.
struct PageLoader(Rc<Modules>);

impl Loader for PageLoader {
    fn load<'js>(&mut self, ctx: &Ctx<'js>, name: &str, _attributes: Option<ImportAttributes<'js>>) -> rquickjs::Result<Module<'js, rquickjs::module::Declared>> {
        let m = &self.0;
        let (url, json) = name.strip_prefix("json:").map_or((name, false), |u| (u, true));
        let fetched = m.host.borrow_mut().as_mut().map_or_else(|| Err(format!("Failed to load module script {url}")), |h| h.fetch(url, json));
        let text = match fetched {
            Ok(t) => t,
            Err(message) => {
                *m.fetch_failed.borrow_mut() = Some(message);
                return Err(rquickjs::Exception::throw_type(ctx, &format!("Failed to fetch dynamically imported module: {url}")));
            }
        };
        let text = if json {
            if let Err(e) = serde_json::from_str::<serde_json::Value>(&text) {
                return Err(rquickjs::Exception::throw_syntax(ctx, &format!("Failed to parse JSON module {url}: {e}")));
            }
            format!("export default JSON.parse({});", serde_json::Value::String(text))
        } else {
            text
        };
        let module = Module::declare(ctx.clone(), name, text)?;
        set_meta(ctx, &module, url, m)?;
        Ok(module)
    }
}

/// HTML §8.1.5.5 "HostGetImportMetaProperties": `import.meta.url` and
/// `import.meta.resolve`.
fn set_meta<'js, T>(ctx: &Ctx<'js>, module: &Module<'js, T>, url: &str, modules: &Rc<Modules>) -> rquickjs::Result<()> {
    let meta = module.meta()?;
    meta.set("url", url)?;
    let (base, modules) = (url.to_owned(), Rc::clone(modules));
    let resolve = Function::new(ctx.clone(), move |ctx: Ctx<'js>, specifier: rquickjs::Coerced<String>| -> rquickjs::Result<String> {
        let resolved = modules.host.borrow_mut().as_mut().map(|h| h.resolve(&base, &specifier.0));
        match resolved {
            Some(Ok(url)) => Ok(url),
            Some(Err(message)) => Err(rquickjs::Exception::throw_type(&ctx, &message)),
            None => Err(rquickjs::Exception::throw_type(&ctx, "Failed to resolve module specifier")),
        }
    })?
    .with_name("resolve")?;
    meta.set("resolve", resolve)
}

/// Defines `__host(op, ...args)` on the global object.
///
/// A call made after the running script's deadline throws an
/// `InternalError`, which this QuickJS makes uncatchable, like its own
/// interrupt. QuickJS polls its interrupt handler only every 10 000
/// interpreter steps, so a loop whose every step forces a layout (tens of
/// milliseconds) would otherwise run for minutes past its budget, with the
/// window waiting on it (Google's sign-in, after "Next").
fn install<'js>(ctx: &Ctx<'js>, host: Rc<RefCell<HostFn>>, deadline: Rc<Cell<Instant>>, realms: std::rc::Weak<RefCell<Realms>>) -> rquickjs::Result<()> {
    // `__newRealm()`: the global object of a fresh realm, or undefined
    // when none is ready.
    let realm = Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> rquickjs::Result<Value<'js>> {
        let spare = realms.upgrade().and_then(|r| r.borrow_mut().spare.pop());
        match spare {
            Some(global) => Ok(global.restore(&ctx)?.into_value()),
            None => Ok(Value::new_undefined(ctx)),
        }
    })?;
    ctx.globals().set("__newRealm", realm)?;
    let f = Function::new(ctx.clone(), move |ctx: Ctx<'js>, op: String, args: Rest<Value<'js>>| -> rquickjs::Result<Value<'js>> {
        if Instant::now() > deadline.get() {
            return Err(rquickjs::Exception::throw_internal(&ctx, "interrupted: script deadline passed"));
        }
        let args: Vec<HostValue> = args.0.iter().map(to_host).collect();
        // Host ops never call back into JavaScript, so this borrow cannot
        // be re-entered.
        let result = (host.borrow_mut())(&op, &args);
        from_host(&ctx, &result)
    })?;
    ctx.globals().set("__host", f)?;
    let dda = Function::new(ctx.clone(), |ctx: Ctx<'js>, v: Value<'js>| mark_html_dda(&ctx, &v))?;
    ctx.globals().set("__markHTMLDDA", dda)
}

/// Gives an object the [[IsHTMLDDA]] internal slot (ECMA-262 Annex B.3.6),
/// which `document.all` has in browsers: `typeof` says "undefined", it
/// converts to `false` and `== null` holds, yet it is not `undefined`.
/// QuickJS supports the slot, but rquickjs has no safe wrapper for it.
///
/// The workspace's only `unsafe` code (ADR-0020).
#[allow(unsafe_code)]
fn mark_html_dda<'js>(ctx: &Ctx<'js>, v: &Value<'js>) {
    if v.is_object() {
        // SAFETY: `ctx` is the live context `v` belongs to (rquickjs ties
        // both to the `'js` lifetime), and `v` is an object, as
        // `JS_SetIsHTMLDDA` requires. The call only sets a flag on the
        // object; it neither takes nor releases a reference.
        unsafe { rquickjs::qjs::JS_SetIsHTMLDDA(ctx.as_raw().as_ptr(), v.as_raw()) };
    }
}

fn to_host(v: &Value<'_>) -> HostValue {
    if v.is_undefined() {
        HostValue::Undefined
    } else if v.is_null() {
        HostValue::Null
    } else if let Some(b) = v.as_bool() {
        HostValue::Bool(b)
    } else if let Some(n) = v.as_number() {
        HostValue::Number(n)
    } else if let Some(s) = v.as_string() {
        HostValue::String(s.to_string().unwrap_or_default())
    } else if let Some(a) = v.as_array() {
        HostValue::Array(a.iter::<Value<'_>>().filter_map(Result::ok).map(|v| to_host(&v)).collect())
    } else {
        HostValue::Undefined
    }
}

fn from_host<'js>(ctx: &Ctx<'js>, v: &HostValue) -> rquickjs::Result<Value<'js>> {
    Ok(match v {
        HostValue::Undefined => Value::new_undefined(ctx.clone()),
        HostValue::Null => Value::new_null(ctx.clone()),
        HostValue::Bool(b) => Value::new_bool(ctx.clone(), *b),
        HostValue::Number(n) => Value::new_number(ctx.clone(), *n),
        HostValue::String(s) => rquickjs::String::from_str(ctx.clone(), s)?.into_value(),
        HostValue::Array(items) => {
            let a = Array::new(ctx.clone())?;
            for (i, item) in items.iter().enumerate() {
                a.set(i, from_host(ctx, item)?)?;
            }
            a.into_value()
        }
    })
}

/// `Name: message` plus the innermost stack frame, or the whole stack when
/// `CHROMINOS_JS_STACK=1` (for debugging sites).
fn describe(v: &Value<'_>) -> ScriptError {
    if let Some(e) = v.as_exception() {
        let name: String = e.get("name").unwrap_or_else(|_| "Error".to_owned());
        let msg = e.message().unwrap_or_default();
        let full = std::env::var_os("CHROMINOS_JS_STACK").is_some_and(|v| v != "0");
        let frame = e.stack().and_then(|s| {
            let mut frames = s.lines().map(str::trim).filter(|l| !l.is_empty());
            if full { Some(frames.collect::<Vec<_>>().join(" | ")).filter(|f| !f.is_empty()) } else { frames.next().map(str::to_owned) }
        });
        return ScriptError(match frame {
            Some(f) => format!("{name}: {msg} ({f})"),
            None => format!("{name}: {msg}"),
        });
    }
    let text = v.get::<rquickjs::convert::Coerced<String>>().map(|c| c.0).unwrap_or_else(|_| "unknown value".to_owned());
    ScriptError(format!("Uncaught {text}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    /// NFR-PERF-18: a large external script runs from its kept bytecode
    /// the second time, and behaves as when compiled from source.
    #[test]
    fn large_scripts_run_from_the_bytecode_cache() {
        let dir = std::env::temp_dir().join(format!("chrominos-bytecode-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::enable_bytecode_cache(Some(&dir));
        let files = || std::fs::read_dir(dir.join("bytecode")).map_or(0, |d| d.flatten().filter(|e| e.path().extension().is_none()).count());
        let wait_for = |n: usize| {
            for _ in 0..500 {
                if files() == n {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("{} files, expected {n}", files());
        };
        let source = format!(
            "var runs = (typeof runs == 'number' ? runs : 0) + 1;\nfunction add(a, b) {{ return a + b; }}\n\
             function fail() {{ throw new Error('boom'); }}\n{}\n\
             var where; try {{ fail(); }} catch (e) {{ where = e.stack; }}\n\
             [add(2, 3), String(add), where, this === globalThis, runs].join('|')",
            "/* padding to make the script large */\n".repeat(600)
        );
        let name = "https://example.test/big.js";
        let text = |r: Result<HostValue, ScriptError>| r.map(|v| v.as_str().into_owned());
        let run = |src: &str| text(QuickJs::new().unwrap().eval(src, name, soon()));
        let first = run(&source).unwrap();
        assert!(first.starts_with("5|function add(a, b) { return a + b; }|"), "{first}");
        assert!(first.contains("fail (https://example.test/big.js:3:"), "{first}");
        assert!(first.ends_with("|true|1"), "{first}");
        wait_for(1);
        // From the cache: the same result, in a new engine and twice in one.
        assert_eq!(run(&source).unwrap(), first);
        let mut js = QuickJs::new().unwrap();
        assert_eq!(text(js.eval(&source, name, soon())).unwrap(), first);
        assert!(text(js.eval(&source, name, soon())).unwrap().ends_with("|true|2"));
        // An uncaught exception and a syntax error are reported as ever.
        let throwing = format!("{source}; fail()");
        for _ in 0..2 {
            let e = run(&throwing).unwrap_err().0;
            assert!(e.contains("boom"), "{e}");
            wait_for(2);
        }
        let e = run(&format!("{source} )")).unwrap_err().0;
        assert!(e.contains("SyntaxError"), "{e}");
        assert_eq!(files(), 2);
        // A damaged file is not read: the script is compiled again.
        for f in std::fs::read_dir(dir.join("bytecode")).unwrap().flatten() {
            let mut bytes = std::fs::read(f.path()).unwrap();
            let mid = bytes.len() / 2;
            bytes[mid] ^= 0xff;
            std::fs::write(f.path(), bytes).unwrap();
        }
        assert_eq!(run(&source).unwrap(), first);
        // Small and inline scripts are not kept.
        assert_eq!(text(QuickJs::new().unwrap().eval("1 + 1", name, soon())).unwrap(), "2");
        assert_eq!(text(QuickJs::new().unwrap().eval(&source, "inline", soon())).unwrap().replace("inline", name), first);
        assert_eq!(files(), 2);
        crate::enable_bytecode_cache(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_round_trip_and_sloppy_mode() {
        let mut js = QuickJs::new().unwrap();
        js.install_host(Box::new(|op, args| match op {
            "echo" => HostValue::Array(args.to_vec()),
            _ => HostValue::Undefined,
        }));
        let r = js.eval("undeclared = 1; JSON.stringify(__host('echo', 1, 'a', null, true, [2]))", "t.js", soon()).unwrap();
        assert_eq!(r, HostValue::String("[1,\"a\",null,true,[2]]".into()));
    }

    #[test]
    fn errors_are_reported_not_raised() {
        let mut js = QuickJs::new().unwrap();
        let e = js.eval("nope()", "page.js", soon()).unwrap_err();
        assert!(e.0.starts_with("ReferenceError: nope is not defined"), "{e}");
        assert!(e.0.contains("page.js"), "{e}");
        let e = js.eval("throw 42", "t.js", soon()).unwrap_err();
        assert_eq!(e.0, "Uncaught 42");
    }

    #[test]
    fn runaway_scripts_are_interrupted() {
        let mut js = QuickJs::new().unwrap();
        let t = Instant::now();
        let e = js.eval("for(;;){}", "loop.js", Instant::now() + Duration::from_millis(100)).unwrap_err();
        assert!(t.elapsed() < Duration::from_secs(2));
        assert!(e.0.contains("interrupted"), "{e}");
        // The context stays usable afterwards.
        assert_eq!(js.eval("1 + 1", "t.js", soon()).unwrap(), HostValue::Number(2.0));
    }

    #[test]
    fn promise_jobs_run() {
        let mut js = QuickJs::new().unwrap();
        js.eval("var out = 0; Promise.resolve(5).then(v => { out = v; }); Promise.reject(new Error('boom'))", "t.js", soon()).unwrap();
        let errors = js.run_jobs(soon());
        assert_eq!(js.eval("out", "t.js", soon()).unwrap(), HostValue::Number(5.0));
        // The unhandled rejection is reported once the jobs have run.
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].0.starts_with("(in promise) Error: boom"), "{errors:?}");
    }

    #[test]
    fn rejections_handled_later_in_the_checkpoint_are_not_reported() {
        let mut js = QuickJs::new().unwrap();
        js.eval(
            "const p = Promise.reject(1); Promise.resolve().then(() => p.catch(() => {})); \
             (async () => { try { await Promise.reject(2); } catch (e) {} })(); Promise.reject('plain')",
            "t.js",
            soon(),
        )
        .unwrap();
        let errors = js.run_jobs(soon());
        assert_eq!(errors.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["(in promise) plain"]);
    }
}
