//! Script's WebSocket connections (FR-NET-16, ADR-0064): one thread per
//! connection running `chrominos_net::websocket::run`, its events queued
//! for the prelude to collect (`wsPoll`) as `fetch()` collects a streamed
//! body. Sockets are not network work a load waits for: a page that keeps
//! one open still finishes loading.

use crate::engine::HostValue;
use chrominos_net::websocket::{Command, Event, Options};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use url::Url;

struct Socket {
    events: Arc<Mutex<VecDeque<Event>>>,
    commands: Sender<Command>,
}

/// One document's WebSockets. Dropping it (the document goes away) ends
/// every connection with 1001 "going away", as leaving a page does.
#[derive(Default)]
pub(crate) struct Sockets {
    next: u32,
    open: HashMap<u32, Socket>,
}

/// A binary string (one char per byte, as the prelude's `Bin`) as bytes.
fn bytes_of(s: &str) -> Vec<u8> {
    s.chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect()
}

fn bin_string(b: &[u8]) -> String {
    b.iter().map(|&b| char::from(b)).collect()
}

impl Sockets {
    /// `wsOpen(url, protocols)`: starts connecting; the socket's id.
    pub(crate) fn open(&mut self, base: Option<&Url>, args: &[HostValue]) -> HostValue {
        let Some(url) = args.first().and_then(|u| Url::parse(&u.as_str()).ok()) else { return HostValue::Null };
        let protocols = match args.get(1) {
            Some(HostValue::Array(a)) => a.iter().map(|p| p.as_str().into_owned()).collect(),
            _ => Vec::new(),
        };
        let opts = Options { url, protocols, origin: crate::net::page_origin(base) };
        let events = Arc::new(Mutex::new(VecDeque::new()));
        let (tx, rx) = channel();
        let queue = Arc::clone(&events);
        let spawned = std::thread::Builder::new().name("websocket".into()).spawn(move || {
            chrominos_net::websocket::run(&opts, &rx, |e| queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push_back(e));
        });
        if spawned.is_err() {
            return HostValue::Null;
        }
        self.next += 1;
        self.open.insert(self.next, Socket { events, commands: tx });
        HostValue::Number(f64::from(self.next))
    }

    fn get(&self, args: &[HostValue]) -> Option<&Socket> {
        let HostValue::Number(n) = args.first()? else { return None };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        self.open.get(&(*n as u32))
    }

    /// `wsSend(id, data, binary)`: queues a message.
    pub(crate) fn send(&self, args: &[HostValue]) -> HostValue {
        if let Some(s) = self.get(args) {
            let data = args.get(1).map(HostValue::as_str).unwrap_or_default();
            let binary = matches!(args.get(2), Some(HostValue::Bool(true)));
            let _ = s.commands.send(if binary { Command::Binary(bytes_of(&data)) } else { Command::Text(data.into_owned()) });
        }
        HostValue::Undefined
    }

    /// `wsClose(id, code, reason)`: starts the closing handshake.
    pub(crate) fn close(&self, args: &[HostValue]) -> HostValue {
        if let Some(s) = self.get(args) {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let code = match args.get(1) {
                Some(HostValue::Number(n)) => Some(*n as u16),
                _ => None,
            };
            let reason = args.get(2).map(HostValue::as_str).unwrap_or_default().into_owned();
            let _ = s.commands.send(Command::Close(code, reason));
        }
        HostValue::Undefined
    }

    /// `wsPoll(id)`: the events since the last poll, each an array:
    /// `['open', protocol, extensions]`, `['text', s]`, `['binary', bin]`,
    /// `['sent', bytes]`, `['close', code, reason, clean, failed]`. A
    /// closed socket is forgotten after its close is collected.
    pub(crate) fn poll(&mut self, args: &[HostValue]) -> HostValue {
        let Some(s) = self.get(args) else { return HostValue::Null };
        let drained: Vec<Event> = s.events.lock().unwrap_or_else(std::sync::PoisonError::into_inner).drain(..).collect();
        let mut closed = false;
        let out = drained
            .into_iter()
            .map(|e| {
                let s = |v: &str| HostValue::String(v.to_owned());
                HostValue::Array(match e {
                    Event::Open { protocol, extensions } => vec![s("open"), s(&protocol), s(&extensions)],
                    Event::Text(t) => vec![s("text"), HostValue::String(t)],
                    Event::Binary(b) => vec![s("binary"), HostValue::String(bin_string(&b))],
                    #[allow(clippy::cast_precision_loss)]
                    Event::Sent(n) => vec![s("sent"), HostValue::Number(n as f64)],
                    Event::Close { code, reason, clean, failed } => {
                        closed = true;
                        vec![s("close"), HostValue::Number(f64::from(code)), HostValue::String(reason), HostValue::Bool(clean), HostValue::Bool(failed)]
                    }
                })
            })
            .collect();
        if closed && let HostValue::Number(n) = args[0] {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            self.open.remove(&(n as u32));
        }
        HostValue::Array(out)
    }
}
