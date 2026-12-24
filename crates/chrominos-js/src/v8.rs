//! [`ScriptEngine`] on V8, Chrome's own engine, through the `v8` crate
//! (ADR-0030). QuickJS interprets; V8 compiles to machine code, and runs
//! the object-heavy code of site frameworks tens of times faster.
//!
//! Two `unsafe` blocks, for what the crate has no safe wrapper for: the
//! scope of the promise rejection callback ([`on_rejection`]) and marking
//! `document.all`'s object undetectable ([`new_html_dda`]).

use crate::engine::{HostFn, HostValue, ModuleFailure, ModuleHost, ScriptEngine, ScriptError};
use std::collections::HashMap;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

/// The most realms (blank frames' windows) one page may have.
const MAX_REALMS: usize = 64;
/// What a script stopped at its deadline fails with (the QuickJS
/// backend's words, which callers look for).
const INTERRUPTED: &str = "InternalError: interrupted: script deadline passed";

/// The platform V8 runs its background and foreground tasks on, kept so
/// `run_jobs` can run the foreground tasks posted to an isolate.
static PLATFORM: std::sync::OnceLock<v8::SharedRef<v8::Platform>> = std::sync::OnceLock::new();

static FLAGS: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Sets V8 flags (as `CHROMINOS_V8_FLAGS` does) for the process; only
/// before the first page's script runs.
pub fn set_flags(flags: &str) {
    let _ = FLAGS.set(flags.to_owned());
}

fn initialize() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        // V8's own flags (`--expose-gc`, `--trace-gc`, …): a debugging aid
        // (`CHROMINOS_V8_FLAGS`) and for tests (`crate::set_v8_flags`).
        let flags = crate::V8_FLAGS.get().cloned().or_else(|| std::env::var("CHROMINOS_V8_FLAGS").ok());
        if let Some(flags) = flags {
            v8::V8::set_flags_from_string(&flags);
        }
        let platform = v8::new_default_platform(0, false).make_shared();
        v8::V8::initialize_platform(platform.clone());
        let _ = PLATFORM.set(platform);
        v8::V8::initialize();
    });
}

/// What the watchdog thread shares with the engine: the deadline of the
/// code running now, as microseconds after `base`.
struct Watch {
    base: Instant,
    deadline: AtomicU64,
    /// Whether script runs now. Held while terminating and while ending a
    /// run, so a termination never lands after the run it was meant for.
    running: Mutex<bool>,
    stop: AtomicBool,
}

impl Watch {
    fn set(&self, deadline: Instant) {
        let us = u64::try_from(deadline.saturating_duration_since(self.base).as_micros()).unwrap_or(u64::MAX);
        self.deadline.store(us, Ordering::Relaxed);
    }

    fn passed(&self) -> bool {
        u64::try_from(self.base.elapsed().as_micros()).unwrap_or(u64::MAX) > self.deadline.load(Ordering::Relaxed)
    }
}

/// The engine's state that callbacks reach (an isolate slot).
struct Shared {
    host: RefCell<Option<HostFn>>,
    deadline: Rc<Cell<Instant>>,
    watch: Arc<Watch>,
    /// The realms made for blank frames, alive as long as the page.
    realms: RefCell<Vec<v8::Global<v8::Context>>>,
    /// The realm the host was last told calls come from (ADR-0070): 0 is
    /// the page's, others are same-origin frames' (`__bootRealm`).
    host_realm: Cell<u32>,
    /// Promises rejected with no handler yet (HTML §8.1.7.3), with what
    /// to report if none is added by the end of the microtask checkpoint.
    rejections: RefCell<Vec<(v8::Global<v8::Promise>, String)>>,
    /// Module scripts (ADR-0068): the module map, and what fetches them.
    modules: RefCell<ModuleMap>,
    module_host: RefCell<Option<Box<dyn ModuleHost>>>,
    /// Why the module graph being linked could not be fetched.
    fetch_failed: RefCell<Option<String>>,
    /// `import()` calls not started yet: they start in `run_imports`, as
    /// the tasks their fetches would be.
    imports: RefCell<Vec<DynamicImport>>,
    /// What each realm's prelude gave the embedder.
    embedded: RefCell<Vec<Embedded>>,
    /// The class of window objects, made with the page's context.
    window_class: RefCell<Option<v8::Global<v8::FunctionTemplate>>>,
}

/// What a realm's prelude gives the embedder and no script can reach.
struct Embedded {
    context: v8::Global<v8::Context>,
    /// `__setStackFormatter`'s: V8's stack trace callback calls it for the
    /// realm's errors, and the reporter of uncaught errors, for scripts
    /// the embedder runs (`eval_script`).
    formatter: Option<v8::Global<v8::Function>>,
    reporter: Option<v8::Global<v8::Function>>,
    /// `__setHooks`': the functions `eval_hook` code calls by name, and
    /// the windows of the child frames by index (`window[0]`).
    hooks: Option<v8::Global<v8::Object>>,
    frames: Option<v8::Global<v8::Function>>,
}

impl Shared {
    /// Changes what realm `context` gave the embedder.
    fn embed(&self, scope: &mut v8::PinScope<'_, '_>, set: impl FnOnce(&mut Embedded)) {
        let context = scope.get_current_context();
        let mut all = self.embedded.borrow_mut();
        let i = all.iter().position(|e| v8::Local::new(scope, &e.context) == context).unwrap_or_else(|| {
            all.push(Embedded { context: v8::Global::new(scope, context), formatter: None, reporter: None, hooks: None, frames: None });
            all.len() - 1
        });
        set(&mut all[i]);
    }

    /// One of the things realm `context` gave the embedder.
    fn embedded<'s, T>(
        &self,
        scope: &v8::PinScope<'s, '_>,
        context: v8::Local<'_, v8::Context>,
        get: impl FnOnce(&Embedded) -> Option<&v8::Global<T>>,
    ) -> Option<v8::Local<'s, T>> {
        let all = self.embedded.borrow();
        let found = all.iter().find(|e| v8::Local::new(scope, &e.context) == context)?;
        get(found).map(|v| v8::Local::new(scope, v))
    }

    /// Forgets a realm that is gone, so that its context can be too.
    fn unembed(&self, scope: &v8::PinScope<'_, '_>, context: v8::Local<'_, v8::Context>) {
        self.embedded.borrow_mut().retain(|e| v8::Local::new(scope, &e.context) != context);
    }
}

/// HTML §8.1.5 "module map": modules by URL (`json:` before the URL of a
/// JSON module), and each module's URL by its identity hash, inline ones
/// included, for its imports' base URL and `import.meta`.
#[derive(Default)]
struct ModuleMap {
    by_key: HashMap<String, v8::Global<v8::Module>>,
    urls: HashMap<i32, Vec<(v8::Global<v8::Module>, String)>>,
}

/// An `import()` waiting to start, its specifier resolved.
struct DynamicImport {
    resolver: v8::Global<v8::PromiseResolver>,
    url: String,
    json: bool,
}

/// Why a module could not be had: its fetch failed (nothing thrown), or
/// an exception is pending (a syntax error).
enum LoadError {
    Fetch(String),
    Thrown,
}

/// The most rounds of `import()` one microtask checkpoint starts.
const IMPORT_ROUNDS: usize = 256;

/// A V8 isolate and context for one document.
pub struct V8 {
    // Dropped before the isolate, whose handles they hold.
    context: v8::Global<v8::Context>,
    shared: Rc<Shared>,
    isolate: v8::OwnedIsolate,
    watchdog: Option<std::thread::JoinHandle<()>>,
    // Heap snapshots written (`heap_snapshot`), in 300 MB steps.
    snapshots: usize,
}

impl V8 {
    /// Creates an isolate with a watchdog for the script deadline. Its
    /// global object is a window (see `window_class`) or, for a worker, a
    /// plain one.
    ///
    /// # Errors
    /// If the watchdog thread cannot be started.
    pub fn new(window: bool) -> Result<Self, ScriptError> {
        initialize();
        let mut isolate = v8::Isolate::new(v8::CreateParams::default());
        // Microtasks run when `run_jobs` says so, as the event loop's
        // microtask checkpoints (HTML §8.1.7.3).
        isolate.set_microtasks_policy(v8::MicrotasksPolicy::Explicit);
        isolate.set_promise_reject_callback(on_rejection);
        isolate.set_host_import_module_dynamically_callback(import_dynamically);
        isolate.set_host_initialize_import_meta_object_callback(init_import_meta);
        // Error stacks leave out the prelude's frames (see `prepare_stack`).
        isolate.set_prepare_stack_trace_callback(prepare_stack);
        let watch = Arc::new(Watch { base: Instant::now(), deadline: AtomicU64::new(u64::MAX), running: Mutex::new(false), stop: AtomicBool::new(false) });
        let shared = Rc::new(Shared {
            host: RefCell::new(None),
            deadline: Rc::new(Cell::new(Instant::now())),
            watch: Arc::clone(&watch),
            realms: RefCell::default(),
            host_realm: Cell::new(0),
            rejections: RefCell::default(),
            modules: RefCell::default(),
            module_host: RefCell::new(None),
            fetch_failed: RefCell::new(None),
            imports: RefCell::default(),
            embedded: RefCell::default(),
            window_class: RefCell::default(),
        });
        isolate.set_slot(Rc::clone(&shared));
        let context = {
            v8::scope!(let scope, &mut isolate);
            let mut options = v8::ContextOptions::default();
            if window {
                let class = window_class(scope);
                options.global_template = Some(class.instance_template(scope));
                *shared.window_class.borrow_mut() = Some(v8::Global::new(scope, class));
            }
            let context = v8::Context::new(scope, options);
            v8::Global::new(scope, context)
        };
        // The interpreter cannot be polled as QuickJS's is: a thread
        // terminates execution once the deadline passes.
        let handle = isolate.thread_safe_handle();
        let watchdog = std::thread::Builder::new()
            .name("chrominos-js-watchdog".into())
            .spawn(move || {
                while !watch.stop.load(Ordering::Relaxed) {
                    let running = watch.running.lock().unwrap_or_else(PoisonError::into_inner);
                    if !*running {
                        drop(running);
                        std::thread::park();
                        continue;
                    }
                    if watch.passed() {
                        handle.terminate_execution();
                    }
                    drop(running);
                    std::thread::park_timeout(Duration::from_millis(20));
                }
            })
            .map_err(|e| ScriptError(format!("V8: {e}")))?;
        Ok(Self { context, shared, isolate, watchdog: Some(watchdog), snapshots: 0 })
    }

    /// Runs `f` in the page's context with script allowed until
    /// `deadline`; a run the watchdog stopped gives [`INTERRUPTED`].
    fn run<T>(&mut self, deadline: Instant, f: impl FnOnce(&mut v8::PinScope<'_, '_>) -> Result<T, ScriptError>) -> Result<T, ScriptError> {
        self.shared.deadline.set(deadline);
        let watch = Arc::clone(&self.shared.watch);
        watch.set(deadline);
        *watch.running.lock().unwrap_or_else(PoisonError::into_inner) = true;
        if let Some(t) = &self.watchdog {
            t.thread().unpark();
        }
        let result = {
            v8::scope!(let scope, &mut self.isolate);
            let context = v8::Local::new(scope, &self.context);
            let scope = &mut v8::ContextScope::new(scope, context);
            f(scope)
        };
        // The embedder reads the host's fields as the page's own.
        if self.shared.host_realm.replace(0) != 0
            && let Some(host) = self.shared.host.borrow_mut().as_mut()
        {
            host("realmEnter", &[HostValue::Number(0.0)]);
        }
        let mut running = watch.running.lock().unwrap_or_else(PoisonError::into_inner);
        *running = false;
        let terminated = self.isolate.is_execution_terminating();
        self.isolate.cancel_terminate_execution();
        drop(running);
        self.heap_snapshot();
        if terminated { Err(ScriptError(INTERRUPTED.to_owned())) } else { result }
    }

    /// With `CHROMINOS_HEAP_SNAPSHOT=<dir>`, writes a heap snapshot each
    /// time the used heap first passes another 300 MB, for finding what
    /// a page keeps alive.
    fn heap_snapshot(&mut self) {
        static DIR: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
        let Some(dir) = DIR.get_or_init(|| std::env::var_os("CHROMINOS_HEAP_SNAPSHOT").map(Into::into)) else { return };
        let used = self.isolate.get_heap_statistics().used_heap_size();
        let step = used / (300 << 20);
        if step <= self.snapshots {
            return;
        }
        self.snapshots = step;
        let path = dir.join(format!("heap-{}-{}.heapsnapshot", std::process::id(), step * 300));
        let Ok(mut file) = std::fs::File::create(&path) else { return };
        let mut ok = true;
        self.isolate.take_heap_snapshot(|chunk| {
            ok &= std::io::Write::write_all(&mut file, chunk).is_ok();
            ok
        });
        eprintln!("[heap] {} MB used: snapshot {} ({})", used >> 20, path.display(), if ok { "written" } else { "failed" });
    }
}

impl Drop for V8 {
    fn drop(&mut self) {
        self.shared.watch.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.watchdog.take() {
            t.thread().unpark();
            let _ = t.join();
        }
        // Handles go before the isolate they belong to.
        self.shared.realms.borrow_mut().clear();
        self.shared.rejections.borrow_mut().clear();
        *self.shared.modules.borrow_mut() = ModuleMap::default();
        self.shared.imports.borrow_mut().clear();
        self.shared.embedded.borrow_mut().clear();
        *self.shared.window_class.borrow_mut() = None;
        *self.shared.module_host.borrow_mut() = None;
        *self.shared.host.borrow_mut() = None;
    }
}

impl ScriptEngine for V8 {
    fn install_host(&mut self, host: HostFn) {
        *self.shared.host.borrow_mut() = Some(host);
        let installed = self.run(Instant::now() + Duration::from_secs(5), |scope| {
            let global = scope.get_current_context().global(scope);
            if install_natives(scope, global, 0) { Ok(()) } else { Err(ScriptError("out of memory".into())) }
        });
        if let Err(e) = installed {
            eprintln!("[js] cannot install the host function: {e}");
        }
    }

    fn eval(&mut self, source: &str, name: &str, deadline: Instant) -> Result<HostValue, ScriptError> {
        self.run(deadline, |scope| {
            v8::tc_scope!(let tc, scope);
            let (Some(code), Some(resource)) = (v8::String::new(tc, source), v8::String::new(tc, name)) else {
                return Err(ScriptError("RangeError: script too large".into()));
            };
            let origin = v8::ScriptOrigin::new(tc, resource.into(), 0, 0, false, 0, None, false, false, false, None);
            match v8::Script::compile(tc, code, Some(&origin)).and_then(|script| script.run(tc)) {
                Some(value) => Ok(to_host(tc, value)),
                None => Err(caught(tc)),
            }
        })
    }

    fn eval_hook(&mut self, code: &str, deadline: Instant) -> Result<HostValue, ScriptError> {
        let shared = Rc::clone(&self.shared);
        self.run(deadline, |scope| {
            v8::tc_scope!(let tc, scope);
            let context = tc.get_current_context();
            let (Some(source), Some(resource)) = (v8::String::new(tc, &format!("return ({code}\n)")), v8::String::new(tc, "chrominos:hook")) else {
                return Err(ScriptError("RangeError: script too large".into()));
            };
            let origin = v8::ScriptOrigin::new(tc, resource.into(), 0, 0, false, 0, None, false, false, false, None);
            let mut source = v8::script_compiler::Source::new(source, Some(&origin));
            let hooks: Vec<_> = shared.embedded(tc, context, |e| e.hooks.as_ref()).into_iter().collect();
            let (options, reason) = (v8::script_compiler::CompileOptions::NoCompileOptions, v8::script_compiler::NoCacheReason::NoReason);
            let receiver = context.global(tc).into();
            let value = v8::script_compiler::compile_function(tc, &mut source, &[], &hooks, options, reason).and_then(|f| f.call(tc, receiver, &[]));
            match value {
                Some(value) => Ok(to_host(tc, value)),
                None => Err(caught(tc)),
            }
        })
    }

    fn eval_script(&mut self, source: &str, name: &str, line: u32, column: u32, deadline: Instant) -> Result<Option<ScriptError>, ScriptError> {
        let shared = Rc::clone(&self.shared);
        self.run(deadline, |scope| {
            v8::tc_scope!(let tc, scope);
            let (Some(code), Some(resource)) = (v8::String::new(tc, source), v8::String::new(tc, name)) else {
                return Err(ScriptError("RangeError: script too large".into()));
            };
            let (line, column) = (i32::try_from(line).unwrap_or(0), i32::try_from(column).unwrap_or(0));
            let origin = v8::ScriptOrigin::new(tc, resource.into(), line, column, false, 0, None, false, false, false, None);
            if v8::Script::compile(tc, code, Some(&origin)).and_then(|script| script.run(tc)).is_some() {
                return Ok(None);
            }
            let error = caught(tc);
            if tc.has_terminated() || !tc.can_continue() {
                return Err(error);
            }
            // HTML §8.1.4.6 "report an exception", where it was thrown.
            let exception = tc.exception().unwrap_or_else(|| v8::undefined(tc).into());
            let place = thrown_at(tc);
            tc.reset();
            let context = tc.get_current_context();
            let report = shared.embedded(tc, context, |e| e.reporter.as_ref());
            let Some(report) = report else { return Err(error) };
            let (file, line, column) = place.unwrap_or_default();
            #[allow(clippy::cast_precision_loss)]
            let args = [
                exception,
                v8::String::new(tc, &file).map_or_else(|| v8::undefined(tc).into(), Into::into),
                v8::Number::new(tc, line as f64).into(),
                v8::Number::new(tc, column as f64).into(),
            ];
            let recv = v8::undefined(tc).into();
            report.call(tc, recv, &args);
            tc.reset();
            Ok(Some(error))
        })
    }

    fn eval_keep(&mut self, source: &str, name: &str, deadline: Instant, slot: &str) -> Result<bool, ScriptError> {
        self.run(deadline, |scope| {
            v8::tc_scope!(let tc, scope);
            let (Some(code), Some(resource), Some(key)) = (v8::String::new(tc, source), v8::String::new(tc, name), v8::String::new(tc, slot)) else {
                return Err(ScriptError("RangeError: script too large".into()));
            };
            let origin = v8::ScriptOrigin::new(tc, resource.into(), 0, 0, false, 0, None, false, false, false, None);
            let (value, threw) = match v8::Script::compile(tc, code, Some(&origin)).and_then(|script| script.run(tc)) {
                Some(value) => (value, false),
                None if tc.has_terminated() => return Err(caught(tc)),
                None => match tc.exception() {
                    Some(e) => (e, true),
                    None => return Err(caught(tc)),
                },
            };
            tc.reset();
            let global = tc.get_current_context().global(tc);
            global.set(tc, key.into(), value);
            Ok(threw)
        })
    }

    fn deadline_cell(&self) -> Rc<Cell<Instant>> {
        Rc::clone(&self.shared.deadline)
    }

    fn install_modules(&mut self, host: Box<dyn ModuleHost>) {
        *self.shared.module_host.borrow_mut() = Some(host);
    }

    fn eval_module(&mut self, source: Option<&str>, url: &str, deadline: Instant, slot: &str) -> Result<(), ModuleFailure> {
        let shared = Rc::clone(&self.shared);
        let ran = self.run(deadline, |scope| {
            v8::tc_scope!(let tc, scope);
            *shared.fetch_failed.borrow_mut() = None;
            let module = match source {
                Some(text) => compile_module(tc, &shared, url, text),
                None => match load_module(tc, &shared, url, false) {
                    Ok(m) => Some(m),
                    Err(LoadError::Fetch(message)) => return Ok(Err(message)),
                    Err(LoadError::Thrown) => None,
                },
            };
            let promise = match module {
                Some(m) if m.get_status() == v8::ModuleStatus::Errored => {
                    let e = m.get_exception();
                    tc.throw_exception(e);
                    None
                }
                Some(m) => m.instantiate_module(tc, resolve_module).filter(|ok| *ok).and_then(|_| m.evaluate(tc)),
                None => None,
            };
            if let Some(message) = shared.fetch_failed.borrow_mut().take() {
                tc.reset();
                return Ok(Err(message));
            }
            let promise = match promise {
                Some(p) => p,
                None if tc.has_terminated() => return Err(caught(tc)),
                None => {
                    let e = tc.exception().unwrap_or_else(|| v8::undefined(tc).into());
                    tc.reset();
                    let Some(r) = v8::PromiseResolver::new(tc) else { return Err(ScriptError("out of memory".into())) };
                    r.reject(tc, e);
                    r.get_promise(tc).into()
                }
            };
            let Some(key) = v8::String::new(tc, slot) else { return Err(ScriptError("out of memory".into())) };
            let global = tc.get_current_context().global(tc);
            global.set(tc, key.into(), promise);
            Ok(Ok(()))
        });
        match ran {
            Ok(Ok(())) => Ok(()),
            Ok(Err(message)) => Err(ModuleFailure::Fetch(message)),
            Err(e) => Err(ModuleFailure::Fatal(e)),
        }
    }

    fn run_jobs(&mut self, deadline: Instant) -> Vec<ScriptError> {
        // Foreground tasks V8 posted (finishing WebAssembly compiles and
        // instantiations, tier-up, GC): a page's tasks, run before its
        // microtask checkpoint.
        if let Some(platform) = PLATFORM.get() {
            for _ in 0..64 {
                if !v8::Platform::pump_message_loop(platform, &self.isolate, false) {
                    break;
                }
            }
        }
        let shared = Rc::clone(&self.shared);
        let mut errors = Vec::new();
        let ran = self.run(deadline, |scope| {
            v8::tc_scope!(let tc, scope);
            tc.perform_microtask_checkpoint();
            if tc.has_caught() && !tc.has_terminated() {
                errors.push(caught(tc));
            }
            // Rejections nobody handled by the end of the microtask
            // checkpoint: `unhandledrejection` at the window of the
            // promise's realm (HTML §8.1.7.4), a frame's own (ADR-0070);
            // what no listener canceled goes to the console (Chrome's
            // "Uncaught (in promise)").
            for _ in 0..4 {
                let pending = std::mem::take(&mut *shared.rejections.borrow_mut());
                if pending.is_empty() {
                    break;
                }
                for (promise, msg) in pending {
                    if !notify_rejection(tc, &promise, &msg) {
                        errors.push(ScriptError(format!("(in promise) {}", msg.strip_prefix("Uncaught ").unwrap_or(&msg))));
                    }
                    if tc.has_terminated() {
                        return Ok(());
                    }
                    tc.reset();
                }
                tc.perform_microtask_checkpoint();
                if tc.has_caught() && !tc.has_terminated() {
                    errors.push(caught(tc));
                    tc.reset();
                }
            }
            Ok(())
        });
        if let Err(e) = ran {
            errors.push(e);
        }
        for (_, msg) in shared.rejections.borrow_mut().drain(..) {
            errors.push(ScriptError(format!("(in promise) {}", msg.strip_prefix("Uncaught ").unwrap_or(&msg))));
        }
        errors
    }

    fn run_imports(&mut self, deadline: Instant) -> Vec<ScriptError> {
        if self.shared.imports.borrow().is_empty() {
            return Vec::new();
        }
        let shared = Rc::clone(&self.shared);
        let mut errors = Vec::new();
        let ran = self.run(deadline, |scope| {
            v8::tc_scope!(let tc, scope);
            for _ in 0..IMPORT_ROUNDS {
                let imports = std::mem::take(&mut *shared.imports.borrow_mut());
                if imports.is_empty() {
                    break;
                }
                for import in imports {
                    let resolver = v8::Local::new(tc, &import.resolver);
                    match start_import(tc, &shared, &import) {
                        Ok(namespace) => {
                            resolver.resolve(tc, namespace);
                        }
                        Err(Some(message)) => {
                            let e = type_error(tc, &message);
                            resolver.reject(tc, e);
                        }
                        Err(None) if tc.has_terminated() => break,
                        Err(None) => {
                            let e = tc.exception().unwrap_or_else(|| v8::undefined(tc).into());
                            tc.reset();
                            resolver.reject(tc, e);
                        }
                    }
                }
                tc.perform_microtask_checkpoint();
                if tc.has_terminated() {
                    break;
                }
                if tc.has_caught() {
                    errors.push(caught(tc));
                    tc.reset();
                }
            }
            Ok(())
        });
        if let Err(e) = ran {
            errors.push(e);
        }
        for (_, msg) in shared.rejections.borrow_mut().drain(..) {
            errors.push(ScriptError(format!("(in promise) {}", msg.strip_prefix("Uncaught ").unwrap_or(&msg))));
        }
        errors
    }
}

/// Puts the natives the prelude takes into `global`: `__host` bound to
/// realm `realm` (0 for the page's own), and the realm makers.
fn install_natives(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<'_, v8::Object>, realm: u32) -> bool {
    let data = v8::Integer::new_from_unsigned(scope, realm);
    let host = v8::Function::builder(host_call).data(data.into()).build(scope);
    let natives = [
        ("__host", host),
        ("__newRealm", v8::Function::new(scope, new_realm)),
        ("__realmRun", v8::Function::new(scope, realm_run)),
        ("__bootRealm", v8::Function::new(scope, boot_realm)),
        ("__realmCall", v8::Function::new(scope, realm_call)),
        ("__realmModule", v8::Function::new(scope, realm_module)),
        ("__dropRealm", v8::Function::new(scope, drop_realm)),
        ("__incumbent", v8::Function::new(scope, incumbent)),
        ("__newHTMLDDA", v8::Function::new(scope, new_html_dda)),
        ("__newNamedProperties", v8::Function::new(scope, new_named_properties)),
        ("__callCatching", v8::Function::new(scope, call_catching)),
        ("__withIncumbent", v8::Function::new(scope, with_incumbent)),
        ("__setStackFormatter", v8::Function::new(scope, set_stack_formatter)),
        ("__setHooks", v8::Function::new(scope, set_hooks)),
        ("__lazyProperty", v8::Function::new(scope, lazy_property)),
    ];
    for (name, function) in natives {
        let (Some(key), Some(function)) = (v8::String::new(scope, name), function) else { return false };
        global.set(scope, key.into(), function.into());
    }
    true
}

/// `__host(op, ...args)`.
///
/// A call made after the running script's deadline terminates it, as the
/// watchdog would within its next 20 ms: a loop whose every step forces a
/// layout must not run on.
fn host_call(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    let Some(shared) = scope.get_slot::<Rc<Shared>>().cloned() else { return };
    if Instant::now() > shared.deadline.get() {
        scope.terminate_execution();
        return;
    }
    // The realm the calling `__host` belongs to (ADR-0070): the host
    // swaps in that realm's document and URL when it changes.
    let realm = args.data().uint32_value(scope).unwrap_or(0);
    if shared.host_realm.get() != realm {
        shared.host_realm.set(realm);
        if let Some(host) = shared.host.borrow_mut().as_mut() {
            host("realmEnter", &[HostValue::Number(f64::from(realm))]);
        }
    }
    let op = args.get(0).to_rust_string_lossy(scope);
    let values: Vec<HostValue> = (1..args.length()).map(|i| to_host(scope, args.get(i))).collect();
    // The watchdog stands down during the call: a wait for the network
    // does not count against the script, and the host pushes the deadline
    // back by it.
    shared.watch.deadline.store(u64::MAX, Ordering::Relaxed);
    // Host ops never call back into JavaScript, so this borrow cannot be
    // re-entered.
    let result = match shared.host.borrow_mut().as_mut() {
        Some(host) => host(&op, &values),
        None => HostValue::Undefined,
    };
    shared.watch.set(shared.deadline.get());
    rv.set(from_host(scope, &result));
}

/// `__newRealm(reuse)`: the global object of a fresh realm that the
/// page's scripts may reach into (HTML §7.3.1: a blank frame's window,
/// with built-ins of its own), or undefined once the page has too many.
///
/// With `reuse`, the global object of a realm `__newRealm` made before (a
/// frame's window whose document is being replaced), the new realm keeps
/// that object: its old realm is detached from it and the new one gets
/// it, so the frame's `WindowProxy` stays the same object across its
/// documents, as HTML §7.2.3 has it (`contentWindow`, `frames[i]` and
/// references script kept see the new document's window).
fn new_realm(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    let Some(shared) = scope.get_slot::<Rc<Shared>>().cloned() else { return };
    let reuse = args.get(0);
    let old = (reuse.is_object()).then(|| {
        let realms = shared.realms.borrow();
        realms.iter().position(|r| v8::Local::new(scope, r).global(scope).strict_equals(reuse))
    });
    let old = old.flatten();
    if old.is_none() && shared.realms.borrow().len() >= MAX_REALMS {
        return;
    }
    let token = scope.get_current_context().get_security_token(scope);
    let mut options = v8::ContextOptions::default();
    if args.get(1).is_true()
        && let Some(class) = shared.window_class.borrow().as_ref()
    {
        options.global_template = Some(v8::Local::new(scope, class).instance_template(scope));
    }
    if let Some(i) = old {
        let context = v8::Local::new(scope, &shared.realms.borrow()[i]);
        shared.unembed(scope, context);
        context.detach_global();
        // Detaching gives the old realm a security token of its own; its
        // code (a closure a page kept, a listener) is still the page's
        // origin and reaches the window as before.
        context.set_security_token(token);
        shared.realms.borrow_mut().remove(i);
        options.global_object = Some(reuse);
    }
    let realm = v8::Context::new(scope, options);
    realm.set_security_token(token);
    shared.realms.borrow_mut().push(v8::Global::new(scope, realm));
    rv.set(realm.global(scope).into());
}

/// `__realmRun(global, source, name, line, column, box)`: runs `source` as a classic script
/// in the realm whose global object is `global` (one `__newRealm` made),
/// so its top-level `let`, `const` and `class` declarations stay for the
/// realm's later scripts, as across `<script>` elements: an extension's
/// isolated world runs its content scripts this way (ADR-0061). Returns
/// the completion value; an exception propagates to the caller.
fn realm_run(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    let Some(shared) = scope.get_slot::<Rc<Shared>>().cloned() else { return };
    let target = args.get(0);
    let realm = shared.realms.borrow().iter().map(|r| v8::Local::new(scope, r)).find(|c| c.global(scope).strict_equals(target));
    let (Some(realm), Some(code), Some(name)) = (realm, args.get(1).to_string(scope), args.get(2).to_string(scope)) else { return };
    // An inline script's place in its document: its errors' lines and
    // columns are the document's.
    let line = args.get(3).int32_value(scope).unwrap_or(0);
    let column = args.get(4).int32_value(scope).unwrap_or(0);
    let out = v8::Local::<v8::Object>::try_from(args.get(5)).ok();
    let scope = &mut v8::ContextScope::new(scope, realm);
    let origin = v8::ScriptOrigin::new(scope, name.into(), line, column, false, 0, None, false, false, false, None);
    let Some(out) = out else {
        if let Some(value) = v8::Script::compile(scope, code, Some(&origin)).and_then(|script| script.run(scope)) {
            rv.set(value);
        }
        return;
    };
    // With `box`, what it throws is caught there, as `__callCatching` does.
    v8::tc_scope!(let tc, scope);
    match v8::Script::compile(tc, code, Some(&origin)).and_then(|script| script.run(tc)) {
        Some(value) => rv.set(value),
        None => catch_into(tc, out),
    }
}

/// `__realmModule(global, source, url)`: runs a module script in the
/// realm whose global object is `global` (a frame's window, ADR-0070):
/// `source` for an inline one (`null` to fetch `url`). Returns the
/// promise of its evaluation, or `false` when it could not be fetched; a
/// parse or link error rejects the promise.
fn realm_module(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    let Some(shared) = scope.get_slot::<Rc<Shared>>().cloned() else { return };
    let target = args.get(0);
    let realm = shared.realms.borrow().iter().map(|r| v8::Local::new(scope, r)).find(|c| c.global(scope).strict_equals(target));
    let Some(realm) = realm else { return };
    let source = (!args.get(1).is_null_or_undefined()).then(|| args.get(1).to_rust_string_lossy(scope));
    let url = args.get(2).to_rust_string_lossy(scope);
    let scope = &mut v8::ContextScope::new(scope, realm);
    v8::tc_scope!(let tc, scope);
    *shared.fetch_failed.borrow_mut() = None;
    let module = match source.as_deref() {
        Some(text) => compile_module(tc, &shared, &url, text),
        None => match load_module(tc, &shared, &url, false) {
            Ok(m) => Some(m),
            Err(LoadError::Fetch(_)) => {
                rv.set(v8::Boolean::new(tc, false).into());
                return;
            }
            Err(LoadError::Thrown) => None,
        },
    };
    let promise = match module {
        Some(m) if m.get_status() == v8::ModuleStatus::Errored => {
            let e = m.get_exception();
            tc.throw_exception(e);
            None
        }
        Some(m) => m.instantiate_module(tc, resolve_module).filter(|ok| *ok).and_then(|_| m.evaluate(tc)),
        None => None,
    };
    if shared.fetch_failed.borrow_mut().take().is_some() {
        tc.reset();
        rv.set(v8::Boolean::new(tc, false).into());
        return;
    }
    let promise = match promise {
        Some(p) => p,
        None if tc.has_terminated() => return,
        None => {
            let e = tc.exception().unwrap_or_else(|| v8::undefined(tc).into());
            tc.reset();
            let Some(r) = v8::PromiseResolver::new(tc) else { return };
            r.reject(tc, e);
            r.get_promise(tc).into()
        }
    };
    rv.set(promise);
}

/// `__bootRealm(global, key, world)`: makes the realm whose global object
/// is `global` (one `__newRealm` made) a window of its own (ADR-0070):
/// its natives, its `__host` bound to the host's realm `key`, `__world`
/// set to `world` (what the realms of the page share), then the Intl stub
/// and the prelude run in it. Returns true; an exception propagates.
fn boot_realm(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    let Some(shared) = scope.get_slot::<Rc<Shared>>().cloned() else { return };
    let target = args.get(0);
    let realm = shared.realms.borrow().iter().map(|r| v8::Local::new(scope, r)).find(|c| c.global(scope).strict_equals(target));
    let Some(realm) = realm else { return };
    let key = args.get(1).uint32_value(scope).unwrap_or(0);
    let world = args.get(2);
    let scope = &mut v8::ContextScope::new(scope, realm);
    let global = realm.global(scope);
    if !install_natives(scope, global, key) {
        return;
    }
    let Some(name) = v8::String::new(scope, "__world") else { return };
    global.set(scope, name.into(), world);
    for (source, name) in [(crate::INTL_STUB, "chrominos:intl-stub.js"), (crate::PRELUDE, "chrominos:prelude.js")] {
        let (Some(code), Some(name)) = (v8::String::new(scope, source), v8::String::new(scope, name)) else { return };
        let origin = v8::ScriptOrigin::new(scope, name.into(), 0, 0, false, 0, None, false, false, false, None);
        if v8::Script::compile(scope, code, Some(&origin)).and_then(|script| script.run(scope)).is_none() {
            return;
        }
    }
    rv.set(v8::Boolean::new(scope, true).into());
}

/// `__realmCall(global, f, ...args)`: calls `f` with the realm whose
/// global object is `global` entered, as the embedder enters a window's
/// realm to run its tasks (a frame's timers, ADR-0070). Returns what `f`
/// returns; an exception propagates.
fn realm_call(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    let Some(shared) = scope.get_slot::<Rc<Shared>>().cloned() else { return };
    let target = args.get(0);
    let realm = shared.realms.borrow().iter().map(|r| v8::Local::new(scope, r)).find(|c| c.global(scope).strict_equals(target));
    let (Some(realm), Ok(f)) = (realm, v8::Local::<v8::Function>::try_from(args.get(1))) else { return };
    let rest: Vec<v8::Local<'_, v8::Value>> = (2..args.length()).map(|i| args.get(i)).collect();
    let scope = &mut v8::ContextScope::new(scope, realm);
    let recv = v8::undefined(scope).into();
    if let Some(v) = f.call(scope, recv, &rest) {
        rv.set(v);
    }
}

/// `__callCatching(f, this, args, box)`: calls `f` as `this` with the
/// array `args` and returns what it returns. What it throws is caught and
/// put in `box` (`threw`, `error`, and where V8's message has the throw:
/// `file`, `line`, `column`), so that an uncaught error a callback threw
/// is reported with the place of its `throw` (HTML §8.1.4.6 "report an
/// exception": `ErrorEvent`'s `filename`, `lineno` and `colno`), not where
/// the `Error` was made. A terminated run stays terminated.
fn call_catching(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    let (Ok(f), Ok(out)) = (v8::Local::<v8::Function>::try_from(args.get(0)), v8::Local::<v8::Object>::try_from(args.get(3))) else { return };
    let recv = args.get(1);
    let list: Vec<v8::Local<'_, v8::Value>> = match v8::Local::<v8::Array>::try_from(args.get(2)) {
        Ok(a) => (0..a.length()).filter_map(|i| a.get_index(scope, i)).collect(),
        Err(_) => Vec::new(),
    };
    v8::tc_scope!(let tc, scope);
    if let Some(v) = f.call(tc, recv, &list) {
        rv.set(v);
        return;
    }
    catch_into(tc, out);
}

/// What a `TryCatch` caught, into `out` as `__callCatching` puts it; a
/// termination is thrown on.
fn catch_into(tc: &mut v8::PinnedRef<'_, v8::TryCatch<'_, '_, v8::HandleScope<'_>>>, out: v8::Local<'_, v8::Object>) {
    if tc.has_terminated() || !tc.can_continue() {
        tc.rethrow();
        return;
    }
    let error = tc.exception().unwrap_or_else(|| v8::undefined(tc).into());
    let place = thrown_at(tc);
    tc.reset();
    let set = |tc: &mut v8::PinnedRef<'_, v8::TryCatch<'_, '_, v8::HandleScope<'_>>>, k: &str, v: v8::Local<'_, v8::Value>| {
        if let Some(key) = v8::String::new(tc, k) {
            out.set(tc, key.into(), v);
        }
    };
    let yes = v8::Boolean::new(tc, true).into();
    set(tc, "threw", yes);
    set(tc, "error", error);
    if let Some((file, line, column)) = place {
        let file = v8::String::new(tc, &file).map_or_else(|| v8::undefined(tc).into(), Into::into);
        set(tc, "file", file);
        #[allow(clippy::cast_precision_loss)]
        let (line, column) = (v8::Number::new(tc, line as f64).into(), v8::Number::new(tc, column as f64).into());
        set(tc, "line", line);
        set(tc, "column", column);
    }
}

/// Where the exception a `TryCatch` holds was thrown, from V8's message:
/// the script's name (empty for code `eval` ran), its line and column
/// (1-based).
fn thrown_at(tc: &v8::PinnedRef<'_, v8::TryCatch<'_, '_, v8::HandleScope<'_>>>) -> Option<(String, usize, usize)> {
    tc.message().map(|m| {
        let file = m.get_script_resource_name(tc).filter(|n| n.is_string()).map(|n| n.to_rust_string_lossy(tc)).unwrap_or_default();
        (file, m.get_line_number(tc).unwrap_or(0), m.get_start_column() + 1)
    })
}

/// `__withIncumbent(f, name, length)`: a native function `name` that
/// calls `f(incumbent, ...args)` on its receiver, `incumbent` being the
/// global object of the realm of the script that called it (HTML §8.1.4.4
/// "incumbent settings object"; V8's incumbent context is the caller's
/// when the callee is native code): `postMessage`'s `source` is the
/// caller's window, also when a page's code calls another window's.
fn with_incumbent(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    let Ok(f) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let name = args.get(1).to_string(scope);
    let length = args.get(2).int32_value(scope).unwrap_or(0);
    let Some(native) = v8::Function::builder(incumbent_call).data(f.into()).length(length).build(scope) else { return };
    if let Some(name) = name {
        native.set_name(name);
    }
    rv.set(native.into());
}

/// A function `__withIncumbent` made, called.
fn incumbent_call(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    let Ok(f) = v8::Local::<v8::Function>::try_from(args.data()) else { return };
    let incumbent = incumbent_context(scope).unwrap_or_else(|| scope.get_current_context());
    let mut list = vec![incumbent.global(scope).into()];
    list.extend((0..args.length()).map(|i| args.get(i)));
    if let Some(v) = f.call(scope, args.this().into(), &list) {
        rv.set(v);
    }
}

/// `v8::Isolate::GetIncumbentContext()`, which the crate does not wrap:
/// the C++ method is called by its symbol, as `new_html_dda` does. A
/// `Local` is one pointer to its handle, returned in a register.
#[allow(unsafe_code)]
fn incumbent_context<'s>(scope: &v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Context>> {
    unsafe extern "C" {
        /// `v8::Local<v8::Context> v8::Isolate::GetIncumbentContext()`.
        #[link_name = "_ZN2v87Isolate19GetIncumbentContextEv"]
        fn get_incumbent_context(this: *mut std::ffi::c_void) -> *const v8::Context;
    }
    // SAFETY: `UnsafeRawIsolatePtr` is a transparent `*mut` to the C++
    // isolate, the method's `this`; the handle it returns is made in the
    // current handle scope, which `'s` is.
    unsafe {
        let isolate: *mut std::ffi::c_void = std::mem::transmute(scope.as_raw_isolate_ptr());
        let ptr = get_incumbent_context(isolate);
        std::ptr::NonNull::new(ptr.cast_mut()).map(|nn| std::mem::transmute::<std::ptr::NonNull<v8::Context>, v8::Local<'s, v8::Context>>(nn))
    }
}

/// `__setStackFormatter(f, report)`: the current realm's errors get their
/// `stack` from `f(error, callSites)` (see `prepare_stack`), and what a
/// script the embedder runs in it throws goes to `report(error, file,
/// line, column)` (see `eval_script`).
fn set_stack_formatter(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_>) {
    let Some(shared) = scope.get_slot::<Rc<Shared>>().cloned() else { return };
    let Ok(f) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let report = v8::Local::<v8::Function>::try_from(args.get(1)).ok().map(|r| v8::Global::new(scope, r));
    let f = v8::Global::new(scope, f);
    shared.embed(scope, |e| {
        e.formatter = Some(f);
        e.reporter = report;
    });
}

/// `__lazyProperty(object, name, enumerable, make)`: defines a data
/// property whose value `make()` gives when it is first looked at, as
/// Blink installs interface objects.
fn lazy_property(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_>) {
    let (Ok(object), Ok(name)) = (v8::Local::<v8::Object>::try_from(args.get(0)), v8::Local::<v8::Name>::try_from(args.get(1))) else { return };
    let attributes = if args.get(2).is_true() { v8::PropertyAttribute::NONE } else { v8::PropertyAttribute::DONT_ENUM };
    object.set_lazy_data_property_with_data(scope, name, make_lazy, args.get(3), attributes, v8::SideEffectType::HasSideEffect, v8::SideEffectType::HasSideEffect);
}

fn make_lazy<'s>(scope: &mut v8::PinScope<'s, '_>, _name: v8::Local<'s, v8::Name>, args: v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(make) = v8::Local::<v8::Function>::try_from(args.data()) else { return };
    let receiver = v8::undefined(scope).into();
    if let Some(value) = make.call(scope, receiver, &[]) {
        rv.set(value);
    }
}

/// `__setHooks(hooks, frames)`: the object whose functions the embedder
/// calls in the current realm (`eval_hook`, `__rejection`), which no
/// script can reach, and `frames(index)`, the window of a child frame, or
/// the number of them when called with nothing (see `window_class`).
fn set_hooks(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_>) {
    let Some(shared) = scope.get_slot::<Rc<Shared>>().cloned() else { return };
    let hooks = v8::Local::<v8::Object>::try_from(args.get(0)).ok().map(|o| v8::Global::new(scope, o));
    let frames = v8::Local::<v8::Function>::try_from(args.get(1)).ok().map(|f| v8::Global::new(scope, f));
    shared.embed(scope, |e| {
        e.hooks = hooks;
        e.frames = frames;
    });
}

/// V8's stack trace callback: an error's `stack` (and
/// `Error.captureStackTrace`'s) from the formatter of the error's realm,
/// which leaves out the call sites of Chrominos's own scripts (the
/// prelude's, as Blink's bindings are native code with no frames of their
/// own) and honours a page's `Error.prepareStackTrace`. A realm without
/// one formats as V8 does.
fn prepare_stack<'s>(scope: &mut v8::PinScope<'s, '_>, error: v8::Local<'s, v8::Value>, sites: v8::Local<'s, v8::Array>) -> v8::Local<'s, v8::Value> {
    let context = scope.get_current_context();
    let formatter = scope.get_slot::<Rc<Shared>>().cloned().and_then(|shared| shared.embedded(scope, context, |e| e.formatter.as_ref()));
    if let Some(f) = formatter {
        let recv = v8::undefined(scope).into();
        if let Some(v) = f.call(scope, recv, &[error, sites.into()]) {
            return v;
        }
    }
    let mut text = error.to_string(scope).map_or_else(|| "<error>".to_owned(), |s| s.to_rust_string_lossy(scope));
    for i in 0..sites.length() {
        if let Some(site) = sites.get_index(scope, i).and_then(|s| s.to_string(scope)) {
            text.push_str("\n    at ");
            text.push_str(&site.to_rust_string_lossy(scope));
        }
    }
    v8::String::new(scope, &text).map_or_else(|| v8::undefined(scope).into(), Into::into)
}

/// `__dropRealm(global)`: forgets the realm whose global object is
/// `global` (a removed frame's window, ADR-0070), so it no longer counts
/// against the page's limit; script that holds its objects keeps them.
fn drop_realm(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_>) {
    let Some(shared) = scope.get_slot::<Rc<Shared>>().cloned() else { return };
    let target = args.get(0);
    let mut realms = shared.realms.borrow_mut();
    if let Some(i) = realms.iter().position(|r| v8::Local::new(scope, r).global(scope).strict_equals(target)) {
        let context = realms.remove(i);
        shared.unembed(scope, v8::Local::new(scope, &context));
    }
}

/// `__incumbent()`: the global object of the realm whose script the
/// embedder last entered (HTML's incumbent settings object, as near as
/// V8's API gives it): a `postMessage` event's `source`.
fn incumbent(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    let context = scope.get_entered_or_microtask_context();
    rv.set(context.global(scope).into());
}

/// `__newHTMLDDA(prototype, call)`: an object with the [[IsHTMLDDA]]
/// internal slot (ECMA-262 Annex B.3.6), which `document.all` has in
/// browsers: `typeof` says "undefined", it converts to `false` and
/// `== null` holds, yet it is not `undefined`. Calling it calls `call`;
/// everything else it gets from `prototype` (the prelude's proxy).
///
/// V8 calls such objects undetectable and makes them from a template
/// marked so. The crate does not wrap `ObjectTemplate::MarkAsUndetectable`,
/// so the C++ method is called by its symbol.
#[allow(unsafe_code)]
fn new_html_dda(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    unsafe extern "C" {
        /// `void v8::ObjectTemplate::MarkAsUndetectable()`, by its
        /// Itanium C++ ABI name (the ABI of every target the crate's
        /// prebuilt library exists for but Windows).
        #[link_name = "_ZN2v814ObjectTemplate18MarkAsUndetectableEv"]
        fn mark_as_undetectable(this: *const v8::ObjectTemplate);
    }
    let template = v8::ObjectTemplate::new(scope);
    // V8 requires an undetectable object to be callable.
    template.set_call_as_function_handler(html_dda_call, Some(args.get(1)));
    // SAFETY: a `Local` points at what C++ sees as the `ObjectTemplate*`
    // of the handle (the crate passes `&*local` to its own bindings the
    // same way), and in the Itanium ABI a member function takes `this`
    // as its first argument. The template is live, held by `scope`; the
    // call sets a flag on it and keeps nothing.
    unsafe { mark_as_undetectable(&raw const *template) };
    let Some(object) = template.new_instance(scope) else { return };
    object.set_prototype(scope, args.get(0));
    rv.set(object.into());
}

/// `__newNamedProperties(prototype, lookup)`: Window's named properties
/// object (Web IDL §3.7.4, ADR-0063), made as Blink makes it, with a V8
/// named-property interceptor: `lookup(name)` gives the visible named
/// property or `undefined`. A JS Proxy there would answer every store
/// through the chain, so V8 would never see an unresolvable reference and
/// a strict-mode assignment to an undeclared name would define it instead
/// of throwing a `ReferenceError`; an interceptor that declines lets the
/// lookup go on and fail as it should.
///
/// The object's prototype is immutable and it has no own properties of
/// its own but `Symbol.toStringTag` (Chrome's `[object WindowProperties]`).
fn new_named_properties(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    let (Ok(prototype), Ok(lookup)) = (v8::Local::<v8::Object>::try_from(args.get(0)), v8::Local::<v8::Function>::try_from(args.get(1))) else { return };
    let class = v8::FunctionTemplate::new_without_callback(scope);
    let template = class.instance_template(scope);
    template.set_named_property_handler(
        v8::NamedPropertyHandlerConfiguration::new()
            .getter(named_get)
            .query(named_query)
            .descriptor(named_descriptor)
            .deleter(named_delete)
            .definer(named_define)
            .data(lookup.into())
            .flags(v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS),
    );
    template.set_immutable_proto();
    let (Some(tag), Some(name)) = (v8::String::new(scope, "WindowProperties"), v8::String::new(scope, "prototype")) else { return };
    let key = v8::Symbol::get_to_string_tag(scope);
    template.set_with_attr(key.into(), tag.into(), v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM);
    // The prototype comes from the constructor's `prototype` when the
    // first instance is made: an immutable one cannot be set afterwards.
    let Some(constructor) = class.get_function(scope) else { return };
    constructor.set(scope, name.into(), prototype.into());
    let Some(object) = template.new_instance(scope) else { return };
    rv.set(object.into());
}

/// `lookup(key)` of a named properties object: the visible named
/// property, if any.
fn named_lookup<'s>(scope: &mut v8::PinScope<'s, '_>, key: v8::Local<'s, v8::Value>, args: &v8::PropertyCallbackArguments<'s>) -> Option<v8::Local<'s, v8::Value>> {
    let lookup = v8::Local::<v8::Function>::try_from(args.data()).ok()?;
    let receiver = v8::undefined(scope).into();
    lookup.call(scope, receiver, &[key]).filter(|v| !v.is_undefined())
}

fn lookup_get<'s>(scope: &mut v8::PinScope<'s, '_>, key: v8::Local<'s, v8::Value>, args: &v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Value>) -> v8::Intercepted {
    match named_lookup(scope, key, args) {
        Some(value) => {
            rv.set(value);
            v8::Intercepted::kYes
        }
        None => v8::Intercepted::kNo,
    }
}

/// Named properties are writable, configurable and not enumerable.
fn lookup_query<'s>(scope: &mut v8::PinScope<'s, '_>, key: v8::Local<'s, v8::Value>, args: &v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Integer>) -> v8::Intercepted {
    if named_lookup(scope, key, args).is_none() {
        return v8::Intercepted::kNo;
    }
    rv.set_int32(2); // DontEnum
    v8::Intercepted::kYes
}

/// A configurable data property's descriptor object.
fn descriptor<'s>(scope: &mut v8::PinScope<'s, '_>, value: v8::Local<'s, v8::Value>, writable: bool, enumerable: bool) -> Option<v8::Local<'s, v8::Object>> {
    let descriptor = v8::Object::new(scope);
    let flag = |scope: &mut v8::PinScope<'s, '_>, b: bool| v8::Boolean::new(scope, b).into();
    let (w, e, c) = (flag(scope, writable), flag(scope, enumerable), flag(scope, true));
    for (k, v) in [("value", value), ("writable", w), ("enumerable", e), ("configurable", c)] {
        let k = v8::String::new(scope, k)?;
        descriptor.set(scope, k.into(), v);
    }
    Some(descriptor)
}

fn lookup_descriptor<'s>(scope: &mut v8::PinScope<'s, '_>, key: v8::Local<'s, v8::Value>, args: &v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Value>) -> v8::Intercepted {
    let Some(value) = named_lookup(scope, key, args) else { return v8::Intercepted::kNo };
    let Some(descriptor) = descriptor(scope, value, true, false) else { return v8::Intercepted::kNo };
    rv.set(descriptor.into());
    v8::Intercepted::kYes
}

/// A visible named property cannot be deleted (Web IDL §3.7.4.4).
fn lookup_delete<'s>(scope: &mut v8::PinScope<'s, '_>, key: v8::Local<'s, v8::Value>, args: &v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Boolean>) -> v8::Intercepted {
    if named_lookup(scope, key, args).is_none() {
        return v8::Intercepted::kNo;
    }
    rv.set_bool(false);
    v8::Intercepted::kYes
}

/// Nothing can be defined on the object (Web IDL §3.7.4.3).
fn refuse_define<'s>(scope: &mut v8::PinScope<'s, '_>, key: v8::Local<'s, v8::Value>, args: &v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Boolean>) -> v8::Intercepted {
    if args.should_throw_on_error() {
        let name = key.to_rust_string_lossy(scope);
        let Some(message) = v8::String::new(scope, &format!("Cannot define property {name}, object is not extensible")) else { return v8::Intercepted::kYes };
        let error = v8::Exception::type_error(scope, message);
        scope.throw_exception(error);
        return v8::Intercepted::kYes;
    }
    rv.set_bool(false);
    v8::Intercepted::kYes
}

fn named_get<'s>(scope: &mut v8::PinScope<'s, '_>, key: v8::Local<'s, v8::Name>, args: v8::PropertyCallbackArguments<'s>, rv: v8::ReturnValue<'_, v8::Value>) -> v8::Intercepted {
    lookup_get(scope, key.into(), &args, rv)
}
fn named_query<'s>(scope: &mut v8::PinScope<'s, '_>, key: v8::Local<'s, v8::Name>, args: v8::PropertyCallbackArguments<'s>, rv: v8::ReturnValue<'_, v8::Integer>) -> v8::Intercepted {
    lookup_query(scope, key.into(), &args, rv)
}
fn named_descriptor<'s>(scope: &mut v8::PinScope<'s, '_>, key: v8::Local<'s, v8::Name>, args: v8::PropertyCallbackArguments<'s>, rv: v8::ReturnValue<'_, v8::Value>) -> v8::Intercepted {
    lookup_descriptor(scope, key.into(), &args, rv)
}
fn named_delete<'s>(scope: &mut v8::PinScope<'s, '_>, key: v8::Local<'s, v8::Name>, args: v8::PropertyCallbackArguments<'s>, rv: v8::ReturnValue<'_, v8::Boolean>) -> v8::Intercepted {
    lookup_delete(scope, key.into(), &args, rv)
}
fn named_define<'s>(scope: &mut v8::PinScope<'s, '_>, key: v8::Local<'s, v8::Name>, _desc: &v8::PropertyDescriptor, args: v8::PropertyCallbackArguments<'s>, rv: v8::ReturnValue<'_, v8::Boolean>) -> v8::Intercepted {
    refuse_define(scope, key.into(), &args, rv)
}
/// The class of window objects, as Blink makes it: the prototype of an
/// instance cannot be changed (Web IDL §3.7.1 "immutable prototype
/// exotic object"), and child frames' windows are its own properties by
/// index, before all others (HTML §7.2.3 `WindowProxy`'s internal
/// methods), which script can neither set, define nor delete. Messages
/// are Chrome's.
fn window_class<'s>(scope: &v8::PinScope<'s, '_, ()>) -> v8::Local<'s, v8::FunctionTemplate> {
    let class = v8::FunctionTemplate::new(scope, illegal_constructor);
    if let Some(name) = v8::String::new(scope, "Window") {
        class.set_class_name(name);
    }
    let template = class.instance_template(scope);
    template.set_immutable_proto();
    template.set_indexed_property_handler(
        v8::IndexedPropertyHandlerConfiguration::new()
            .getter(frame_get)
            .setter(frame_set)
            .query(frame_query)
            .descriptor(frame_descriptor)
            .deleter(frame_delete)
            .enumerator(frame_enumerate)
            .definer(frame_define),
    );
    class
}

fn illegal_constructor(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_>) {
    let error = type_error(scope, "Failed to construct 'Window': Illegal constructor");
    scope.throw_exception(error);
}

/// `frames(...args)` of the realm whose window `args.holder()` is.
fn child_frame<'s>(scope: &mut v8::PinScope<'s, '_>, args: &v8::PropertyCallbackArguments<'s>, index: Option<u32>) -> Option<v8::Local<'s, v8::Value>> {
    let shared = scope.get_slot::<Rc<Shared>>().cloned()?;
    let context = args.holder().get_creation_context(scope)?;
    let frames = shared.embedded(scope, context, |e| e.frames.as_ref())?;
    let receiver = v8::undefined(scope).into();
    let index = index.map(|i| v8::Integer::new_from_unsigned(scope, i).into());
    frames.call(scope, receiver, index.as_slice()).filter(|v| !v.is_undefined())
}

fn frame_get<'s>(scope: &mut v8::PinScope<'s, '_>, index: u32, args: v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Value>) -> v8::Intercepted {
    let Some(frame) = child_frame(scope, &args, Some(index)) else { return v8::Intercepted::kNo };
    rv.set(frame);
    v8::Intercepted::kYes
}

fn frame_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    _value: v8::Local<'s, v8::Value>,
    args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<'_, v8::Boolean>,
) -> v8::Intercepted {
    if args.should_throw_on_error() {
        let error = type_error(scope, &format!("Failed to set an indexed property [{index}] on 'Window': Indexed property setter is not supported."));
        scope.throw_exception(error);
    }
    v8::Intercepted::kYes
}

/// Read-only, enumerable and configurable.
fn frame_query<'s>(scope: &mut v8::PinScope<'s, '_>, index: u32, args: v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Integer>) -> v8::Intercepted {
    if child_frame(scope, &args, Some(index)).is_none() {
        return v8::Intercepted::kNo;
    }
    rv.set_int32(1); // ReadOnly
    v8::Intercepted::kYes
}

fn frame_descriptor<'s>(scope: &mut v8::PinScope<'s, '_>, index: u32, args: v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Value>) -> v8::Intercepted {
    let Some(frame) = child_frame(scope, &args, Some(index)) else { return v8::Intercepted::kNo };
    let Some(descriptor) = descriptor(scope, frame, false, true) else { return v8::Intercepted::kNo };
    rv.set(descriptor.into());
    v8::Intercepted::kYes
}

fn frame_delete<'s>(scope: &mut v8::PinScope<'s, '_>, index: u32, args: v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Boolean>) -> v8::Intercepted {
    if child_frame(scope, &args, Some(index)).is_none() {
        return v8::Intercepted::kNo;
    }
    if args.should_throw_on_error() {
        let error = type_error(scope, &format!("Failed to delete an indexed property [{index}] on 'Window': Index property deleter is not supported."));
        scope.throw_exception(error);
        return v8::Intercepted::kYes;
    }
    rv.set_bool(false);
    v8::Intercepted::kYes
}

fn frame_enumerate<'s>(scope: &mut v8::PinScope<'s, '_>, args: v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<'_, v8::Array>) {
    let count = child_frame(scope, &args, None).and_then(|v| v.uint32_value(scope)).unwrap_or(0);
    let indices: Vec<v8::Local<'_, v8::Value>> = (0..count).map(|i| v8::Integer::new_from_unsigned(scope, i).into()).collect();
    rv.set(v8::Array::new_with_elements(scope, &indices));
}

/// As in Chrome, `Reflect.defineProperty` says it did.
fn frame_define<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    _desc: &v8::PropertyDescriptor,
    args: v8::PropertyCallbackArguments<'s>,
    _rv: v8::ReturnValue<'_, v8::Boolean>,
) -> v8::Intercepted {
    if args.should_throw_on_error() {
        let error = type_error(scope, &format!("Failed to set an indexed property [{index}] on 'Window': Index property setter is not supported."));
        scope.throw_exception(error);
    }
    v8::Intercepted::kYes
}

/// A call of `document.all(key)`: the function given to `__newHTMLDDA`.
fn html_dda_call(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    let Ok(call) = v8::Local::<v8::Function>::try_from(args.data()) else { return };
    let values: Vec<v8::Local<'_, v8::Value>> = (0..args.length()).map(|i| args.get(i)).collect();
    let receiver = v8::undefined(scope).into();
    if let Some(result) = call.call(scope, receiver, &values) {
        rv.set(result);
    }
}

/// Calls `__rejection(promise, reason, text)` of the realm `promise` was
/// made in (the prelude's hook: `unhandledrejection` at that window, as a
/// task, and the console's line if no listener cancels it); returns
/// whether the realm took the rejection.
fn notify_rejection(scope: &mut v8::PinScope<'_, '_>, promise: &v8::Global<v8::Promise>, text: &str) -> bool {
    let promise = v8::Local::new(scope, promise);
    let Some(context) = promise.get_creation_context(scope) else { return false };
    let scope = &mut v8::ContextScope::new(scope, context);
    let global = context.global(scope);
    let Some(shared) = scope.get_slot::<Rc<Shared>>().cloned() else { return false };
    let Some(hooks) = shared.embedded(scope, context, |e| e.hooks.as_ref()) else { return false };
    let Some(name) = v8::String::new(scope, "__rejection") else { return false };
    let Some(hook) = hooks.get(scope, name.into()).and_then(|f| v8::Local::<v8::Function>::try_from(f).ok()) else { return false };
    let reason = promise.result(scope);
    let Some(text) = v8::String::new(scope, text) else { return false };
    let receiver = global.into();
    hook.call(scope, receiver, &[promise.into(), reason, text.into()]).is_some_and(|v| v.is_true())
}

/// V8 tells of a promise rejected with no handler, and of a handler added
/// to one later.
#[allow(unsafe_code)]
extern "C" fn on_rejection(message: v8::PromiseRejectMessage<'_>) {
    // SAFETY: `callback_scope!` must be given the argument of the callback
    // V8 is calling right now, on its thread, which `message` is; the
    // scope lives no longer than this call.
    v8::callback_scope!(unsafe scope, &message);
    let Some(shared) = scope.get_slot::<Rc<Shared>>().cloned() else { return };
    let promise = message.get_promise();
    match message.get_event() {
        v8::PromiseRejectEvent::PromiseRejectWithNoHandler => {
            let text = message.get_value().map_or_else(|| "Uncaught undefined".to_owned(), |v| describe(scope, v).0);
            shared.rejections.borrow_mut().push((v8::Global::new(scope, promise), text));
        }
        v8::PromiseRejectEvent::PromiseHandlerAddedAfterReject => {
            shared.rejections.borrow_mut().retain(|(p, _)| *p != promise);
        }
        _ => {}
    }
}

/// A `TypeError` with `message`.
fn type_error<'s>(scope: &v8::PinScope<'s, '_>, message: &str) -> v8::Local<'s, v8::Value> {
    let m = v8::String::new(scope, message).unwrap_or_else(|| v8::String::empty(scope));
    v8::Exception::type_error(scope, m)
}

/// Whether import attributes (`stride` entries each: key, value and, for
/// static imports, a source offset) say `type: 'json'`.
fn json_type(scope: &v8::PinScope<'_, '_>, attributes: v8::Local<'_, v8::FixedArray>, stride: usize) -> bool {
    let text = |i: usize| {
        let data = attributes.get(scope, i)?;
        let value = v8::Local::<v8::Value>::try_from(data).ok()?;
        Some(value.to_rust_string_lossy(scope))
    };
    (0..attributes.length() / stride).any(|i| text(i * stride).as_deref() == Some("type") && text(i * stride + 1).as_deref() == Some("json"))
}

/// The URL of a module this engine compiled.
fn module_url(shared: &Shared, module: v8::Local<'_, v8::Module>) -> Option<String> {
    let map = shared.modules.borrow();
    map.urls.get(&module.get_identity_hash().get())?.iter().find(|(m, _)| *m == module).map(|(_, url)| url.clone())
}

/// Compiles a module script with `url` as its URL, remembering the URL
/// (not putting it in the module map: inline module scripts are not).
fn compile_module<'s>(scope: &v8::PinScope<'s, '_>, shared: &Shared, url: &str, text: &str) -> Option<v8::Local<'s, v8::Module>> {
    let code = v8::String::new(scope, text)?;
    let resource = v8::String::new(scope, url)?;
    let origin = v8::ScriptOrigin::new(scope, resource.into(), 0, 0, false, 0, None, false, false, true, None);
    let mut source = v8::script_compiler::Source::new(code, Some(&origin));
    let module = v8::script_compiler::compile_module(scope, &mut source)?;
    let hash = module.get_identity_hash().get();
    shared.modules.borrow_mut().urls.entry(hash).or_default().push((v8::Global::new(scope, module), url.to_owned()));
    Some(module)
}

/// The module at `url` from the module map, else fetched and compiled
/// into it. A JSON module becomes a module whose default export is the
/// parsed value.
fn load_module<'s>(scope: &v8::PinScope<'s, '_>, shared: &Shared, url: &str, json: bool) -> Result<v8::Local<'s, v8::Module>, LoadError> {
    // Each realm has a module map of its own (HTML §8.1.5: a module map
    // per global): its modules are its context's.
    let context = scope.get_current_context().global(scope).get_identity_hash().get();
    let key = if json { format!("{context}:json:{url}") } else { format!("{context}:{url}") };
    if let Some(m) = shared.modules.borrow().by_key.get(&key) {
        return Ok(v8::Local::new(scope, m));
    }
    // Waiting for the network is not script time.
    shared.watch.deadline.store(u64::MAX, Ordering::Relaxed);
    let fetched = shared.module_host.borrow_mut().as_mut().map_or_else(|| Err(format!("Failed to load module script {url}")), |h| h.fetch(url, json));
    shared.watch.set(shared.deadline.get());
    let text = fetched.map_err(LoadError::Fetch)?;
    let text = if json {
        if let Err(e) = serde_json::from_str::<serde_json::Value>(&text) {
            let m = v8::String::new(scope, &format!("Failed to parse JSON module {url}: {e}")).unwrap_or_else(|| v8::String::empty(scope));
            let e = v8::Exception::syntax_error(scope, m);
            scope.throw_exception(e);
            return Err(LoadError::Thrown);
        }
        format!("export default JSON.parse({});", serde_json::Value::String(text))
    } else {
        text
    };
    let module = compile_module(scope, shared, url, &text).ok_or(LoadError::Thrown)?;
    shared.modules.borrow_mut().by_key.insert(key, v8::Global::new(scope, module));
    Ok(module)
}

/// V8 asks for the module an `import` names while linking a graph.
fn resolve_module<'s>(
    context: v8::Local<'s, v8::Context>,
    specifier: v8::Local<'s, v8::String>,
    attributes: v8::Local<'s, v8::FixedArray>,
    referrer: v8::Local<'s, v8::Module>,
) -> Option<v8::Local<'s, v8::Module>> {
    // SAFETY: V8 calls this on its thread while linking, in `context`.
    #[allow(unsafe_code)]
    {
        v8::callback_scope!(unsafe scope, context);
        let shared = scope.get_slot::<Rc<Shared>>().cloned()?;
        let specifier = specifier.to_rust_string_lossy(scope);
        let json = json_type(scope, attributes, 3);
        let referrer = module_url(&shared, referrer).unwrap_or_default();
        let resolved = shared.module_host.borrow_mut().as_mut().map(|h| h.resolve(&referrer, &specifier));
        let url = match resolved {
            Some(Ok(url)) => url,
            Some(Err(message)) => {
                let e = type_error(scope, &message);
                scope.throw_exception(e);
                return None;
            }
            None => return None,
        };
        match load_module(scope, &shared, &url, json) {
            Ok(m) => Some(m),
            Err(LoadError::Fetch(message)) => {
                *shared.fetch_failed.borrow_mut() = Some(message);
                let e = type_error(scope, &format!("Failed to fetch dynamically imported module: {url}"));
                scope.throw_exception(e);
                None
            }
            Err(LoadError::Thrown) => None,
        }
    }
}

/// `import(specifier)`: a promise rejected at once if the specifier
/// resolves to nothing, else settled once the module graph is fetched and
/// evaluated ([`start_import`], from `run_imports`).
fn import_dynamically<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _options: v8::Local<'s, v8::Data>,
    resource: v8::Local<'s, v8::Value>,
    specifier: v8::Local<'s, v8::String>,
    attributes: v8::Local<'s, v8::FixedArray>,
) -> Option<v8::Local<'s, v8::Promise>> {
    let shared = scope.get_slot::<Rc<Shared>>().cloned()?;
    let resolver = v8::PromiseResolver::new(scope)?;
    let promise = resolver.get_promise(scope);
    let (referrer, specifier) = (resource.to_rust_string_lossy(scope), specifier.to_rust_string_lossy(scope));
    let resolved = shared.module_host.borrow_mut().as_mut().map(|h| h.resolve(&referrer, &specifier));
    match resolved {
        Some(Ok(url)) => {
            let json = json_type(scope, attributes, 2);
            shared.imports.borrow_mut().push(DynamicImport { resolver: v8::Global::new(scope, resolver), url, json });
        }
        _ => {
            let e = type_error(scope, &format!("Failed to resolve module specifier '{specifier}'"));
            resolver.reject(scope, e);
        }
    }
    Some(promise)
}

/// HTML §8.1.5.5 "HostLoadImportedModule" for `import()`: fetches, links
/// and evaluates the graph, giving a promise of the module's namespace.
/// `Err(Some)` is a `TypeError` to reject with; `Err(None)`, an exception
/// pending in `scope`.
fn start_import<'s>(scope: &mut v8::PinScope<'s, '_>, shared: &Shared, import: &DynamicImport) -> Result<v8::Local<'s, v8::Value>, Option<String>> {
    let url = &import.url;
    let fetch_error = || Some(format!("Failed to fetch dynamically imported module: {url}"));
    let module = match load_module(scope, shared, url, import.json) {
        Ok(m) => m,
        Err(LoadError::Fetch(_)) => return Err(fetch_error()),
        Err(LoadError::Thrown) => return Err(None),
    };
    if module.get_status() == v8::ModuleStatus::Errored {
        let e = module.get_exception();
        scope.throw_exception(e);
        return Err(None);
    }
    *shared.fetch_failed.borrow_mut() = None;
    let linked = module.instantiate_module(scope, resolve_module) == Some(true);
    if shared.fetch_failed.borrow_mut().take().is_some() {
        return Err(fetch_error());
    }
    if !linked {
        return Err(None);
    }
    let evaluated = module.evaluate(scope).ok_or(None)?;
    let evaluated = v8::Local::<v8::Promise>::try_from(evaluated).map_err(|_| None)?;
    let namespace = module.get_module_namespace();
    // A graph already evaluated gives its namespace without waiting.
    if evaluated.state() == v8::PromiseState::Fulfilled {
        return Ok(namespace);
    }
    let give = v8::Function::builder(return_data).data(namespace).build(scope).ok_or(None)?;
    evaluated.then(scope, give).map(Into::into).ok_or(None)
}

/// A function returning its data (the module namespace `import()` gives).
fn return_data(_scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    rv.set(args.data());
}

/// HTML §8.1.5.5 "HostGetImportMetaProperties": `import.meta.url` and
/// `import.meta.resolve`.
#[allow(unsafe_code)]
extern "C" fn init_import_meta(context: v8::Local<'_, v8::Context>, module: v8::Local<'_, v8::Module>, meta: v8::Local<'_, v8::Object>) {
    // SAFETY: V8 calls this on its thread, in `context`, while it runs
    // the module's code.
    v8::callback_scope!(unsafe scope, context);
    v8::scope!(let scope, scope);
    let Some(shared) = scope.get_slot::<Rc<Shared>>().cloned() else { return };
    let Some(url) = module_url(&shared, module) else { return };
    let (Some(url_key), Some(resolve_key), Some(url)) = (v8::String::new(scope, "url"), v8::String::new(scope, "resolve"), v8::String::new(scope, &url)) else { return };
    meta.create_data_property(scope, url_key.into(), url.into());
    if let Some(resolve) = v8::Function::builder(meta_resolve).data(url.into()).length(1).build(scope) {
        let name = v8::String::new(scope, "resolve");
        if let Some(name) = name {
            resolve.set_name(name);
        }
        meta.create_data_property(scope, resolve_key.into(), resolve.into());
    }
}

/// `import.meta.resolve(specifier)`: the URL the module would import.
fn meta_resolve(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_>) {
    let Some(shared) = scope.get_slot::<Rc<Shared>>().cloned() else { return };
    let base = args.data().to_rust_string_lossy(scope);
    let Some(specifier) = args.get(0).to_string(scope) else { return };
    let specifier = specifier.to_rust_string_lossy(scope);
    let resolved = shared.module_host.borrow_mut().as_mut().map(|h| h.resolve(&base, &specifier));
    match resolved {
        Some(Ok(url)) => {
            if let Some(s) = v8::String::new(scope, &url) {
                rv.set(s.into());
            }
        }
        Some(Err(message)) => {
            let e = type_error(scope, &message);
            scope.throw_exception(e);
        }
        None => {}
    }
}

fn to_host(scope: &v8::PinScope<'_, '_>, v: v8::Local<'_, v8::Value>) -> HostValue {
    if v.is_null() {
        HostValue::Null
    } else if v.is_boolean() {
        HostValue::Bool(v.is_true())
    } else if v.is_number() {
        HostValue::Number(v.number_value(scope).unwrap_or(f64::NAN))
    } else if v.is_string() {
        HostValue::String(v.to_rust_string_lossy(scope))
    } else if let Ok(a) = v8::Local::<v8::Array>::try_from(v) {
        HostValue::Array((0..a.length()).map(|i| a.get_index(scope, i).map_or(HostValue::Undefined, |item| to_host(scope, item))).collect())
    } else {
        HostValue::Undefined
    }
}

fn from_host<'s>(scope: &v8::PinScope<'s, '_>, v: &HostValue) -> v8::Local<'s, v8::Value> {
    match v {
        HostValue::Undefined => v8::undefined(scope).into(),
        HostValue::Null => v8::null(scope).into(),
        HostValue::Bool(b) => v8::Boolean::new(scope, *b).into(),
        HostValue::Number(n) => v8::Number::new(scope, *n).into(),
        HostValue::String(s) => v8::String::new(scope, s).map_or_else(|| v8::undefined(scope).into(), Into::into),
        HostValue::Array(items) => {
            let a = v8::Array::new(scope, i32::try_from(items.len()).unwrap_or(i32::MAX));
            for (i, item) in items.iter().enumerate() {
                let value = from_host(scope, item);
                a.set_index(scope, u32::try_from(i).unwrap_or(u32::MAX), value);
            }
            a.into()
        }
    }
}

/// The exception a `TryCatch` holds, described; for a syntax error, which
/// has no stack, with the place V8's message gives.
fn caught(tc: &mut v8::PinnedRef<'_, v8::TryCatch<'_, '_, v8::HandleScope<'_>>>) -> ScriptError {
    if tc.has_terminated() {
        return ScriptError(INTERRUPTED.to_owned());
    }
    let Some(exception) = tc.exception() else { return ScriptError("Uncaught unknown value".into()) };
    let mut error = describe(tc, exception);
    if !error.0.contains(" (at ")
        && exception.is_native_error()
        && let Some(message) = tc.message()
    {
        let resource = message.get_script_resource_name(tc).map(|n| n.to_rust_string_lossy(tc)).unwrap_or_default();
        let line = message.get_line_number(tc).unwrap_or(0);
        error.0 = format!("{} (at {resource}:{line}:{})", error.0, message.get_start_column() + 1);
    }
    error
}

/// `Name: message` plus the innermost stack frame, or the whole stack when
/// `CHROMINOS_JS_STACK=1` (for debugging sites).
fn describe(scope: &v8::PinScope<'_, '_>, v: v8::Local<'_, v8::Value>) -> ScriptError {
    if v.is_native_error()
        && let Ok(e) = v8::Local::<v8::Object>::try_from(v)
    {
        let field = |name: &str| {
            let key = v8::String::new(scope, name)?;
            let value = e.get(scope, key.into())?;
            (!value.is_null_or_undefined()).then(|| value.to_rust_string_lossy(scope))
        };
        let name = field("name").unwrap_or_else(|| "Error".to_owned());
        let msg = field("message").unwrap_or_default();
        let full = std::env::var_os("CHROMINOS_JS_STACK").is_some_and(|v| v != "0");
        let frame = field("stack").and_then(|s| {
            // V8's stack starts with the error itself; frames are "at …".
            let mut frames = s.lines().map(str::trim).filter(|l| l.starts_with("at "));
            if full { Some(frames.collect::<Vec<_>>().join(" | ")).filter(|f| !f.is_empty()) } else { frames.next().map(str::to_owned) }
        });
        return ScriptError(match frame {
            Some(f) => format!("{name}: {msg} ({f})"),
            None => format!("{name}: {msg}"),
        });
    }
    ScriptError(format!("Uncaught {}", v.to_rust_string_lossy(scope)))
}
