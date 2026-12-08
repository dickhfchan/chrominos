//! Compression Streams (WHATWG Compression): the host side of
//! `CompressionStream` and `DecompressionStream` for the formats `gzip`
//! (RFC 1952), `deflate` (zlib, RFC 1950) and `deflate-raw` (RFC 1951).
//! The prelude collects a stream's chunks and calls in once, at its end.

use crate::engine::HostValue;
use miniz_oxide::inflate::{self, TINFLStatus};

/// `compress(format, bytes)` → bytes, `decompress(format, bytes)` → bytes or
/// an error message. Bytes travel as Latin-1 strings.
pub(crate) fn call(op: &str, args: &[HostValue]) -> HostValue {
    let s = |i: usize| args.get(i).map(|v| v.as_str().into_owned()).unwrap_or_default();
    let (format, data) = (s(0), from_latin1(&s(1)));
    let out = match op {
        "compress" => Ok(compress(&format, &data)),
        _ => decompress(&format, &data),
    };
    match out {
        Ok(bytes) => HostValue::String(latin1(&bytes)),
        Err(msg) => HostValue::Array(vec![HostValue::String(msg.to_owned())]),
    }
}

const LEVEL: u8 = 6;

fn compress(format: &str, data: &[u8]) -> Vec<u8> {
    match format {
        "deflate" => miniz_oxide::deflate::compress_to_vec_zlib(data, LEVEL),
        "deflate-raw" => miniz_oxide::deflate::compress_to_vec(data, LEVEL),
        _ => {
            // gzip: a minimal header (no name, unknown OS as Chrome writes
            // it), the raw deflate data, then CRC-32 and size.
            let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
            out.extend(miniz_oxide::deflate::compress_to_vec(data, LEVEL));
            out.extend(crc32(data).to_le_bytes());
            #[allow(clippy::cast_possible_truncation)]
            out.extend((data.len() as u32).to_le_bytes());
            out
        }
    }
}

fn decompress(format: &str, data: &[u8]) -> Result<Vec<u8>, &'static str> {
    let inflate_err = |e: inflate::DecompressError| match e.status {
        TINFLStatus::FailedCannotMakeProgress => "Junk found after end of compressed data.",
        _ => "The compressed data was not valid.",
    };
    match format {
        "deflate" => inflate::decompress_to_vec_zlib(data).map_err(inflate_err),
        "deflate-raw" => inflate::decompress_to_vec(data).map_err(inflate_err),
        _ => {
            let body = gzip_body(data).ok_or("The compressed data was not valid.")?;
            let (out, used) = inflate_prefix(body).ok_or("The compressed data was not valid.")?;
            let trailer = body.get(used..used + 8).ok_or("The compressed data was not valid.")?;
            let crc = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
            if crc != crc32(&out) {
                return Err("The compressed data was not valid.");
            }
            Ok(out)
        }
    }
}

/// The deflate data after a gzip member's header (RFC 1952 §2.3).
fn gzip_body(d: &[u8]) -> Option<&[u8]> {
    if d.len() < 18 || d[0] != 0x1f || d[1] != 0x8b || d[2] != 8 {
        return None;
    }
    let flags = d[3];
    let mut i = 10;
    if flags & 4 != 0 {
        let n = usize::from(u16::from_le_bytes([*d.get(i)?, *d.get(i + 1)?]));
        i += 2 + n;
    }
    for bit in [8u8, 16] {
        if flags & bit != 0 {
            i += d.get(i..)?.iter().position(|&b| b == 0)? + 1;
        }
    }
    if flags & 2 != 0 {
        i += 2;
    }
    d.get(i..)
}

/// Inflates the raw deflate stream at the start of `d`; returns the output
/// and how many input bytes it used.
fn inflate_prefix(d: &[u8]) -> Option<(Vec<u8>, usize)> {
    use miniz_oxide::inflate::core::{decompress, inflate_flags, DecompressorOxide};
    let mut st = DecompressorOxide::new();
    let mut out = vec![0u8; d.len().saturating_mul(4).max(1024)];
    let (mut inp, mut outp) = (0usize, 0usize);
    loop {
        let (status, used, wrote) =
            decompress(&mut st, &d[inp..], &mut out, outp, inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF);
        inp += used;
        outp += wrote;
        match status {
            TINFLStatus::Done => {
                out.truncate(outp);
                return Some((out, inp));
            }
            TINFLStatus::HasMoreOutput => {
                let n = out.len() * 2;
                out.resize(n, 0);
            }
            _ => return None,
        }
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 };
        }
    }
    !c
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

fn from_latin1(s: &str) -> Vec<u8> {
    s.chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_round_trip_and_crc_matches_known_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        let data = b"hello hello hello compression".repeat(20);
        for f in ["gzip", "deflate", "deflate-raw"] {
            assert_eq!(decompress(f, &compress(f, &data)).unwrap(), data, "{f}");
        }
        assert!(decompress("gzip", b"not gzip at all, really").is_err());
    }
}
