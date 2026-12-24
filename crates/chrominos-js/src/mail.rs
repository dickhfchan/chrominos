//! Messages between script contexts that run on different threads: a
//! dedicated worker and its owner (HTML §10.2), and the two ends of a
//! `MessageChannel` once a port has been transferred to another context
//! (HTML §9.5) — a window, a frame or a worker.
//!
//! Every script context (a page's session, a frame's, a worker's) has an
//! id and a mailbox in one process-wide registry. Senders drop mail into
//! the receiver's mailbox; the receiver's runner takes it at its next task
//! ([`ScriptSession::has_mail`](crate::ScriptSession::has_mail) tells the
//! embedder one is due). A transferred port is one end of a registry
//! channel: mail for an end that is in transit (posted in a message not
//! yet received) waits on the channel until a context adopts the end.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// One delivery to a script context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Mail {
    /// To a worker, from its owner's `worker.postMessage()`.
    FromOwner(String),
    /// To a worker's owner, from the worker's `postMessage()`.
    FromWorker(u64, String),
    /// To a worker's owner: the worker's script failed to load.
    WorkerError(u64, String),
    /// To end `end` of channel `channel`: a message posted on its other end.
    Port { channel: u64, end: u8, data: String },
    /// An extension's reply, message or event (JSON, ADR-0060).
    Extension(String),
    /// A window's `postMessage` to a window it opened (`kind` "opener" at
    /// the receiver) or to its opener ("popup"), window `id`: delivered if
    /// `target_origin` allows the receiver's origin.
    Window { data: String, origin: String, target_origin: String, origin_there: Option<String>, kind: String, id: u64 },
}

impl Mail {
    fn kind(&self) -> String {
        match self {
            Mail::FromOwner(_) => "from owner".into(),
            Mail::FromWorker(w, _) => format!("from worker {w}"),
            Mail::WorkerError(w, e) => format!("error from worker {w}: {e}"),
            Mail::Port { channel, end, .. } => format!("port {channel}:{end}"),
            Mail::Extension(_) => "extension".into(),
            Mail::Window { kind, id, .. } => format!("window message ({kind} {id})"),
        }
    }
}

/// A message channel with at least one transferred end.
#[derive(Default)]
struct Channel {
    /// The context holding each end; `None` while the end is in transit.
    owners: [Option<u64>; 2],
    /// Messages for an end in transit.
    pending: [Vec<String>; 2],
}

#[derive(Default)]
struct Registry {
    /// The last id handed out (contexts and channels share the sequence).
    last: u64,
    /// Live contexts; mail for any other is dropped.
    live: HashSet<u64>,
    mailboxes: HashMap<u64, Vec<Mail>>,
    channels: HashMap<u64, Channel>,
}

impl Registry {
    fn next(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn deliver(&mut self, ctx: u64, mail: Mail) {
        let live = self.live.contains(&ctx);
        trace(|| format!("{} ctx {ctx}: {}", if live { "mail for" } else { "DROP mail for ended" }, mail.kind()));
        if live {
            self.mailboxes.entry(ctx).or_default().push(mail);
            if let Some(wake) = WAKER.get() {
                wake();
            }
        }
    }
}

/// Called whenever mail lands in a context's mailbox, from whichever
/// thread sent it.
type Waker = Box<dyn Fn() + Send + Sync>;
static WAKER: std::sync::OnceLock<Waker> = std::sync::OnceLock::new();

/// Registers the embedder's wake-up for mail: a session handles its mail
/// only when polled, so an embedder that sleeps between timers must wake
/// when a worker or another frame posts to one of its pages. The first
/// registration wins.
pub fn set_mail_waker(wake: impl Fn() + Send + Sync + 'static) {
    let _ = WAKER.set(Box::new(wake));
}

/// `CHROMINOS_MSG_LOG=1`: logs worker and port traffic (debugging aid).
pub(crate) fn trace(line: impl FnOnce() -> String) {
    if tracing() {
        eprintln!("[msg {}] {}", clock(), line());
    }
}

/// Wall-clock seconds within the minute, to the millisecond (`ss.mmm`),
/// for lining up `[msg]` and `[js]` log lines from different threads.
pub fn clock() -> String {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    format!("{:02}.{:03}", (ms / 1000) % 60, ms % 1000)
}

/// Whether `CHROMINOS_MSG_LOG` is on.
pub(crate) fn tracing() -> bool {
    std::env::var_os("CHROMINOS_MSG_LOG").is_some_and(|v| v != "0")
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    // A panic elsewhere while holding the lock leaves the data consistent
    // (every operation is a few map updates), so a poisoned lock is used.
    let mut guard = REGISTRY.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    f(guard.get_or_insert_with(Registry::default))
}

/// A new script context's id.
pub(crate) fn new_context() -> u64 {
    with(|r| {
        let id = r.next();
        r.live.insert(id);
        id
    })
}

/// Ends context `ctx`: its mail is dropped, and so is mail sent to it later.
pub(crate) fn end_context(ctx: u64) {
    with(|r| {
        if r.live.contains(&ctx) {
            trace(|| format!("ctx {ctx} ended"));
        }
        r.live.remove(&ctx);
        r.mailboxes.remove(&ctx);
    });
    crate::extension_api::forget(ctx);
}

/// Whether `ctx` is still live (a worker that called `close()` is not).
pub(crate) fn is_live(ctx: u64) -> bool {
    with(|r| r.live.contains(&ctx))
}

pub(crate) fn send(ctx: u64, mail: Mail) {
    with(|r| r.deliver(ctx, mail));
    // An extension's background worker sleeps until it has mail.
    crate::extension_api::wake(ctx);
}

pub(crate) fn has_mail(ctx: u64) -> bool {
    with(|r| r.mailboxes.get(&ctx).is_some_and(|m| !m.is_empty()))
}

pub(crate) fn take(ctx: u64) -> Vec<Mail> {
    with(|r| r.mailboxes.remove(&ctx).unwrap_or_default())
}

/// A channel whose end 0 stays in `ctx` and whose end 1 is being
/// transferred.
pub(crate) fn new_channel(ctx: u64) -> u64 {
    with(|r| {
        let id = r.next();
        r.channels.insert(id, Channel { owners: [Some(ctx), None], pending: Default::default() });
        id
    })
}

/// End `end` of `channel` is being transferred: it belongs to no context
/// until one adopts it.
pub(crate) fn release(channel: u64, end: u8) {
    with(|r| {
        if let Some(c) = r.channels.get_mut(&channel) {
            c.owners[usize::from(end & 1)] = None;
        }
    });
}

/// Context `ctx` received end `end` of `channel`: mail that waited for the
/// end is delivered to it.
pub(crate) fn adopt(channel: u64, end: u8, ctx: u64) {
    with(|r| {
        let e = usize::from(end & 1);
        let Some(c) = r.channels.get_mut(&channel) else { return };
        c.owners[e] = Some(ctx);
        let waiting = std::mem::take(&mut c.pending[e]);
        for data in waiting {
            r.deliver(ctx, Mail::Port { channel, end, data });
        }
    });
}

/// A message posted on end `from` of `channel`, for its other end.
pub(crate) fn post(channel: u64, from: u8, data: String) {
    with(|r| {
        let end = (from & 1) ^ 1;
        let Some(c) = r.channels.get_mut(&channel) else { return };
        match c.owners[usize::from(end)] {
            Some(ctx) => r.deliver(ctx, Mail::Port { channel, end, data }),
            None => c.pending[usize::from(end)].push(data),
        }
    });
}

/// `port.close()` on either end: the channel is gone (HTML §9.5.2:
/// messages posted afterwards on the other end are dropped).
pub(crate) fn close(channel: u64) {
    with(|r| {
        r.channels.remove(&channel);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_mail_waits_for_an_end_in_transit() {
        let (a, b) = (new_context(), new_context());
        let ch = new_channel(a);
        post(ch, 0, "early".into()); // end 1 is in transit
        assert!(!has_mail(b));
        adopt(ch, 1, b);
        post(ch, 1, "reply".into());
        assert_eq!(take(b), vec![Mail::Port { channel: ch, end: 1, data: "early".into() }]);
        assert_eq!(take(a), vec![Mail::Port { channel: ch, end: 0, data: "reply".into() }]);
        // Moving end 1 on to a third context.
        let c = new_context();
        release(ch, 1);
        post(ch, 0, "moved".into());
        adopt(ch, 1, c);
        assert_eq!(take(c).len(), 1);
        end_context(c);
        post(ch, 0, "dropped".into());
        assert!(!has_mail(c));
        close(ch);
        post(ch, 1, "closed".into());
        assert!(!has_mail(a));
        end_context(a);
        end_context(b);
    }
}
