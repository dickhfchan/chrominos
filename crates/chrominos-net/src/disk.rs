//! The disk half of the HTTP cache (SRS FR-NET-11): fresh responses
//! outlive the process, as in Chromium's `disk_cache`, so a page's
//! versioned scripts and styles (Google serves its 1.2 MB of JavaScript
//! with a one-year `max-age`) are not downloaded again by the next window.
//!
//! One file per URL, named by a 64-bit FNV-1a hash of it. A file starts
//! with a text header — format tag, URL (checked on read, so a hash
//! collision is a miss), final URL, MIME type, status, expiry in Unix
//! seconds — then a blank line and the body. Files are written to a
//! temporary name and renamed, so readers never see a partial entry.
//! Only responses HTTP lets us reuse are stored, and only until they
//! expire: there is no revalidation. The directory is trimmed to
//! [`MAX_BYTES`] (oldest first) when the cache is enabled.

use crate::Resource;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

/// Disk space the cache may use.
const MAX_BYTES: u64 = 512 * 1024 * 1024;
/// Larger responses are not written.
const MAX_ENTRY: usize = 32 * 1024 * 1024;
const TAG: &str = "chrominos-cache 1";

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Keeps fresh responses in `dir` (created if needed) for later runs.
/// The first call wins; later ones are ignored.
pub fn enable_disk_cache(dir: &Path) {
    if std::fs::create_dir_all(dir).is_err() || DIR.set(dir.to_owned()).is_err() {
        return;
    }
    let dir = dir.to_owned();
    std::thread::spawn(move || trim(&dir, MAX_BYTES));
}

/// The disk cache's directory, once enabled.
pub(crate) fn dir() -> Option<&'static Path> {
    DIR.get().map(PathBuf::as_path)
}

/// The stored response for `url` even if it has expired (offline replay).
pub(crate) fn load_any(url: &str) -> Option<Resource> {
    let data = std::fs::read(file_for(url)?).ok()?;
    let split = data.windows(2).position(|w| w == b"\n\n")?;
    let header = std::str::from_utf8(&data[..split]).ok()?;
    let mut lines = header.lines();
    let (tag, key, final_url, mime, status) = (lines.next()?, lines.next()?, lines.next()?, lines.next()?, lines.next()?);
    if tag != TAG || key != url {
        return None;
    }
    let (mime, charset) = split_mime(mime);
    Some(Resource {
        url: Url::parse(final_url).ok()?,
        mime_type: mime,
        body: data[split + 2..].to_vec(),
        status: status.parse().ok()?,
        charset,
    })
}

/// The stored MIME line: the type, with `;charset=…` when there was one.
fn split_mime(line: &str) -> (String, Option<String>) {
    (line.split(';').next().unwrap_or("").to_owned(), crate::encoding::charset_param(line))
}

fn file_for(url: &str) -> Option<PathBuf> {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in url.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    Some(DIR.get()?.join(format!("{h:016x}")))
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The stored response for `url` and how long it stays fresh, if any.
pub(crate) fn load(url: &str) -> Option<(Resource, Duration)> {
    let path = file_for(url)?;
    let data = std::fs::read(&path).ok()?;
    let split = data.windows(2).position(|w| w == b"\n\n")?;
    let header = std::str::from_utf8(&data[..split]).ok()?;
    let mut lines = header.lines();
    let (tag, key, final_url, mime, status, expires) =
        (lines.next()?, lines.next()?, lines.next()?, lines.next()?, lines.next()?, lines.next()?);
    if tag != TAG || key != url {
        return None;
    }
    let left = expires.parse::<u64>().ok()?.checked_sub(unix_now()).filter(|&s| s > 0);
    let Some(left) = left else {
        let _ = std::fs::remove_file(&path); // expired
        return None;
    };
    let (mime, charset) = split_mime(mime);
    let res = Resource {
        url: Url::parse(final_url).ok()?,
        mime_type: mime,
        body: data[split + 2..].to_vec(),
        status: status.parse().ok()?,
        charset,
    };
    Some((res, Duration::from_secs(left)))
}

/// Stores `res` for `url`, fresh for `fresh`.
pub(crate) fn store(url: &str, res: &Resource, fresh: Duration) {
    let Some(path) = file_for(url) else { return };
    if res.body.len() > MAX_ENTRY || fresh < Duration::from_secs(1) || url.contains('\n') {
        return;
    }
    let mime = res.charset.as_ref().map_or_else(|| res.mime_type.clone(), |c| format!("{};charset={c}", res.mime_type));
    let header = format!("{TAG}\n{url}\n{}\n{mime}\n{}\n{}\n\n", res.url, res.status, unix_now() + fresh.as_secs());
    let mut data = header.into_bytes();
    data.extend_from_slice(&res.body);
    let tmp = path.with_extension(format!("tmp{:?}", std::thread::current().id()).replace(|c: char| !c.is_ascii_alphanumeric(), ""));
    if std::fs::write(&tmp, &data).is_ok() && std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Deletes the least recently written entries until `dir` holds at most
/// three quarters of `max` bytes, if it holds more than `max`.
/// Every file under `dir` (its subdirectories too: compiled scripts are
/// kept in one), with when it was last written and its size.
fn files_under(dir: &Path, out: &mut Vec<(SystemTime, u64, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.filter_map(Result::ok) {
        let Ok(m) = e.metadata() else { continue };
        if m.is_dir() {
            files_under(&e.path(), out);
        } else if m.is_file() {
            out.push((m.modified().unwrap_or(UNIX_EPOCH), m.len(), e.path()));
        }
    }
}

/// Bytes the cache's directory holds that were written at or after
/// `since` (Delete browsing data's counter).
#[must_use]
pub fn size_since(since: SystemTime) -> u64 {
    let Some(dir) = dir() else { return 0 };
    let mut files = Vec::new();
    files_under(dir, &mut files);
    files.iter().filter(|f| f.0 >= since).map(|f| f.1).sum()
}

/// Deletes what the cache's directory holds written at or after `since`.
pub fn delete_since(since: SystemTime) {
    let Some(dir) = dir() else { return };
    let mut files = Vec::new();
    files_under(dir, &mut files);
    for (_, _, path) in files.into_iter().filter(|f| f.0 >= since) {
        let _ = std::fs::remove_file(path);
    }
}

fn trim(dir: &Path, max: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (m.modified().unwrap_or(UNIX_EPOCH), m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= max {
        return;
    }
    files.sort();
    for (_, len, path) in files {
        if total <= max / 4 * 3 {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_round_trip_and_expire() {
        let dir = std::env::temp_dir().join(format!("chrominos-disk-cache-test-{}", std::process::id()));
        enable_disk_cache(&dir);
        let url = "https://cache.test/disk.js";
        let res = Resource {
            url: Url::parse("https://cdn.test/disk.js").unwrap(),
            mime_type: "text/javascript".into(),
            body: b"a\n\nb".to_vec(),
            status: 200,
            charset: Some("gbk".into()),
        };
        store(url, &res, Duration::from_secs(600));
        let (back, left) = load(url).expect("stored");
        assert_eq!(back, res);
        assert!(left > Duration::from_secs(590) && left <= Duration::from_secs(600));
        assert!(load("https://cache.test/other").is_none());
        // An entry whose file has gone (trimmed, cleared by another
        // process) is a miss, to be fetched again, not a failed load.
        let gone = "https://cache.test/gone.js";
        store(gone, &res, Duration::from_secs(600));
        std::fs::remove_file(file_for(gone).unwrap()).unwrap();
        assert!(load(gone).is_none());
        assert!(load_any(gone).is_none());
        // An expired entry is a miss, and is removed.
        let stale = "https://cache.test/stale.js";
        store(stale, &res, Duration::from_secs(1));
        let path = file_for(stale).unwrap();
        let data = std::fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&data).replace(&format!("\n{}\n\n", unix_now() + 1), "\n1\n\n");
        std::fs::write(&path, text).unwrap();
        assert!(load(stale).is_none());
        assert!(!path.exists());
        // Trimming removes the oldest entries first.
        trim(&dir, 1);
        assert!(load(url).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
