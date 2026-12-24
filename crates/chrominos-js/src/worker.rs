//! Dedicated workers (HTML §10.2): each runs in its own script session, on
//! its own thread, with a worker global scope instead of a window. The
//! owning context's runner holds the [`WorkerHandle`] and runs the
//! worker's tasks when they are due; messages travel through
//! [`crate::mail`].

use crate::mail::{self, Mail};
use crate::{ScriptOptions, ScriptReport, ScriptSession};
use chrominos_dom::Document;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};
use url::Url;

/// What a worker context needs to know at start-up.
#[derive(Clone, Debug)]
pub struct WorkerInit {
    /// The owner's context id (where `postMessage()` goes).
    pub owner: u64,
    /// This worker's context id, allocated by the owner.
    pub context: u64,
    /// The script's text, for `blob:` and `data:` URLs (resolved by the
    /// owner); `None` fetches the worker's URL.
    pub source: Option<String>,
    /// `WorkerOptions.name` (`self.name`).
    pub name: String,
    /// `WorkerOptions.type` is `module`: the script runs as a module
    /// script (ADR-0068).
    pub module: bool,
    /// The URL of the document that started the worker: the worker
    /// script's request carries it as `Referer` and decides its
    /// `Sec-Fetch-Site`, as Chrome's does (Fetch §3.1.7).
    pub owner_url: Option<Url>,
}

enum State {
    /// The worker's script is being fetched and run.
    Booting(Receiver<(Document, Option<ScriptSession>)>),
    Live(ScriptSession),
    Ended,
}

/// The owner's side of a worker.
pub(crate) struct WorkerHandle {
    pub ctx: u64,
    state: State,
    /// The worker's (empty) document, lent to its session for each task.
    doc: Document,
    /// When the worker's next timer or response is due.
    due: Option<Instant>,
    /// A task the worker is running now, started without waiting: its
    /// document and outcome arrive here.
    running: Option<Receiver<(Document, crate::InputOutcome)>>,
}

/// How often an owner looks at a worker that is running a task.
const TASK_POLL: Duration = Duration::from_millis(4);

/// How often to check on a worker still loading its script.
const BOOT_POLL: Duration = Duration::from_millis(16);

impl WorkerHandle {
    /// Starts worker `ctx` running `url` (or `source`), owned by context
    /// `owner`. The script is fetched and run on a thread of its own; the
    /// owner carries on meanwhile.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn spawn(
        owner: u64,
        ctx: u64,
        url: Url,
        source: Option<String>,
        name: String,
        module: bool,
        owner_url: Option<Url>,
        echo_console: bool,
        limits: (Duration, Duration),
    ) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("chrominos-worker".into()).spawn(chrominos_net::observe::carry(move || {
            let mut doc = chrominos_html::parse("");
            let opts = ScriptOptions {
                // A worker has no load to fast-forward: its timers follow
                // the wall clock from the start.
                virtual_time_ms: 0.0,
                echo_console,
                // The owner's limits: in the window, a worker gets a
                // window's time, not the headless defaults.
                script_budget: limits.0,
                page_budget: limits.1,
                worker_budgets: Some(limits),
                worker: Some(WorkerInit { owner, context: ctx, source, name, module, owner_url }),
                ..ScriptOptions::default()
            };
            let (report, session) = crate::start_session(&mut doc, Some(&url), &opts);
            report_load_failure(owner, ctx, &url, &report);
            let _ = tx.send((doc, session));
        }));
        let state = if spawned.is_ok() { State::Booting(rx) } else { State::Ended };
        Self { ctx, state, doc: Document::default(), due: None, running: None }
    }

    /// Runs the worker's task if one is due (mail has arrived for it, or a
    /// timer or response is due). With `wait`, returns when the task is
    /// done; without, starts it and returns at once (the task's outcome is
    /// collected by a later call). Returns when it next needs a turn.
    pub(crate) fn pump(&mut self, wait: bool) -> Option<Duration> {
        if let State::Booting(rx) = &self.state {
            match rx.try_recv() {
                Ok((doc, session)) => {
                    mail::trace(|| format!("worker ctx {} booted, live: {}", self.ctx, session.is_some()));
                    self.doc = doc;
                    self.state = session.map_or(State::Ended, State::Live);
                    self.due = Some(Instant::now());
                }
                Err(TryRecvError::Empty) => return Some(BOOT_POLL),
                Err(TryRecvError::Disconnected) => self.state = State::Ended,
            }
        }
        // A worker that called `close()` has left the registry.
        if !mail::is_live(self.ctx) {
            self.state = State::Ended;
        }
        let State::Live(session) = &self.state else { return None };
        // A task started earlier: collect it (waiting for it if asked to).
        if let Some(rx) = self.running.take() {
            let done = if wait { rx.recv().map_err(|_| TryRecvError::Disconnected) } else { rx.try_recv() };
            match done {
                Ok((doc, outcome)) => {
                    self.doc = doc;
                    self.due = outcome.wake_in.map(|d| Instant::now() + d);
                }
                Err(TryRecvError::Empty) => {
                    self.running = Some(rx);
                    return Some(TASK_POLL);
                }
                // The worker's thread died holding its document.
                Err(TryRecvError::Disconnected) => {
                    self.state = State::Ended;
                    return None;
                }
            }
        }
        if mail::has_mail(self.ctx) || self.due.is_some_and(|t| t <= Instant::now()) {
            if wait {
                let outcome = session.poll(&mut self.doc);
                self.due = outcome.wake_in.map(|d| Instant::now() + d);
            } else {
                self.running = session.poll_start(&mut self.doc);
                if self.running.is_some() {
                    return Some(TASK_POLL);
                }
            }
        }
        self.wake()
    }

    /// When the worker next needs [`WorkerHandle::pump`].
    pub(crate) fn wake(&self) -> Option<Duration> {
        match self.state {
            State::Booting(_) => Some(BOOT_POLL),
            State::Ended => None,
            State::Live(_) if self.running.is_some() => Some(TASK_POLL),
            State::Live(_) if mail::has_mail(self.ctx) => Some(Duration::ZERO),
            State::Live(_) => self.due.map(|t| t.saturating_duration_since(Instant::now())),
        }
    }

    /// Whether the worker has work in hand: its script is still loading,
    /// or messages wait for it. A page load holds virtual time for it, as
    /// for a request in flight.
    pub(crate) fn busy(&self) -> bool {
        match self.state {
            State::Booting(_) => true,
            State::Live(_) => self.running.is_some() || mail::has_mail(self.ctx),
            State::Ended => false,
        }
    }

    pub(crate) fn ended(&self) -> bool {
        matches!(self.state, State::Ended)
    }
}

impl Drop for WorkerHandle {
    /// `terminate()`, or the owner went away: the worker's context ends
    /// with its session.
    fn drop(&mut self) {
        mail::end_context(self.ctx);
    }
}

/// A worker whose script could not be fetched fires `error` at its
/// `Worker` object (HTML §10.2.4 "run a worker", step 12).
fn report_load_failure(owner: u64, ctx: u64, url: &Url, report: &ScriptReport) {
    if let Some(e) = report.errors.iter().find(|e| e.starts_with("failed to load")) {
        mail::send(owner, Mail::WorkerError(ctx, format!("{e} ({url})")));
    }
}
