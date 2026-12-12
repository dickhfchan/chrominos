//! A minimal CDP client: enough to tell a Chrome started for DevTools to
//! open the front-end (Chrome takes `devtools://` URLs from the protocol,
//! not from its command line).

use crate::ws;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

fn connect(port: u16) -> std::io::Result<TcpStream> {
    let s = TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    Ok(s)
}

/// `GET path` on Chrome's HTTP endpoint; the body.
///
/// # Errors
/// I/O errors.
pub fn http_get(port: u16, path: &str) -> std::io::Result<String> {
    let mut s = connect(port)?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")?;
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

/// Sends one command on the WebSocket at `path` and returns its reply.
///
/// # Errors
/// I/O errors and a refused upgrade.
pub fn call(port: u16, path: &str, method: &str, params: &Value) -> std::io::Result<Value> {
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
