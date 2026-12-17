//! A media file read on demand (SRS FR-MEDIA-5). A player asks for the
//! bytes it needs; a thread fetches them with HTTP range requests (RFC
//! 9110 §14), stays a little ahead of the reader and closes the request
//! when that is enough, as Chrome does (`MultiBufferDataSource`): a paused
//! video costs about a megabyte instead of the whole file, and a dropped
//! player stops its download.

use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use url::Url;

/// How far ahead of the reader a paused player's file is fetched. Chrome
/// closes a paused video's request after a little over 1,000,000 bytes.
const AHEAD_PAUSED: u64 = 1024 * 1024;
/// The same while it plays.
const AHEAD_PLAYING: u64 = 8 * 1024 * 1024;
/// A reader this little past the arriving data waits for it; further on,
/// a new request starts there.
const READ_THROUGH: u64 = 256 * 1024;
/// How often a transfer that broke off is taken up again without getting
/// any further.
const RETRIES: u32 = 3;

#[derive(Default)]
struct State {
    /// The bytes here, by offset: never overlapping nor touching.
    parts: BTreeMap<u64, Vec<u8>>,
    size: Option<u64>,
    error: Option<String>,
    /// The player is gone.
    closed: bool,
    playing: bool,
    /// Where the last read ended.
    at: u64,
    /// A position somebody waits for.
    missing: Option<u64>,
}

impl State {
    /// The end of the bytes held from `pos` on (`pos` itself without any).
    fn end(&self, pos: u64) -> u64 {
        self.parts.range(..=pos).next_back().map_or(pos, |(start, b)| (start + b.len() as u64).max(pos))
    }

    fn held(&self, pos: u64) -> bool {
        self.end(pos) > pos || self.size.is_some_and(|s| pos >= s)
    }

    /// The position somebody waits for, if its bytes are not here.
    fn wanted(&self) -> Option<u64> {
        self.missing.filter(|&p| !self.held(p))
    }

    const fn ahead(&self) -> u64 {
        if self.playing { AHEAD_PLAYING } else { AHEAD_PAUSED }
    }

    /// Where to fetch from now, if anything is to be fetched.
    fn goal(&self) -> Option<u64> {
        self.wanted().or_else(|| {
            let end = self.end(self.at);
            (self.size.is_none_or(|s| end < s) && end - self.at < self.ahead() / 2).then_some(end)
        })
    }

    /// Adds bytes arriving at `pos`, up to those already here; returns
    /// where the next ones go and whether they are still needed.
    fn add(&mut self, pos: u64, chunk: &[u8]) -> (u64, bool) {
        let next = self.parts.range(pos..).next().map(|(k, _)| *k);
        let room = next.map_or(usize::MAX, |n| usize::try_from(n - pos).unwrap_or(usize::MAX));
        let chunk = &chunk[..chunk.len().min(room)];
        let to = pos + chunk.len() as u64;
        match self.parts.range_mut(..=pos).next_back().filter(|(s, b)| **s + b.len() as u64 == pos) {
            Some((_, b)) => b.extend_from_slice(chunk),
            None if chunk.is_empty() => {}
            None => {
                self.parts.insert(pos, chunk.to_vec());
            }
        }
        if next != Some(to) {
            return (to, true);
        }
        // It met the next part: join them.
        if let (Some(tail), Some((_, b))) = (self.parts.remove(&to), self.parts.range_mut(..to).next_back()) {
            b.extend_from_slice(&tail);
        }
        (to, false)
    }
}

#[derive(Default)]
struct Shared(Mutex<State>, Condvar);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, s: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.1.wait(s).unwrap_or_else(PoisonError::into_inner)
    }

    fn fail(&self, msg: String) {
        self.lock().error = Some(msg);
        self.1.notify_all();
    }
}

/// A media file, shared by the player and its tracks.
#[derive(Clone)]
pub(crate) struct File(Arc<Shared>);

impl File {
    /// Starts fetching `url` for `page` (the document asking).
    pub fn open(url: Url, page: Option<Url>) -> Self {
        let file = Self(Arc::default());
        let shared = Arc::clone(&file.0);
        let started = std::thread::Builder::new().name("media-load".into()).spawn(move || load(&url, page.as_ref(), &shared));
        if let Err(e) = started {
            file.0.fail(format!("network error: {e}"));
        }
        file
    }

    /// A file whose bytes are all here.
    #[cfg(test)]
    pub fn whole(bytes: Vec<u8>) -> Self {
        let file = Self(Arc::default());
        file.0.lock().size = Some(bytes.len() as u64);
        file.0.lock().parts.insert(0, bytes);
        file
    }

    /// The player is gone: the transfer stops and reads fail.
    pub fn close(&self) {
        self.0.lock().closed = true;
        self.0.1.notify_all();
    }

    /// Whether the player plays, which decides how far ahead to fetch.
    pub fn set_playing(&self, playing: bool) {
        let mut s = self.0.lock();
        if s.playing != playing {
            s.playing = playing;
            drop(s);
            self.0.1.notify_all();
        }
    }

    /// Why the file cannot be read, once that is known.
    pub fn error(&self) -> Option<String> {
        self.0.lock().error.clone()
    }

    /// Asks for the bytes at `offset` without waiting; whether all `len`
    /// are here (or never will be).
    pub fn request(&self, offset: u64, len: u32) -> bool {
        let mut s = self.0.lock();
        let end = offset.saturating_add(u64::from(len));
        let have = s.end(offset);
        if have >= end || s.held(have) || s.error.is_some() || s.closed {
            return true;
        }
        s.missing = Some(have);
        drop(s);
        self.0.1.notify_all();
        false
    }

    /// The parts of the file that are here: start and end offsets.
    pub fn parts(&self) -> Vec<(u64, u64)> {
        self.0.lock().parts.iter().map(|(s, b)| (*s, s + b.len() as u64)).collect()
    }

    /// The file's length, waiting until it is known.
    pub fn size(&self) -> Result<u64, String> {
        let mut s = self.0.lock();
        loop {
            match (&s.size, &s.error) {
                (Some(n), _) => return Ok(*n),
                (_, Some(e)) => return Err(e.clone()),
                _ if s.closed => return Err("closed".into()),
                _ => s = self.0.wait(s),
            }
        }
    }

    /// Reads at `pos`, waiting for the bytes; 0 at the end.
    fn read_at(&self, pos: u64, buf: &mut [u8]) -> io::Result<usize> {
        let mut s = self.0.lock();
        loop {
            if s.closed {
                return Err(io::Error::other("closed"));
            }
            if buf.is_empty() || s.size.is_some_and(|n| pos >= n) {
                return Ok(0);
            }
            if let Some((start, b)) = s.parts.range(..=pos).next_back().filter(|(k, b)| pos < **k + b.len() as u64) {
                let from = usize::try_from(pos - start).unwrap_or(usize::MAX);
                let n = buf.len().min(b.len() - from);
                buf[..n].copy_from_slice(&b[from..from + n]);
                s.at = pos + n as u64;
                let more = s.goal().is_some();
                drop(s);
                if more {
                    self.0.1.notify_all();
                }
                return Ok(n);
            }
            if let Some(e) = &s.error {
                return Err(io::Error::other(e.clone()));
            }
            s.missing = Some(pos);
            self.0.1.notify_all();
            s = self.0.wait(s);
        }
    }

    /// The `len` bytes at `offset`, waiting for them.
    pub fn bytes(&self, offset: u64, len: u32) -> io::Result<Vec<u8>> {
        // Bounded by the file: a damaged sample table may name any size.
        let size = self.size().map_err(io::Error::other)?;
        if offset.saturating_add(u64::from(len)) > size {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut out = vec![0; len as usize];
        self.reader_at(offset).read_exact(&mut out)?;
        Ok(out)
    }

    /// A reader from the start.
    pub fn reader(&self) -> Reader {
        self.reader_at(0)
    }

    fn reader_at(&self, pos: u64) -> Reader {
        Reader { file: self.clone(), pos }
    }
}

/// A position in a [`File`].
pub(crate) struct Reader {
    file: File,
    pos: u64,
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read_at(self.pos, buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let pos = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => self.file.size().map_err(io::Error::other)?.checked_add_signed(d),
        };
        self.pos = pos.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}

/// The request for `url` from `from` on, with the headers Chrome sends.
fn request(url: &Url, page: Option<&Url>, from: u64) -> chrominos_net::Request {
    let mut headers = vec![
        ("accept-encoding".to_owned(), "identity".to_owned()),
        ("range".to_owned(), format!("bytes={from}-")),
        ("sec-fetch-dest".to_owned(), "video".to_owned()),
        ("sec-fetch-mode".to_owned(), "no-cors".to_owned()),
    ];
    if page.is_some() {
        let ctx = chrominos_net::NavigationContext::from_page(page);
        headers.push(("sec-fetch-site".into(), ctx.site(url).to_owned()));
        headers.extend(ctx.referrer(url).map(|r| ("referer".into(), r)));
    }
    chrominos_net::Request { method: "GET".into(), url: url.clone(), headers, body: None, credentials: true }
}

/// Fetches what is asked for until the player is gone or the file is here.
fn load(url: &Url, page: Option<&Url>, shared: &Shared) {
    // Recorded pages keep whole responses; other schemes have no ranges.
    if !matches!(url.scheme(), "http" | "https") || chrominos_net::replay::active() {
        match chrominos_net::fetch(url) {
            Ok(r) if (200..300).contains(&r.status) || r.status == 0 => {
                let mut s = shared.lock();
                s.size = Some(r.body.len() as u64);
                if !r.body.is_empty() {
                    s.parts.insert(0, r.body);
                }
                drop(s);
                shared.1.notify_all();
            }
            Ok(r) => shared.fail(format!("HTTP {}", r.status)),
            Err(e) => shared.fail(format!("network error: {e}")),
        }
        return;
    }
    let mut failures = 0;
    loop {
        let from = {
            let mut s = shared.lock();
            loop {
                if s.closed || s.size.is_some_and(|n| s.end(0) >= n) {
                    return;
                }
                if let Some(p) = s.goal() {
                    break p;
                }
                s = shared.wait(s);
            }
        };
        match transfer(url, page, shared, from) {
            Ok(()) => failures = 0,
            Err((msg, got)) => {
                failures = if got { 1 } else { failures + 1 };
                // Nothing at all came: there is no such file.
                let hopeless = msg.starts_with("HTTP") || shared.lock().parts.is_empty();
                if hopeless || failures > RETRIES {
                    return shared.fail(msg);
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
}

/// One request from `from` on, read until its end or until enough is here.
/// Fails with the reason and whether any bytes came.
fn transfer(url: &Url, page: Option<&Url>, shared: &Shared, from: u64) -> Result<(), (String, bool)> {
    let network = |e: chrominos_net::NetError| format!("network error: {e}");
    let mut r = chrominos_net::request_streaming(&request(url, page, from)).map_err(|e| (network(e), false))?;
    let (mut pos, ranged) = match r.status {
        // `bytes 0-99/1234`
        206 => {
            let range = r.header("content-range").and_then(|v| v.trim().strip_prefix("bytes ")).unwrap_or("");
            let (span, total) = range.split_once('/').unwrap_or((range, ""));
            if span.split('-').next().and_then(|s| s.trim().parse().ok()) != Some(from) {
                return Err(("HTTP 206 with another range".into(), false));
            }
            if let Ok(n) = total.trim().parse() {
                shared.lock().size = Some(n);
            }
            (from, true)
        }
        // The server has no ranges: the file from its start.
        200..300 => {
            let mut s = shared.lock();
            s.parts.clear();
            s.size = r.header("content-length").and_then(|v| v.trim().parse().ok());
            (0, false)
        }
        // An empty file has no first byte (RFC 9110 §15.5.17).
        status => return Err((format!("HTTP {status}"), false)),
    };
    shared.1.notify_all();
    let mut got = false;
    loop {
        let chunk = r.next_chunk().map_err(|e| (network(e), got))?;
        let mut s = shared.lock();
        let Some(chunk) = chunk else {
            let size = *s.size.get_or_insert(pos);
            drop(s);
            shared.1.notify_all();
            return if pos < size { Err(("network error: the response ended early".into(), got)) } else { Ok(()) };
        };
        got |= !chunk.is_empty();
        let more;
        (pos, more) = s.add(pos, &chunk);
        // What somebody waited for is here: that is where the file is read
        // now, though the reader has yet to wake.
        if let Some(m) = s.missing.filter(|&m| s.held(m)) {
            (s.at, s.missing) = (m, None);
        }
        shared.1.notify_all();
        if !more {
            return Ok(());
        }
        loop {
            if s.closed {
                return Ok(());
            }
            let enough = match s.wanted() {
                Some(w) if ranged && !(pos..=pos + READ_THROUGH).contains(&w) => return Ok(()),
                Some(_) => false,
                // The reader went elsewhere, where it has what it needs.
                None if ranged && s.end(s.at) != pos => return Ok(()),
                // Without a length the file is known only at its end.
                None => s.size.is_some() && pos.saturating_sub(s.at) >= s.ahead(),
            };
            match enough {
                false => break,
                true if ranged => return Ok(()),
                // It could not be taken up again: leave it waiting.
                true => s = shared.wait(s),
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// Each request's `Range` and the bytes sent for it.
    pub(crate) type Log = Arc<Mutex<Vec<(String, usize)>>>;

    /// Serves `body` on 127.0.0.1 and reports, for each request, its
    /// `Range` and how many bytes of the body were taken.
    pub(crate) fn serve(body: Vec<u8>, ranges: bool) -> (Url, Log) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/clip.mp4", listener.local_addr().unwrap())).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let (seen, body) = (Arc::clone(&log), Arc::new(body));
        std::thread::spawn(move || {
            for conn in listener.incoming().map_while(Result::ok) {
                let (seen, body) = (Arc::clone(&seen), Arc::clone(&body));
                std::thread::spawn(move || {
                    let mut range = String::new();
                    for line in BufReader::new(&conn).lines().map_while(Result::ok).take_while(|l| !l.is_empty()) {
                        if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: ") {
                            range = v.to_owned();
                        }
                    }
                    let i = {
                        let mut l = seen.lock().unwrap();
                        l.push((range.clone(), 0));
                        l.len() - 1
                    };
                    let from = if ranges { range.trim_start_matches("bytes=").trim_end_matches('-').parse().unwrap_or(0) } else { 0 };
                    let n = body.len();
                    let head = if ranges {
                        format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{n}\r\n", n - 1)
                    } else {
                        "HTTP/1.1 200 OK\r\n".to_owned()
                    };
                    let _ = (&conn).write_all(format!("{head}Content-Length: {}\r\nConnection: close\r\n\r\n", n - from).as_bytes());
                    for c in body[from..].chunks(16 * 1024) {
                        if (&conn).write_all(c).is_err() {
                            return;
                        }
                        seen.lock().unwrap()[i].1 += c.len();
                        // Slower than the reader, so little sits in the
                        // socket buffers.
                        std::thread::sleep(Duration::from_micros(300));
                    }
                });
            }
        });
        (url, log)
    }

    fn numbered(n: u32) -> Vec<u8> {
        (0..n).flat_map(u32::to_be_bytes).collect()
    }

    fn settled(log: &Mutex<Vec<(String, usize)>>) -> Vec<(String, usize)> {
        let mut was = log.lock().unwrap().clone();
        loop {
            std::thread::sleep(Duration::from_millis(300));
            let now = log.lock().unwrap().clone();
            if now == was {
                return now;
            }
            was = now;
        }
    }

    #[test]
    fn fetches_about_a_megabyte_until_it_plays_and_follows_seeks() {
        let body = numbered(5_000_000);
        let (url, log) = serve(body.clone(), true);
        let file = File::open(url, None);
        assert_eq!(file.size().unwrap(), 20_000_000);
        assert_eq!(file.bytes(100, 8).unwrap(), body[100..108]);
        let l = settled(&log);
        assert_eq!((l.len(), l[0].0.as_str()), (1, "bytes=0-"));
        assert!((1_000_000..4_000_000).contains(&l[0].1), "{l:?}");
        // A read further on asks for that place only.
        assert_eq!(file.bytes(16_000_000, 8).unwrap(), body[16_000_000..16_000_008]);
        let l = settled(&log);
        assert_eq!((l.len(), l[1].0.as_str()), (2, "bytes=16000000-"));
        // Playing fetches more from there, to the file's end.
        file.set_playing(true);
        settled(&log);
        assert_eq!(file.parts().last().unwrap().1, 20_000_000);
        // Reading all of it joins the parts.
        let mut all = Vec::new();
        file.reader().read_to_end(&mut all).unwrap();
        assert!(all == body);
        assert_eq!(file.parts(), [(0, 20_000_000)]);
    }

    #[test]
    fn a_closed_file_stops_its_transfer() {
        let (url, log) = serve(numbered(5_000_000), true);
        let file = File::open(url, None);
        file.set_playing(true);
        file.size().unwrap();
        file.close();
        assert!(settled(&log)[0].1 < 4_000_000);
        assert!(file.bytes(19_000_000, 4).is_err());
    }

    #[test]
    fn a_server_without_ranges_sends_the_file_once() {
        let body = numbered(5_000_000);
        let (url, log) = serve(body.clone(), false);
        let file = File::open(url, None);
        assert_eq!(file.bytes(19_000_000, 8).unwrap(), body[19_000_000..19_000_008]);
        assert_eq!(file.bytes(0, 8).unwrap(), body[..8]);
        assert_eq!(settled(&log).len(), 1);
    }

    #[test]
    fn a_missing_file_fails() {
        let url = Url::parse("http://127.0.0.1:1/none.mp4").unwrap();
        assert!(File::open(url, None).size().unwrap_err().starts_with("network error"));
    }
}
