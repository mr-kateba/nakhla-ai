//! Small shared helpers: data folder, JSON files, hidden processes, ports, HTTP.

use serde::{de::DeserializeOwned, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const USER_AGENT: &str = "Nakhla-AI";

/// `%LOCALAPPDATA%\com.blazma.ai` (or `NAKHLA_AI_DATA` for tests). Kept apart from the
/// Electron app's `%APPDATA%\Nakhla AI` / `Blazma AI`, which the migration only reads.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("NAKHLA_AI_DATA") {
        return PathBuf::from(d);
    }
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("com.blazma.ai")
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn read_json<T: DeserializeOwned + Default>(p: &Path) -> T {
    std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Write through a temp file and rename, so a crash never leaves half a file.
pub fn write_json<T: Serialize>(p: &Path, v: &T) -> std::io::Result<()> {
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(v)?)?;
    std::fs::rename(&tmp, p)
}

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A command that never opens a console window.
pub fn hidden(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c.stdin(Stdio::null());
    c
}

/// Run to the end with a time limit; returns (ok, stdout + stderr).
pub fn run_capture(mut cmd: Command, timeout: Duration) -> (bool, String) {
    // Numbered: two programs started in the same millisecond must not share one output file.
    static RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let out_file = std::env::temp_dir().join(format!("nakhla-ai-{}-{}-{n}.log", std::process::id(), now_ms()));
    let Ok(f) = std::fs::File::create(&out_file) else { return (false, String::new()) };
    let Ok(f2) = f.try_clone() else { return (false, String::new()) };
    cmd.stdout(f).stderr(f2);
    let Ok(mut child) = cmd.spawn() else {
        let _ = std::fs::remove_file(&out_file);
        return (false, "spawn failed".into());
    };
    let start = std::time::Instant::now();
    let ok = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.success(),
            Ok(None) if start.elapsed() > timeout => {
                kill_tree(child.id());
                let _ = child.wait();
                break false;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => break false,
        }
    };
    let text = std::fs::read(&out_file).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let _ = std::fs::remove_file(&out_file);
    (ok, text)
}

/// When the process started (FILETIME ticks); with the PID it identifies one process for sure,
/// because PIDs are reused.
pub fn process_start_time(pid: u32) -> Option<u64> {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
        use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let z = || FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut c, mut e, mut k, mut u) = (z(), z(), z(), z());
        let ok = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) != 0;
        CloseHandle(h);
        if ok {
            return Some(((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64);
        }
    }
    None
}

/// Stops a process we started and everything it started (only ever called with our own PIDs).
pub fn kill_tree(pid: u32) {
    let _ = hidden("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

pub fn kill_child(child: &mut Child) {
    kill_tree(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

/// A free loopback port chosen by the system.
pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).unwrap_or(18090)
}

/// The port used last time (kept in `file`) when it is still free, else a new free one (saved).
/// Pages keep their origin, so what they keep in their storage survives a restart.
pub fn sticky_port(file: &std::path::Path) -> u16 {
    let last = std::fs::read_to_string(file).ok().and_then(|s| s.trim().parse::<u16>().ok()).filter(|p| *p >= 1024);
    if let Some(p) = last.filter(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok()) {
        return p;
    }
    let p = free_port();
    let _ = std::fs::write(file, p.to_string());
    p
}

pub fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().user_agent(USER_AGENT).timeout_connect(Duration::from_secs(15)).timeout_read(Duration::from_secs(60)).build()
}

/// GET a JSON document (GitHub, Hugging Face, engine offers).
pub fn get_json(url: &str) -> Result<serde_json::Value, String> {
    let r = agent().get(url).set("Accept", "application/json").call().map_err(|e| format!("network: {e}"))?;
    r.into_json().map_err(|e| format!("network: {e}"))
}

/// A quick loopback probe: status code, or 0 when nothing answers.
pub fn probe(url: &str, key: Option<&str>) -> (u16, Option<serde_json::Value>) {
    let a = ureq::AgentBuilder::new().timeout(Duration::from_secs(3)).build();
    let mut req = a.get(url);
    if let Some(k) = key {
        req = req.set("Authorization", &format!("Bearer {k}"));
    }
    match req.call() {
        Ok(r) => {
            let s = r.status();
            (s, r.into_json().ok())
        }
        Err(ureq::Error::Status(s, r)) => (s, r.into_json().ok()),
        Err(_) => (0, None),
    }
}

pub fn random_hex(n: usize) -> String {
    // RandomState is seeded from the OS random source for every new instance.
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    while out.len() < n {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(now_ms());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out.truncate(n);
    out
}

/// Free bytes on the drive that holds `dir`.
pub fn free_bytes(dir: &Path) -> u64 {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(windows)]
    unsafe {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut avail: u64 = 0;
        if GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) != 0 {
            return avail;
        }
    }
    0
}

/// A path saved inside `dir` (e.g. an engine folder in current.json), found again under `dir` when the
/// data folder was moved or copied: the saved absolute path would point at the old place.
pub fn rebase(dir: &Path, saved: &Path) -> PathBuf {
    let comps: Vec<_> = saved.components().collect();
    if let Some(i) = dir.file_name().and_then(|n| comps.iter().rposition(|c| c.as_os_str() == n)) {
        let local = comps[i + 1..].iter().fold(dir.to_path_buf(), |p, c| p.join(c));
        if local.exists() {
            return local;
        }
    }
    saved.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn programs_run_together_keep_their_own_output() {
        let run = |n: usize| {
            let mut c = hidden("cmd");
            c.args(["/c", "echo", &n.to_string()]);
            run_capture(c, Duration::from_secs(20)).1.trim().to_string()
        };
        let got: Vec<String> = std::thread::scope(|s| (0..16).map(|n| s.spawn(move || run(n))).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).collect());
        assert_eq!(got, (0..16).map(|n| n.to_string()).collect::<Vec<_>>());
    }

    #[test]
    fn rebase_finds_the_copied_folder() {
        let d = std::env::temp_dir().join(format!("nakhla-ai-rebase-{}", now_ms())).join("llamacpp");
        std::fs::create_dir_all(d.join("b1-cuda")).unwrap();
        let old = Path::new("Z:/old/data/engines/llamacpp/b1-cuda");
        assert_eq!(rebase(&d, old), d.join("b1-cuda"));
        assert_eq!(rebase(&d, Path::new("Z:/old/llamacpp/b2-cpu")), PathBuf::from("Z:/old/llamacpp/b2-cpu"));
        let _ = std::fs::remove_dir_all(d.parent().unwrap());
    }
    #[test]
    fn json_roundtrip_is_atomic() {
        let d = std::env::temp_dir().join(format!("nakhla-ai-util-{}", now_ms()));
        let p = d.join("a.json");
        write_json(&p, &serde_json::json!({"x": 1})).unwrap();
        let v: serde_json::Value = read_json(&p);
        assert_eq!(v["x"], 1);
        assert!(!p.with_extension("json.tmp").exists());
        let _ = std::fs::remove_dir_all(d);
    }
    #[test]
    fn hex_has_length() {
        assert_eq!(random_hex(48).len(), 48);
    }
}
