//! Resumable downloads: `<dest>.part` keeps the bytes across stop, app close or a network
//! drop; the next start asks for the rest with `Range`. Size and SHA-256 are checked before
//! the file takes its real name.

use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, PartialEq)]
pub enum DlError {
    Cancelled,
    Network(String),
    Disk(String),
    Verify(String),
}

impl std::fmt::Display for DlError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            DlError::Cancelled => write!(f, "cancelled"),
            DlError::Network(e) => write!(f, "network: {e}"),
            DlError::Disk(e) => write!(f, "disk: {e}"),
            DlError::Verify(e) => write!(f, "verify: {e}"),
        }
    }
}

pub fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

pub fn sha256_file(p: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Downloads `url` to `dest`. `on_progress(done, total)` is called about every 256 KB.
/// Returns Err(Cancelled) with the part file kept when `cancel` is set.
pub fn download(url: &str, dest: &Path, expected_size: Option<u64>, sha256: Option<&str>, cancel: &AtomicBool, mut on_progress: impl FnMut(u64, u64)) -> Result<(), DlError> {
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| DlError::Disk(e.to_string()))?;
    }
    let part = part_path(dest);
    let mut have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if expected_size.is_some_and(|s| have > s) {
        let _ = std::fs::remove_file(&part);
        have = 0;
    }
    if !(expected_size.is_some_and(|s| s == have) && have > 0) {
        let mut req = crate::util::agent().get(url);
        if have > 0 {
            req = req.set("Range", &format!("bytes={have}-"));
        }
        let resp = match req.call() {
            Ok(r) => r,
            // 416: the part already holds everything the server has.
            Err(ureq::Error::Status(416, _)) if have > 0 => return finish(&part, dest, expected_size, sha256),
            Err(e) => return Err(DlError::Network(e.to_string())),
        };
        if resp.status() == 200 && have > 0 {
            have = 0; // the server ignored Range: start again
        }
        let len: u64 = resp.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
        let total = expected_size.unwrap_or(have + len);
        let mut file = std::fs::OpenOptions::new().create(true).write(true).append(have > 0).truncate(have == 0).open(&part).map_err(|e| DlError::Disk(e.to_string()))?;
        let mut reader = resp.into_reader();
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = have;
        on_progress(done, total);
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = file.flush();
                return Err(DlError::Cancelled);
            }
            let n = reader.read(&mut buf).map_err(|e| DlError::Network(e.to_string()))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).map_err(|e| DlError::Disk(e.to_string()))?;
            done += n as u64;
            on_progress(done, total);
        }
        file.flush().map_err(|e| DlError::Disk(e.to_string()))?;
    }
    finish(&part, dest, expected_size, sha256)
}

fn finish(part: &Path, dest: &Path, expected_size: Option<u64>, sha256: Option<&str>) -> Result<(), DlError> {
    let size = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    if let Some(s) = expected_size {
        if size != s {
            // Short: keep it for the next try. Long: it can never be right.
            if size > s {
                let _ = std::fs::remove_file(part);
            }
            return Err(DlError::Network(format!("got {size} of {s} bytes")));
        }
    }
    if let Some(want) = sha256.filter(|s| !s.is_empty()) {
        let got = sha256_file(part).map_err(|e| DlError::Disk(e.to_string()))?;
        if !got.eq_ignore_ascii_case(want) {
            let _ = std::fs::remove_file(part);
            return Err(DlError::Verify("sha256 mismatch".into()));
        }
    }
    let _ = std::fs::remove_file(dest);
    std::fs::rename(part, dest).map_err(|e| DlError::Disk(e.to_string()))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::Arc;

    /// A tiny HTTP server for `body` that honours `Range: bytes=N-` and sends slowly.
    pub fn serve(body: Vec<u8>, ranges: bool) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file.bin", l.local_addr().unwrap());
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let h2 = hits.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                h2.fetch_add(1, Ordering::SeqCst);
                let body = body.clone();
                std::thread::spawn(move || {
                    let mut r = BufReader::new(s.try_clone().unwrap());
                    let mut start = 0usize;
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                            start = v.trim().trim_end_matches('-').parse().unwrap_or(0);
                        }
                    }
                    let mut s = s;
                    let (code, from) = if ranges && start > 0 { ("206 Partial Content", start) } else { ("200 OK", 0) };
                    let chunk = &body[from..];
                    let _ = write!(s, "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", chunk.len());
                    for c in chunk.chunks(64 * 1024) {
                        if s.write_all(c).is_err() {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                });
            }
        });
        (url, hits)
    }

    fn body() -> Vec<u8> {
        (0..3_000_000u32).map(|i| (i % 251) as u8).collect()
    }

    fn sha(b: &[u8]) -> String {
        Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn cancel_then_resume_with_range() {
        let b = body();
        let (url, _) = serve(b.clone(), true);
        let dir = std::env::temp_dir().join(format!("nakhla-dl-{}", crate::util::now_ms()));
        let dest = dir.join("m.gguf");
        let cancel = AtomicBool::new(false);
        let r = download(&url, &dest, Some(b.len() as u64), Some(&sha(&b)), &cancel, |done, _| {
            if done > 1_000_000 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!(r, Err(DlError::Cancelled));
        let kept = std::fs::metadata(part_path(&dest)).unwrap().len();
        assert!(kept > 1_000_000 && kept < b.len() as u64);
        let first = std::cell::Cell::new(0);
        cancel.store(false, Ordering::Relaxed);
        download(&url, &dest, Some(b.len() as u64), Some(&sha(&b)), &cancel, |d, _| {
            if first.get() == 0 {
                first.set(d)
            }
        })
        .unwrap();
        assert_eq!(first.get(), kept, "resumed from the kept bytes");
        assert_eq!(std::fs::read(&dest).unwrap(), b);
        assert!(!part_path(&dest).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn server_without_ranges_restarts_and_bad_hash_is_removed() {
        let b = body();
        let (url, _) = serve(b.clone(), false);
        let dir = std::env::temp_dir().join(format!("nakhla-dl2-{}", crate::util::now_ms()));
        let dest = dir.join("x.bin");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(part_path(&dest), &b[..5000]).unwrap();
        let cancel = AtomicBool::new(false);
        download(&url, &dest, Some(b.len() as u64), None, &cancel, |_, _| {}).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b);
        let dest2 = dir.join("y.bin");
        let r = download(&url, &dest2, None, Some(&"0".repeat(64)), &cancel, |_, _| {});
        assert!(matches!(r, Err(DlError::Verify(_))));
        assert!(!part_path(&dest2).exists() && !dest2.exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
