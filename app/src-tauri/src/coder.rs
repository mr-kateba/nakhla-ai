//! Code completion while typing in VS Code (Continue's "autocomplete"), port of the Electron app's
//! coder.js: a small coding model run by a second llama-server, only while the user wants it.
//! - Model: the one llama.cpp's own "--fim-qwen-1.5b-default" preset uses,
//!   ggml-org/Qwen2.5-Coder-1.5B-Q8_0-GGUF (Apache-2.0, about 1.6 GB), downloaded by llama-server
//!   itself into `vscode/coder` (not `models/`, so it never shows up as a chat model). A copy the
//!   Electron app downloaded is used in place.
//! - Server: 127.0.0.1, a key that stays the same (it is written into Continue's settings), a port
//!   that stays the same when free, and it leaves memory after 5 idle minutes.
//! - Continue (provider "llama.cpp") picks the Qwen coder fill-in-the-middle template from a model
//!   name with "qwen" and "coder" in it.

use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const HF_REPO: &str = "ggml-org/Qwen2.5-Coder-1.5B-Q8_0-GGUF";
pub const HF_FILE: &str = "qwen2.5-coder-1.5b-q8_0.gguf";
pub const MODEL_NAME: &str = "qwen2.5-coder-1.5b";
const PREFERRED_PORT: u16 = 18090;
const IDLE_SECONDS: u32 = 300;

/// `vscode/studio.json`: {codeComplete, coderKey}.
fn state_file(data: &Path) -> PathBuf {
    crate::vscode::root(data).join("studio.json")
}

pub fn enabled(data: &Path) -> bool {
    crate::util::read_json::<Value>(&state_file(data))["codeComplete"].as_bool().unwrap_or(false)
}

pub fn set_enabled(data: &Path, on: bool) {
    let mut v: Value = crate::util::read_json(&state_file(data));
    if !v.is_object() {
        v = json!({});
    }
    v["codeComplete"] = json!(on);
    let _ = crate::util::write_json(&state_file(data), &v);
}

/// The server's fixed key (48 hex), made once.
pub fn key(data: &Path) -> String {
    let mut v: Value = crate::util::read_json(&state_file(data));
    if let Some(k) = v["coderKey"].as_str().filter(|k| k.len() == 48 && k.chars().all(|c| c.is_ascii_hexdigit())) {
        return k.to_string();
    }
    let k = crate::util::random_hex(48);
    if !v.is_object() {
        v = json!({});
    }
    v["coderKey"] = json!(k);
    let _ = crate::util::write_json(&state_file(data), &v);
    k
}

/// A model file already on this computer (test override, or the Electron app's HF cache).
fn existing_model() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("NAKHLA_AI_CODER_MODEL") {
        return Some(PathBuf::from(p));
    }
    let cache = format!("models--{}", HF_REPO.replace('/', "--"));
    crate::voice::old_roots().iter().find_map(|r| crate::voice::find_file(&r.join("models").join(&cache).join("snapshots"), HF_FILE, 1))
}

pub fn args(model: Option<&Path>, port: u16) -> Vec<String> {
    let mut a: Vec<String> = match model {
        Some(m) => vec!["-m".into(), m.to_string_lossy().into()],
        None => vec!["--hf-repo".into(), HF_REPO.into(), "--hf-file".into(), HF_FILE.into()],
    };
    for x in ["-c", "8192", "-b", "1024", "-ub", "1024", "--cache-reuse", "256", "--host", "127.0.0.1"] {
        a.push(x.into());
    }
    a.extend(["--port".into(), port.to_string(), "--no-webui".into(), "--sleep-idle-seconds".into(), IDLE_SECONDS.to_string()]);
    a
}

fn port_free(p: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", p)).is_ok()
}

struct Running {
    child: Child,
    port: u16,
}

pub struct Coder {
    cur: Mutex<Option<Running>>,
    start: Mutex<()>,
}

pub fn coder() -> &'static Coder {
    static C: OnceLock<Coder> = OnceLock::new();
    C.get_or_init(|| Coder { cur: Mutex::new(None), start: Mutex::new(()) })
}

impl Coder {
    pub fn running(&self) -> Option<u16> {
        let mut g = self.cur.lock().unwrap();
        let r = g.as_mut()?;
        matches!(r.child.try_wait(), Ok(None)).then_some(r.port)
    }

    /// The running server's (port, key), started when needed. The first start downloads the
    /// model, so it may take a while (up to 30 minutes).
    pub fn ensure(&self, data: &Path, engine_dir: &Path) -> Result<(u16, String), String> {
        let _one = self.start.lock().unwrap();
        let k = key(data);
        if let Some(p) = self.running() {
            return Ok((p, k));
        }
        self.stop();
        let exe = crate::engines::llamacpp::installed(engine_dir).ok_or("coder-failed: no engine")?;
        let port = if port_free(PREFERRED_PORT) { PREFERRED_PORT } else { crate::util::free_port() };
        let cache = crate::vscode::root(data).join("coder");
        std::fs::create_dir_all(&cache).map_err(|e| format!("coder-failed: {e}"))?;
        let model = existing_model();
        let mut cmd = crate::util::hidden(&exe);
        cmd.args(args(model.as_deref(), port)).current_dir(exe.parent().unwrap_or(Path::new("."))).env("LLAMA_CACHE", &cache).env("LLAMA_API_KEY", &k).stdout(Stdio::null()).stderr(Stdio::piped());
        if let Ok(hf) = std::env::var("NAKHLA_AI_HF_ENDPOINT") {
            cmd.env("HF_ENDPOINT", hf);
        }
        let mut child = cmd.spawn().map_err(|e| format!("coder-failed: {e}"))?;
        let log = Arc::new(Mutex::new(String::new()));
        if let Some(mut err) = child.stderr.take() {
            let log = log.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = err.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let mut l = log.lock().unwrap();
                    l.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if l.len() > 8000 {
                        let cut = (l.len() - 4000..l.len()).find(|i| l.is_char_boundary(*i)).unwrap_or(l.len());
                        *l = l[cut..].to_string();
                    }
                }
            });
        }
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(30 * 60) {
            if !matches!(child.try_wait(), Ok(None)) {
                let l = log.lock().unwrap();
                let tail: String = l.chars().rev().take(800).collect::<Vec<_>>().into_iter().rev().collect();
                return Err(format!("coder-failed: {tail}"));
            }
            let (code, body) = crate::util::probe(&format!("http://127.0.0.1:{port}/health"), None);
            if code == 200 && body.is_some_and(|b| b["status"] == "ok") {
                *self.cur.lock().unwrap() = Some(Running { child, port });
                return Ok((port, k));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        crate::util::kill_child(&mut child);
        Err("coder-failed: timeout".into())
    }

    pub fn stop(&self) {
        if let Some(mut r) = self.cur.lock().unwrap().take() {
            crate::util::kill_child(&mut r.child);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_match_the_electron_app() {
        let a = args(None, 18090).join(" ");
        assert!(a.starts_with("--hf-repo ggml-org/Qwen2.5-Coder-1.5B-Q8_0-GGUF --hf-file qwen2.5-coder-1.5b-q8_0.gguf -c 8192"));
        assert!(a.contains("--host 127.0.0.1 --port 18090 --no-webui --sleep-idle-seconds 300"));
        assert!(args(Some(Path::new("m.gguf")), 1).join(" ").starts_with("-m m.gguf -c"));
    }

    #[test]
    fn key_and_switch_are_kept() {
        let d = std::env::temp_dir().join(format!("nakhla-coder-{}", crate::util::random_hex(6)));
        let k = key(&d);
        assert_eq!(k.len(), 48);
        assert_eq!(key(&d), k);
        assert!(!enabled(&d));
        set_enabled(&d, true);
        assert!(enabled(&d));
        assert_eq!(key(&d), k);
        let _ = std::fs::remove_dir_all(d);
    }
}
