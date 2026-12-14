//! WebSocket framing (RFC 6455) over a `TcpStream`: the handshake's accept
//! key, and text messages in and out. Only what the DevTools protocol
//! uses: text and continuation frames, ping, pong and close.

use std::io::{self, Read, Write};

/// The `Sec-WebSocket-Accept` value for a client's `Sec-WebSocket-Key`
/// (RFC 6455 §4.2.2).
#[must_use]
pub fn accept_key(key: &str) -> String {
    let mut input = key.trim().as_bytes().to_vec();
    input.extend_from_slice(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let digest = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, &input);
    base64(digest.as_ref())
}

pub(crate) fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// What [`read_message`] got.
#[derive(Debug, PartialEq, Eq)]
pub enum Incoming {
    /// A text message.
    Text(String),
    /// The client closed the connection.
    Close,
}

/// Reads the next text message, answering pings on `w` meanwhile.
///
/// # Errors
/// I/O errors, and messages that are not valid UTF-8.
pub fn read_message(r: &mut impl Read, w: &mut impl Write) -> io::Result<Incoming> {
    let mut message = Vec::new();
    loop {
        let mut head = [0u8; 2];
        r.read_exact(&mut head)?;
        let fin = head[0] & 0x80 != 0;
        let opcode = head[0] & 0x0F;
        let masked = head[1] & 0x80 != 0;
        let len = match head[1] & 0x7F {
            126 => {
                let mut b = [0u8; 2];
                r.read_exact(&mut b)?;
                u64::from(u16::from_be_bytes(b))
            }
            127 => {
                let mut b = [0u8; 8];
                r.read_exact(&mut b)?;
                u64::from_be_bytes(b)
            }
            n => u64::from(n),
        };
        let mut mask = [0u8; 4];
        if masked {
            r.read_exact(&mut mask)?;
        }
        let len = usize::try_from(len).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "frame too large"))?;
        let mut payload = vec![0u8; len];
        r.read_exact(&mut payload)?;
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
        }
        match opcode {
            0x0..=0x2 => {
                message.extend_from_slice(&payload);
                if fin {
                    return String::from_utf8(message).map(Incoming::Text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e));
                }
            }
            0x8 => {
                let _ = write_frame(w, 0x8, &payload);
                return Ok(Incoming::Close);
            }
            0x9 => write_frame(w, 0xA, &payload)?,
            _ => {} // pong, reserved
        }
    }
}

/// Sends a text message (unmasked, as a server does).
///
/// # Errors
/// I/O errors.
pub fn write_text(w: &mut impl Write, text: &str) -> io::Result<()> {
    write_frame(w, 0x1, text.as_bytes())
}

fn write_frame(w: &mut impl Write, opcode: u8, payload: &[u8]) -> io::Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 10);
    frame.push(0x80 | opcode);
    match payload.len() {
        n if n < 126 => frame.push(u8::try_from(n).unwrap_or(0)),
        n if n <= 0xFFFF => {
            frame.push(126);
            frame.extend_from_slice(&u16::try_from(n).unwrap_or(0).to_be_bytes());
        }
        n => {
            frame.push(127);
            frame.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    frame.extend_from_slice(payload);
    w.write_all(&frame)?;
    w.flush()
}

/// A client's frame: masked, as RFC 6455 requires of clients (tests and
/// the DevTools client in the shell's tests).
#[must_use]
pub fn client_frame(text: &str) -> Vec<u8> {
    let mask = [0x12u8, 0x34, 0x56, 0x78];
    let mut frame = vec![0x81];
    let n = text.len();
    if n < 126 {
        frame.push(0x80 | u8::try_from(n).unwrap_or(0));
    } else if n <= 0xFFFF {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&u16::try_from(n).unwrap_or(0).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(n as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    frame.extend(text.bytes().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_key_matches_the_rfc_example() {
        // RFC 6455 §1.3.
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn messages_round_trip() {
        let long = "x".repeat(70_000);
        for text in ["{}", &"y".repeat(300), &long] {
            let frame = client_frame(text);
            let mut sink = Vec::new();
            assert_eq!(read_message(&mut frame.as_slice(), &mut sink).unwrap(), Incoming::Text(text.to_owned()));
        }
        let mut out = Vec::new();
        write_text(&mut out, "hello").unwrap();
        assert_eq!(out, [&[0x81u8, 5][..], b"hello"].concat());
    }
}
