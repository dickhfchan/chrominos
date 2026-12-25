//! A media resource as it arrives (ADR-0079): the bytes of a file being
//! fetched, read by the demuxers while the rest is still on its way.

use std::io::{Error, ErrorKind, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// A resource's bytes: the first [`Buffer::have`] of them are here, the
/// rest (up to the resource's size, once the response told it) follow.
pub(crate) struct Buffer {
    state: Mutex<Inner>,
    arrived: Condvar,
}

#[derive(Default)]
struct Inner {
    /// As long as the resource once its size is known, zero past `have`.
    bytes: Vec<u8>,
    have: usize,
    /// The response said how long the resource is.
    sized: bool,
    /// Nothing more arrives: all of it is here, or the fetch failed.
    done: bool,
    error: Option<String>,
    /// How much of it the player needs for now ([`Buffer::want`]).
    wanted: usize,
}

impl Buffer {
    /// A resource that is all here.
    pub fn whole(bytes: Vec<u8>) -> Arc<Self> {
        let have = bytes.len();
        Arc::new(Self {
            state: Mutex::new(Inner { bytes, have, sized: true, done: true, error: None, wanted: usize::MAX }),
            arrived: Condvar::new(),
        })
    }

    /// A resource of which nothing is here yet, and of which the first
    /// `head` bytes are wanted.
    pub fn pending(head: usize) -> Arc<Self> {
        Arc::new(Self { state: Mutex::new(Inner { wanted: head, ..Inner::default() }), arrived: Condvar::new() })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The response's headers said the resource is `total` bytes long.
    pub fn size(&self, total: usize) {
        let mut s = self.lock();
        if s.bytes.len() < total {
            s.bytes.resize(total, 0);
        }
        s.sized = true;
        self.arrived.notify_all();
    }

    /// Forgets what arrived: the server answers from the start again.
    pub fn restart(&self) {
        self.lock().have = 0;
    }

    /// The next bytes of the resource.
    pub fn push(&self, chunk: &[u8]) {
        let mut s = self.lock();
        let (at, end) = (s.have, s.have + chunk.len());
        if s.bytes.len() < end {
            s.bytes.resize(end, 0);
        }
        s.bytes[at..end].copy_from_slice(chunk);
        s.have = end;
        self.arrived.notify_all();
    }

    /// The response ended (`Ok`), or the fetch failed.
    pub fn finish(&self, result: Result<(), String>) {
        let mut s = self.lock();
        if s.done {
            return;
        }
        s.error = match result {
            Ok(()) if s.sized && s.have < s.bytes.len() => Some("the response ended early".into()),
            Ok(()) => None,
            Err(e) => Some(e),
        };
        if s.error.is_none() {
            let have = s.have;
            s.bytes.truncate(have);
        }
        (s.sized, s.done) = (true, true);
        self.arrived.notify_all();
    }

    /// How many bytes, from the start, are here.
    pub fn have(&self) -> usize {
        self.lock().have
    }

    /// Whether every byte of the resource is here.
    pub fn all_here(&self) -> bool {
        let s = self.lock();
        s.sized && s.have >= s.bytes.len()
    }

    /// Nothing more arrives (all is here, or the fetch failed).
    pub fn complete(&self) -> bool {
        self.lock().done
    }

    /// Why the fetch failed, if it did.
    pub fn failed(&self) -> Option<String> {
        self.lock().error.clone()
    }

    /// The player needs the first `bytes` of the resource.
    pub fn want(&self, bytes: usize) {
        let mut s = self.lock();
        s.wanted = s.wanted.max(bytes);
    }

    /// See [`Buffer::want`].
    pub fn wanted(&self) -> usize {
        self.lock().wanted
    }

    /// Waits, up to `limit`, for the resource's size and its first
    /// `bytes` (or all of it, if shorter), or the fetch's end. Whether
    /// that is so.
    pub fn wait_for(&self, bytes: usize, limit: Duration) -> bool {
        let ready = |s: &Inner| s.done || (s.sized && s.have >= bytes.min(s.bytes.len()));
        let s = self.lock();
        let (s, _) = self.arrived.wait_timeout_while(s, limit, |s| !ready(s)).unwrap_or_else(std::sync::PoisonError::into_inner);
        ready(&s)
    }

    /// The resource's length (0 until the response told it).
    pub fn len(&self) -> u64 {
        self.lock().bytes.len() as u64
    }
}

/// Reads a [`Buffer`] as a file. While `strict`, reading bytes that are
/// not here yet fails ([`ErrorKind::WouldBlock`]); otherwise they read as
/// zeros (for walking a sample table, which reads each sample to tell
/// its time).
pub(crate) struct Reader {
    buffer: Arc<Buffer>,
    pos: u64,
    strict: Arc<AtomicBool>,
}

impl Reader {
    pub fn new(buffer: &Arc<Buffer>, strict: &Arc<AtomicBool>) -> Self {
        Self { buffer: Arc::clone(buffer), pos: 0, strict: Arc::clone(strict) }
    }
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let s = self.buffer.lock();
        let here = if self.strict.load(Ordering::Relaxed) && !s.done { s.have } else { s.bytes.len() };
        let pos = usize::try_from(self.pos).unwrap_or(usize::MAX);
        if pos >= here {
            return if here < s.bytes.len() || !s.sized { Err(Error::from(ErrorKind::WouldBlock)) } else { Ok(0) };
        }
        let n = out.len().min(here - pos);
        out[..n].copy_from_slice(&s.bytes[pos..pos + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let pos = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.buffer.len().checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = pos.ok_or_else(|| Error::from(ErrorKind::InvalidInput))?;
        Ok(self.pos)
    }
}
