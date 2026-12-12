//! A minimal CDP client, for the Chrome that runs DevTools' front-end for
//! the docked pane (ADR-0041): its HTTP endpoints, one-off calls, and
//! connections that send commands and deliver events.

use crate::ws;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

fn connect(port: u16) -> std::io::Result<TcpStream> {
    let s = TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    Ok(s)
}

/// `method path` on Chrome's HTTP endpoint (`GET`, or `PUT` for
/// `/json/new`); the body.
///
/// # Errors
/// I/O errors.
pub fn http(port: u16, method: &str, path: &str) -> std::io::Result<String> {
    let mut s = connect(port)?;
    write!(s, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
    // Chrome may keep the connection open: read what Content-Length says.
    let mut r = BufReader::new(s);
    let mut len = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            len = v.trim().parse::<usize>().ok();
        }
    }
    let mut body = Vec::new();
    match len {
        Some(n) => {
            body.resize(n, 0);
            r.read_exact(&mut body)?;
        }
        None => {
            r.read_to_end(&mut body)?;
        }
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// `GET path` on Chrome's HTTP endpoint; the body.
///
/// # Errors
/// I/O errors.
pub fn http_get(port: u16, path: &str) -> std::io::Result<String> {
    http(port, "GET", path)
}

/// Opens the WebSocket at `path`: the reader (after the handshake) and
/// the writer.
fn upgrade(port: u16, path: &str) -> std::io::Result<(BufReader<TcpStream>, TcpStream)> {
    let s = connect(port)?;
    let mut w = s.try_clone()?;
    write!(w, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: Y2hyb21pbm9zZGV2dG9vbA==\r\nSec-WebSocket-Version: 13\r\n\r\n")?;
    let mut r = BufReader::new(s);
    let mut status = String::new();
    r.read_line(&mut status)?;
    if !status.contains(" 101 ") {
        return Err(std::io::Error::other(format!("upgrade refused: {}", status.trim())));
    }
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
    }
    Ok((r, w))
}

/// Sends one command on the WebSocket at `path` and returns its reply.
///
/// # Errors
/// I/O errors and a refused upgrade.
pub fn call(port: u16, path: &str, method: &str, params: &Value) -> std::io::Result<Value> {
    let (mut r, mut w) = upgrade(port, path)?;
    let msg = serde_json::json!({"id": 1, "method": method, "params": params}).to_string();
    w.write_all(&ws::client_frame(&msg))?;
    loop {
        match ws::read_message(&mut r, &mut w)? {
            ws::Incoming::Text(t) => {
                let v: Value = serde_json::from_str(&t).unwrap_or_default();
                if v["id"] == 1 {
                    return Ok(v);
                }
            }
            ws::Incoming::Close => return Err(std::io::Error::other("closed")),
        }
    }
}

/// A connection that stays open: commands go out with [`Connection::send`];
/// everything that comes back (replies and events) goes to the handler
/// given to [`Connection::open`], on a thread of its own, until the
/// connection closes.
pub struct Connection {
    w: Mutex<TcpStream>,
    next: AtomicU64,
}

impl Connection {
    /// Connects to the WebSocket at `path`.
    ///
    /// # Errors
    /// I/O errors and a refused upgrade.
    pub fn open(port: u16, path: &str, mut on_message: impl FnMut(&Arc<Self>, Value) + Send + 'static) -> std::io::Result<Arc<Self>> {
        let (mut r, w) = upgrade(port, path)?;
        r.get_ref().set_read_timeout(None)?;
        let mut pong = w.try_clone()?;
        let conn = Arc::new(Self { w: Mutex::new(w), next: AtomicU64::new(1) });
        let me = Arc::clone(&conn);
        std::thread::Builder::new().name("devtools-client".into()).spawn(move || {
            while let Ok(ws::Incoming::Text(t)) = ws::read_message(&mut r, &mut pong) {
                if let Ok(v) = serde_json::from_str(&t) {
                    on_message(&me, v);
                }
            }
        })?;
        Ok(conn)
    }

    /// Sends a command; its id.
    ///
    /// # Errors
    /// I/O errors (the connection closed).
    pub fn send(&self, method: &str, params: Value) -> std::io::Result<u64> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let msg = serde_json::json!({"id": id, "method": method, "params": params}).to_string();
        self.w.lock().unwrap_or_else(PoisonError::into_inner).write_all(&ws::client_frame(&msg))?;
        Ok(id)
    }

    /// Closes the connection; the handler's thread ends.
    pub fn close(&self) {
        let _ = self.w.lock().unwrap_or_else(PoisonError::into_inner).shutdown(std::net::Shutdown::Both);
    }
}
