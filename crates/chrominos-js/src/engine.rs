//! The engine-agnostic boundary (ADR-0010).
//!
//! Everything engine-specific sits behind [`ScriptEngine`]. The DOM is not
//! bound class by class: the engine exposes **one** native function,
//! `__host(op, ...args)`, whose arguments and result are plain
//! [`HostValue`]s, and the DOM classes are written in JavaScript on top of
//! it (`prelude.js`). Porting to another engine (V8) therefore means
//! implementing this trait: value conversion, one function, `eval` and the
//! job queue; the bindings move unchanged.

use std::fmt;

/// A value crossing the host boundary. Nodes travel as numeric ids.
#[derive(Clone, Debug, PartialEq)]
pub enum HostValue {
    /// `undefined`.
    Undefined,
    /// `null`.
    Null,
    /// A boolean.
    Bool(bool),
    /// A number.
    Number(f64),
    /// A string.
    String(String),
    /// An array of values.
    Array(Vec<HostValue>),
}

impl HostValue {
    /// The value as a string (`null`/`undefined` → empty), like a lenient
    /// `ToString` for the arguments the prelude passes.
    #[must_use]
    pub fn as_str(&self) -> std::borrow::Cow<'_, str> {
        match self {
            HostValue::String(s) => std::borrow::Cow::Borrowed(s),
            HostValue::Number(n) => std::borrow::Cow::Owned(format_number(*n)),
            HostValue::Bool(b) => std::borrow::Cow::Owned(b.to_string()),
            HostValue::Undefined | HostValue::Null => std::borrow::Cow::Borrowed(""),
            HostValue::Array(_) => std::borrow::Cow::Borrowed(""),
        }
    }

    /// The value as a number, if it is one.
    #[must_use]
    pub fn as_number(&self) -> Option<f64> {
        match self {
            HostValue::Number(n) => Some(*n),
            _ => None,
        }
    }

    /// Whether the value is truthy (for flags).
    #[must_use]
    pub fn truthy(&self) -> bool {
        match self {
            HostValue::Undefined | HostValue::Null => false,
            HostValue::Bool(b) => *b,
            HostValue::Number(n) => *n != 0.0 && !n.is_nan(),
            HostValue::String(s) => !s.is_empty(),
            HostValue::Array(_) => true,
        }
    }
}

fn format_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 { format!("{n:.0}") } else { n.to_string() }
}

/// An uncaught script error, already formatted (`TypeError: x is not a
/// function` plus the stack's first frame).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptError(pub String);

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The host callback: `__host(op, ...args)`.
pub type HostFn = Box<dyn FnMut(&str, &[HostValue]) -> HostValue>;

/// What a module script's graph needs from the page (HTML §8.1.5): its
/// specifiers resolved (with the import map) and its modules fetched. The
/// engine keeps the module map, keyed by URL and type, so each module is
/// fetched and evaluated once.
pub trait ModuleHost {
    /// The URL `specifier` names, imported from `referrer` (a module's
    /// URL, or a classic script's); the `TypeError` message if it names
    /// none.
    ///
    /// # Errors
    /// The specifier resolves to nothing.
    fn resolve(&mut self, referrer: &str, specifier: &str) -> Result<String, String>;

    /// The source of the module at `url`: JavaScript, or JSON when `json`
    /// (`with { type: 'json' }`).
    ///
    /// # Errors
    /// The fetch failed, or the response is not a module of that type.
    fn fetch(&mut self, url: &str, json: bool) -> Result<String, String>;
}

/// Why a module script did not start evaluating.
#[derive(Debug)]
pub enum ModuleFailure {
    /// A module of its graph could not be fetched: the script element
    /// gets `error` (HTML §8.1.5.2, "the script's result is null").
    Fetch(String),
    /// The run was stopped (the deadline), or the engine failed.
    Fatal(ScriptError),
}

/// A JavaScript engine as Chrominos uses it.
pub trait ScriptEngine {
    /// Installs `__host` on the global object.
    fn install_host(&mut self, host: HostFn);

    /// Runs a classic script. `name` labels errors (the script URL).
    /// Execution stops with an error once `deadline` passes.
    ///
    /// # Errors
    /// The uncaught exception, if any.
    fn eval(&mut self, source: &str, name: &str, deadline: std::time::Instant) -> Result<HostValue, ScriptError>;

    /// Runs a classic script element's source, its text at `line` and
    /// `column` (0-based) of the document named `name` (an external
    /// script's are 0). `Ok(Some(error))`: it threw, and the error was
    /// reported to the page as uncaught (HTML §8.1.4.6, `onerror` with the
    /// place of the `throw`), which logged it; `Err`: it threw and was not
    /// (an engine without the page's reporter, or the deadline).
    ///
    /// # Errors
    /// The uncaught exception the page was not told of.
    fn eval_script(&mut self, source: &str, name: &str, line: u32, column: u32, deadline: std::time::Instant) -> Result<Option<ScriptError>, ScriptError> {
        let _ = (line, column);
        self.eval(source, name, deadline).map(|_| None)
    }

    /// Runs one of the embedder's hooks: `code` is an expression calling a
    /// function the prelude defined for the embedder, which page scripts
    /// cannot see where the engine can hide it.
    ///
    /// # Errors
    /// What the code throws, and interruption at the deadline.
    fn eval_hook(&mut self, code: &str, deadline: std::time::Instant) -> Result<HostValue, ScriptError> {
        self.eval(code, "chrominos:hook", deadline)
    }

    /// Runs a classic script as DevTools' console does (ADR-0041): its
    /// `let`, `const` and `class` declarations stay in the global scope
    /// for later scripts, and its completion value, or the exception it
    /// threw, is stored on the global object as `slot`, for script to
    /// describe. Returns whether it threw.
    ///
    /// # Errors
    /// Interruption at the deadline, and sources the engine cannot take.
    fn eval_keep(&mut self, source: &str, name: &str, deadline: std::time::Instant, slot: &str) -> Result<bool, ScriptError>;

    /// Runs queued promise jobs (microtasks) until none remain or the
    /// deadline passes. Errors are returned, not raised.
    fn run_jobs(&mut self, deadline: std::time::Instant) -> Vec<ScriptError>;

    /// Gives the engine what it fetches module graphs with: module
    /// scripts, dynamic `import()` and `import.meta.resolve`.
    fn install_modules(&mut self, host: Box<dyn ModuleHost>);

    /// Runs a module script (HTML §8.1.4.2 "run a module script"): fetches
    /// and links its graph, then evaluates it. `url` is the module's URL
    /// (for an inline one, the document's: it is never in the module map,
    /// and `import.meta.url` is the document's). The evaluation promise
    /// (rejected with a parse, resolution or link error, or what the code
    /// threw) is stored on the global object as `slot`, for script to
    /// report its rejection.
    ///
    /// # Errors
    /// A fetch failure, and interruption at the deadline.
    fn eval_module(&mut self, source: Option<&str>, url: &str, deadline: std::time::Instant, slot: &str) -> Result<(), ModuleFailure>;

    /// Starts the `import()` calls made so far, as the tasks their fetches
    /// would be (HTML §8.1.5.5): each graph is fetched, linked and
    /// evaluated, and its promise settled, then microtasks run; until none
    /// are left. An engine that starts them itself returns at once.
    fn run_imports(&mut self, _deadline: std::time::Instant) -> Vec<ScriptError> {
        Vec::new()
    }

    /// The deadline of the code running now. The host pushes it back by
    /// the time a host call spent waiting for the network, which does not
    /// count against a script's limit (SRS FR-JS-7).
    fn deadline_cell(&self) -> std::rc::Rc<std::cell::Cell<std::time::Instant>>;
}
