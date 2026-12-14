//! The WebSocket and EventSource test server (SRS FR-NET-16, FR-NET-17)
//! on 127.0.0.1:47123, shared by `tests/websocket.rs` and the
//! `ws-test-server` example that Chrome is recorded against
//! (`scripts/gpu-oracle.mjs websocket`).
//!
//! WebSocket paths: `/echo` (echoes messages, answers close), `/proto`
//! (picks the first subprotocol), `/close?code=C&reason=R` (closes first),
//! `/drop` (drops TCP after the handshake), `/reject` (403),
//! `/bad-accept` (a wrong `Sec-WebSocket-Accept`), `/deflate`
//! (`permessage-deflate`: "Hello" twice, RFC 7692 §7.2.3.2's bytes),
//! `/ping` (pings, then reports the pong), `/headers` (the handshake's
//! headers as JSON). EventSource paths: `/sse`, `/sse-404`, `/sse-plain`,
//! `/sse-utf8`.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

/// The server's port, fixed so that recorded results name it.
pub const PORT: u16 = 47123;

/// Starts the server once per process, in the background.
pub fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let listener = TcpListener::bind(("127.0.0.1", PORT)).expect("test server port 47123");
        std::thread::spawn(move || serve(&listener));
    });
}

/// Serves until the process ends.
pub fn serve(listener: &TcpListener) {
    for s in listener.incoming().flatten() {
        std::thread::spawn(move || {
            let _ = handle(s);
        });
    }
}

fn handle(mut s: TcpStream) -> std::io::Result<()> {
    let mut r = BufReader::new(s.try_clone()?);
    let mut first = String::new();
    r.read_line(&mut first)?;
    let target = first.split(' ').nth(1).unwrap_or("/").to_string();
    let mut headers = Vec::new();
    loop {
        let mut l = String::new();
        if r.read_line(&mut l)? == 0 || l == "\r\n" {
            break;
        }
        if let Some((k, v)) = l.trim_end().split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    let get = |k: &str| headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
    let param = |k: &str| query.split('&').find_map(|p| p.strip_prefix(&format!("{k}="))).map(|v| v.replace("%20", " "));
    if get("upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket")) {
        return websocket(&mut s, &mut r, path, &param, &headers);
    }
    sse(&mut s, path, get("last-event-id"))
}

fn websocket(s: &mut TcpStream, r: &mut BufReader<TcpStream>, path: &str, param: &dyn Fn(&str) -> Option<String>, headers: &[(String, String)]) -> std::io::Result<()> {
    let get = |k: &str| headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    if path == "/reject" {
        return s.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }
    let key = get("sec-websocket-key").unwrap_or_default();
    let accept = if path == "/bad-accept" { "AAAAAAAAAAAAAAAAAAAAAAAAAAA=".to_string() } else { chrominos_net::websocket::accept_key(&key) };
    let mut head = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n");
    if path == "/proto"
        && let Some(p) = get("sec-websocket-protocol")
    {
        head.push_str(&format!("Sec-WebSocket-Protocol: {}\r\n", p.split(',').next().unwrap_or("").trim()));
    }
    if path == "/deflate" {
        head.push_str("Sec-WebSocket-Extensions: permessage-deflate\r\n");
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes())?;
    let mut close_sent = false;
    match path {
        "/bad-accept" => {
            std::thread::sleep(Duration::from_millis(500));
            return Ok(());
        }
        "/drop" => return Ok(()),
        "/close" => {
            let code: u16 = param("code").and_then(|c| c.parse().ok()).unwrap_or(1000);
            let mut p = code.to_be_bytes().to_vec();
            p.extend_from_slice(param("reason").unwrap_or_default().as_bytes());
            send(s, 0x8, false, &p)?;
            close_sent = true;
        }
        "/deflate" => {
            send(s, 0x1, true, &[0xf2, 0x48, 0xcd, 0xc9, 0xc9, 0x07, 0x00])?;
            send(s, 0x1, true, &[0xf2, 0x00, 0x11, 0x00, 0x00])?;
            send(s, 0x8, false, &[0x03, 0xe8, b'd', b'o', b'n', b'e'])?;
            close_sent = true;
        }
        "/ping" => send(s, 0x9, false, b"p")?,
        "/headers" => {
            let keep = ["upgrade", "connection", "sec-websocket-version", "sec-websocket-extensions", "pragma", "cache-control", "accept-language"];
            let mut fields: Vec<String> = headers.iter().filter(|(k, _)| keep.contains(&k.as_str())).map(|(k, v)| format!("{k}={v}")).collect();
            fields.push(format!("key={}", get("sec-websocket-key").map_or(0, |k| k.len())));
            send(s, 0x1, false, fields.join("\n").as_bytes())?;
        }
        _ => {}
    }
    // Client frames until the close handshake ends.
    loop {
        let Some((op, payload)) = read_frame(r)? else { return Ok(()) };
        match op {
            0x1 | 0x2 => send(s, op, false, &payload)?,
            0x8 => {
                // Echo the code, unless this answers our own close.
                if !close_sent {
                    let _ = send(s, 0x8, false, &payload[..payload.len().min(2)]);
                }
                return Ok(());
            }
            0xA => send(s, 0x1, false, format!("pong:{}", String::from_utf8_lossy(&payload)).as_bytes())?,
            _ => {}
        }
    }
}

fn send(s: &mut TcpStream, op: u8, rsv1: bool, payload: &[u8]) -> std::io::Result<()> {
    let mut f = vec![0x80 | op | if rsv1 { 0x40 } else { 0 }];
    let n = payload.len();
    if n < 126 {
        f.push(u8::try_from(n).unwrap_or(0));
    } else if let Ok(n) = u16::try_from(n) {
        f.push(126);
        f.extend_from_slice(&n.to_be_bytes());
    } else {
        f.push(127);
        f.extend_from_slice(&(n as u64).to_be_bytes());
    }
    f.extend_from_slice(payload);
    s.write_all(&f)
}

/// One masked client frame (unfragmented, as the clients here send).
fn read_frame(r: &mut impl Read) -> std::io::Result<Option<(u8, Vec<u8>)>> {
    let mut h = [0u8; 2];
    if r.read_exact(&mut h).is_err() {
        return Ok(None);
    }
    let mut len = u64::from(h[1] & 0x7f);
    if len == 126 {
        let mut b = [0u8; 2];
        r.read_exact(&mut b)?;
        len = u64::from(u16::from_be_bytes(b));
    } else if len == 127 {
        let mut b = [0u8; 8];
        r.read_exact(&mut b)?;
        len = u64::from_be_bytes(b);
    }
    let mut mask = [0u8; 4];
    if h[1] & 0x80 != 0 {
        r.read_exact(&mut mask)?;
    }
    let mut payload = vec![0u8; usize::try_from(len).unwrap_or(0)];
    r.read_exact(&mut payload)?;
    for (i, b) in payload.iter_mut().enumerate() {
        *b ^= mask[i % 4];
    }
    Ok(Some((h[0] & 0x0f, payload)))
}

fn sse(s: &mut TcpStream, path: &str, last_id: Option<String>) -> std::io::Result<()> {
    let head = |status: &str, ty: &str| format!("HTTP/1.1 {status}\r\nContent-Type: {ty}\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n");
    match path {
        "/sse-404" => s.write_all(format!("{}not found", head("404 Not Found", "text/plain")).as_bytes()),
        "/sse-plain" => s.write_all(format!("{}data: no\n\n", head("200 OK", "text/plain")).as_bytes()),
        "/sse-utf8" => {
            s.write_all(head("200 OK", "text/event-stream; charset=utf-8").as_bytes())?;
            s.write_all("\u{feff}data: héllo ✓\n\n".as_bytes())?;
            std::thread::sleep(Duration::from_secs(2));
            Ok(())
        }
        "/sse" => {
            s.write_all(head("200 OK", "text/event-stream").as_bytes())?;
            if let Some(id) = last_id {
                s.write_all(format!("data: resumed {id}\n\n").as_bytes())?;
                std::thread::sleep(Duration::from_secs(2));
                return Ok(());
            }
            // In pieces, so lines and events cross reads.
            for part in ["retry: 100\n\n: comment\nda", "ta: one\n\n", "event: custom\ndata: two\nid: 7\n\n", "data: multi\ndata: line\n\n", "data: crlf\r\n\r", "\ndata:nospace\n\n"] {
                s.write_all(part.as_bytes())?;
                s.flush()?;
                std::thread::sleep(Duration::from_millis(30));
            }
            Ok(())
        }
        _ => s.write_all(format!("{}?", head("404 Not Found", "text/plain")).as_bytes()),
    }
}
