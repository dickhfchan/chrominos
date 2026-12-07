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
}

/// How often to check on a worker still loading its script.
const BOOT_POLL: Duration = Duration::from_millis(16);

impl WorkerHandle {
    /// Starts worker `ctx` running `url` (or `source`), owned by context
    /// `owner`. The script is fetched and run on a thread of its own; the
    /// owner carries on meanwhile.
    pub(crate) fn spawn(owner: u64, ctx: u64, url: Url, source: Option<String>, name: String, echo_console: bool) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("chrominos-worker".into()).spawn(move || {
            let mut doc = chrominos_html::parse("");
            let opts = ScriptOptions {
                // A worker has no load to fast-forward: its timers follow
                // the wall clock from the start.
                virtual_time_ms: 0.0,
                echo_console,
                worker: Some(WorkerInit { owner, context: ctx, source, name }),
                ..ScriptOptions::default()
            };
            let (report, session) = crate::start_session(&mut doc, Some(&url), &opts);
            report_load_failure(owner, ctx, &url, &report);
            let _ = tx.send((doc, session));
        });
        let state = if spawned.is_ok() { State::Booting(rx) } else { State::Ended };
        Self { ctx, state, doc: Document::default(), due: None }
    }

    /// Runs the worker's task if one is due (mail has arrived for it, or a
    /// timer or response is due). Returns when it next needs a turn.
    pub(crate) fn pump(&mut self) -> Option<Duration> {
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
        if mail::has_mail(self.ctx) || self.due.is_some_and(|t| t <= Instant::now()) {
            let outcome = session.poll(&mut self.doc);
            self.due = outcome.wake_in.map(|d| Instant::now() + d);
        }
        self.wake()
    }

    /// When the worker next needs [`WorkerHandle::pump`].
    pub(crate) fn wake(&self) -> Option<Duration> {
        match self.state {
            State::Booting(_) => Some(BOOT_POLL),
            State::Ended => None,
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
            State::Live(_) => mail::has_mail(self.ctx),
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
