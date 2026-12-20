//! Speech to text for the chat's microphone button (port of the Electron app's voice.js), with
//! whisper.cpp (MIT): its whisper-server program and a multilingual model.
//! - Program: "whisper-bin-x64.zip" from the newest ggml-org/whisper.cpp release that has it,
//!   checked by GitHub's sha256 digest when given.
//! - Model: ggerganov/whisper.cpp on Hugging Face, checked by its sha256.
//! - The page sends a 16 kHz mono WAV; it goes to http://127.0.0.1:<port>/inference.
//! - The program and models the Electron app already downloaded (%APPDATA%\Nakhla AI\voice or
//!   %APPDATA%\Blazma AI\voice) are used in place, read only.
//! - On NVIDIA cards with room to spare it runs on the card with the llama.cpp engine's CUDA files,
//!   and lets the card go 8 s after use; on the processor it stops after 5 idle minutes.

use crate::settings::Settings;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const RELEASES_API: &str = "https://api.github.com/repos/ggml-org/whisper.cpp/releases?per_page=20";
const ASSET: &str = "whisper-bin-x64.zip";
const EXE: &str = if cfg!(windows) { "whisper-server.exe" } else { "whisper-server" };
pub const MODELS: [(&str, &str); 2] = [("small", "ggml-small-q5_1.bin"), ("turbo", "ggml-large-v3-turbo-q5_0.bin")];
const IDLE: Duration = Duration::from_secs(5 * 60);
const GPU_IDLE: Duration = Duration::from_secs(8);
pub const MAX_WAV_BYTES: usize = 40 * 1024 * 1024; // about 20 minutes of 16 kHz mono audio

fn hf() -> String {
    std::env::var("NAKHLA_AI_HF_ENDPOINT").unwrap_or_else(|_| "https://huggingface.co".into()).trim_end_matches('/').to_string()
}

/// The Electron app's data folders (read only). `NAKHLA_AI_OLD_DATA` replaces them in tests.
pub fn old_roots() -> Vec<PathBuf> {
    if let Some(p) = std::env::var_os("NAKHLA_AI_OLD_DATA") {
        return vec![PathBuf::from(p)];
    }
    let Some(roaming) = std::env::var_os("APPDATA").map(PathBuf::from) else { return vec![] };
    vec![roaming.join("Nakhla AI"), roaming.join("Blazma AI")]
}

/// A file named `name` in `dir` or up to `depth` folders below it.
pub fn find_file(dir: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    let here = dir.join(name);
    if here.is_file() {
        return Some(here);
    }
    if depth == 0 {
        return None;
    }
    let mut subs: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    subs.sort();
    subs.iter().rev().find_map(|d| find_file(d, name, depth - 1))
}

pub fn model_name(kind: &str) -> &'static str {
    MODELS.iter().find(|m| m.0 == kind).map(|m| m.1).unwrap_or(MODELS[0].1)
}

pub fn installed_exe(data: &Path) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("NAKHLA_AI_WHISPER_SERVER") {
        return Some(PathBuf::from(p));
    }
    find_file(&data.join("voice").join("bin"), EXE, 3).or_else(|| old_roots().iter().find_map(|r| find_file(&r.join("voice").join("bin"), EXE, 3)))
}

/// Where a downloaded model goes (our own folder).
fn model_target(data: &Path, kind: &str) -> PathBuf {
    data.join("voice").join("models").join(model_name(kind))
}

pub fn model_file(data: &Path, kind: &str) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("NAKHLA_AI_WHISPER_MODEL") {
        return Some(PathBuf::from(p));
    }
    let own = model_target(data, kind);
    if own.is_file() {
        return Some(own);
    }
    old_roots().iter().map(|r| r.join("voice").join("models").join(model_name(kind))).find(|p| p.is_file())
}

/// The spoken language: Arabic with the Arabic interface (left to detection, whisper often takes
/// Libyan or Gulf speech for Persian or Urdu), detection with the English one, or the user's choice.
pub fn language(s: &Settings) -> String {
    if let Ok(v) = std::env::var("NAKHLA_AI_VOICE_LANG") {
        return v;
    }
    if !s.voice_lang.is_empty() && s.voice_lang != "ui" {
        return s.voice_lang.clone();
    }
    if s.lang == "en" { "auto".into() } else { "ar".into() }
}

fn fake_url() -> Option<String> {
    std::env::var("NAKHLA_AI_WHISPER_URL").ok().filter(|u| !u.is_empty())
}

pub fn status(data: &Path, kind: &str) -> Value {
    if fake_url().is_some() {
        return json!({"program": true, "model": true, "modelKind": kind, "reused": false});
    }
    let exe = installed_exe(data);
    let model = model_file(data, kind);
    let own = |p: &Option<PathBuf>| p.as_ref().is_some_and(|p| p.starts_with(data));
    json!({"program": exe.is_some(), "model": model.is_some(), "modelKind": kind, "reused": (exe.is_some() && !own(&exe)) || (model.is_some() && !own(&model))})
}

/// Downloads what is missing. `progress(stage, done, total)`, stage "program" | "model".
pub fn install(data: &Path, kind: &str, cancel: &AtomicBool, mut progress: impl FnMut(&str, u64, u64)) -> Result<Value, String> {
    let root = data.join("voice");
    if installed_exe(data).is_none() {
        let rels = crate::util::get_json(RELEASES_API).map_err(|e| format!("voice-install: {e}"))?;
        let rel = rels.as_array().into_iter().flatten().find(|r| r["draft"] != json!(true) && r["assets"].as_array().is_some_and(|a| a.iter().any(|x| x["name"] == ASSET))).ok_or(format!("voice-install: {ASSET} not found in recent releases"))?;
        let asset = rel["assets"].as_array().unwrap().iter().find(|x| x["name"] == ASSET).unwrap();
        let sha = crate::engines::digest_sha(asset);
        let size = asset["size"].as_u64();
        let zip = root.join("downloads").join(ASSET);
        crate::download::download(asset["browser_download_url"].as_str().unwrap_or(""), &zip, size, sha.as_deref(), cancel, |d, t| progress("program", d, t)).map_err(|e| e.to_string())?;
        let tag: String = rel["tag_name"].as_str().unwrap_or("whisper").chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' }).collect();
        let target = root.join("bin").join(tag);
        let _ = std::fs::remove_dir_all(&target);
        crate::engines::unzip(&zip, &target)?;
        let _ = std::fs::remove_file(&zip);
        if find_file(&target, EXE, 3).is_none() {
            return Err(format!("voice-install: {EXE} not in {ASSET}"));
        }
    }
    if model_file(data, kind).is_none() {
        let name = model_name(kind);
        let tree = crate::util::get_json(&format!("{}/api/models/ggerganov/whisper.cpp/tree/main", hf())).map_err(|e| format!("voice-install: {e}"))?;
        let entry = tree.as_array().into_iter().flatten().find(|f| f["path"] == name).ok_or(format!("voice-install: {name} not found"))?;
        let size = entry["lfs"]["size"].as_u64().ok_or("voice-install: no size")?;
        let sha = entry["lfs"]["oid"].as_str().map(String::from);
        crate::download::download(&format!("{}/ggerganov/whisper.cpp/resolve/main/{name}", hf()), &model_target(data, kind), Some(size), sha.as_deref(), cancel, |d, t| progress("model", d, t)).map_err(|e| e.to_string())?;
    }
    Ok(status(data, kind))
}

/// A 16-bit WAV as made by the page (RIFF/WAVE header), within the size limit.
pub fn check_wav(wav: &[u8]) -> Result<(), String> {
    if wav.len() < 44 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err("voice-bad-audio".into());
    }
    if wav.len() > MAX_WAV_BYTES {
        return Err("voice-bad-audio: too long".into());
    }
    Ok(())
}

/// whisper-server's form: response_format, temperature, language, prompt?, file.
pub fn multipart(boundary: &str, wav: &[u8], format: &str, lang: &str, prompt: &str) -> Vec<u8> {
    let field = |n: &str, v: &str| format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{n}\"\r\n\r\n{v}\r\n");
    let mut head = field("response_format", format) + &field("temperature", "0.0") + &field("language", lang);
    if !prompt.is_empty() {
        head += &field("prompt", prompt);
    }
    head += &format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n");
    let mut body = head.into_bytes();
    body.extend_from_slice(wav);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text of a json answer, or the timed pieces of a verbose_json one.
pub fn read_answer(res: &Value, segments: bool) -> Result<Value, String> {
    if let Some(e) = res.get("error") {
        return Err(format!("voice-failed: {}", e.as_str().map(String::from).unwrap_or(e.to_string())));
    }
    if !segments {
        return Ok(json!(squash(res["text"].as_str().unwrap_or(""))));
    }
    let num = |v: &Value, centi: &Value| v.as_f64().or(centi.as_f64().map(|t| t / 100.0)).unwrap_or(0.0);
    let mut out: Vec<Value> = res["segments"].as_array().into_iter().flatten().filter_map(|x| {
        let text = squash(x["text"].as_str().unwrap_or(""));
        let noise = (text.starts_with('[') && text.ends_with(']')) || (text.starts_with('(') && text.ends_with(')'));
        (!text.is_empty() && !noise).then(|| json!({"start": num(&x["start"], &x["t0"]), "end": num(&x["end"], &x["t1"]), "text": text}))
    }).collect();
    if out.is_empty() {
        if let Some(t) = res["text"].as_str().map(squash).filter(|t| !t.is_empty()) {
            out.push(json!({"start": 0, "end": 0, "text": t}));
        }
    }
    Ok(json!(out))
}

fn post(base: &str, wav: &[u8], format: &str, lang: &str, prompt: &str) -> Result<Value, String> {
    let boundary = format!("----nakhla{}", crate::util::random_hex(12));
    let body = multipart(&boundary, wav, format, lang, prompt);
    let minutes = if format == "json" { 5 } else { 30 };
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout_read(Duration::from_secs(minutes * 60)).build();
    let resp = agent.post(&format!("{base}/inference")).set("Content-Type", &format!("multipart/form-data; boundary={boundary}")).send_bytes(&body).map_err(|e| match e {
        ureq::Error::Status(c, r) => format!("voice-failed: http {c} {}", r.into_string().unwrap_or_default().chars().take(300).collect::<String>()),
        e => format!("voice-failed: {e}"),
    })?;
    resp.into_json::<Value>().map_err(|e| format!("voice-failed: {e}"))
}

struct Server {
    child: Child,
    port: u16,
    model: PathBuf,
    lang: String,
    gpu: bool,
}

/// The one whisper-server of the app.
pub struct Whisper {
    server: Mutex<Option<Server>>,
    start: Mutex<()>,
    gen: AtomicU64,
    gpu_failed: AtomicBool,
    pub cancel: Arc<AtomicBool>,
}

pub fn whisper() -> &'static Whisper {
    static W: OnceLock<Whisper> = OnceLock::new();
    W.get_or_init(|| Whisper { server: Mutex::new(None), start: Mutex::new(()), gen: AtomicU64::new(0), gpu_failed: AtomicBool::new(false), cancel: Arc::new(AtomicBool::new(false)) })
}

/// Free memory on the graphics card (MiB), 0 without nvidia-smi.
fn free_vram_mib() -> u64 {
    let mut c = crate::util::hidden("nvidia-smi");
    c.args(["--query-gpu=memory.free", "--format=csv,noheader,nounits"]);
    let (ok, out) = crate::util::run_capture(c, Duration::from_secs(3));
    if !ok {
        return 0;
    }
    out.split_whitespace().filter_map(|x| x.parse::<u64>().ok()).max().unwrap_or(0)
}

/// On NVIDIA cards: whisper's own files copied to voice/gpu, run with the llama.cpp engine's
/// folder (ggml + CUDA) — no second CUDA download. Only with ~1.5 GB free on the card.
fn gpu_launch(data: &Path, exe: &Path, engine_dir: &Path) -> Option<(PathBuf, PathBuf)> {
    if std::env::var_os("NAKHLA_AI_VOICE_CPU").is_some() || whisper().gpu_failed.load(Ordering::Relaxed) {
        return None;
    }
    let engine = crate::engines::llamacpp::installed(engine_dir)?.parent()?.to_path_buf();
    if !engine.join("ggml-cuda.dll").exists() || free_vram_mib() < 1500 {
        return None;
    }
    let from = exe.parent()?;
    let dir = data.join("voice").join("gpu");
    std::fs::create_dir_all(&dir).ok()?;
    let exe_name = exe.file_name()?.to_string_lossy().to_string();
    for e in std::fs::read_dir(from).ok()?.flatten() {
        let f = e.file_name().to_string_lossy().to_string();
        let l = f.to_lowercase();
        let is_exe = l.ends_with(".exe");
        if !(is_exe || l.ends_with(".dll")) || l.starts_with("ggml") || (is_exe && f != exe_name) {
            continue;
        }
        let dst = dir.join(&f);
        let (a, b) = (e.metadata().ok()?, std::fs::metadata(&dst).ok());
        if b.is_none_or(|b| b.len() != a.len() || b.modified().ok() < a.modified().ok()) {
            std::fs::copy(e.path(), &dst).ok()?;
        }
    }
    Some((dir.join(exe_name), engine))
}

impl Whisper {
    fn alive(s: &mut Server) -> bool {
        matches!(s.child.try_wait(), Ok(None))
    }

    /// The running server's port, started when needed (one start at a time).
    fn ensure(&self, data: &Path, exe: &Path, model: &Path, lang: &str, engine_dir: &Path) -> Result<(u16, bool), String> {
        let _one = self.start.lock().unwrap();
        {
            let mut g = self.server.lock().unwrap();
            if let Some(s) = g.as_mut() {
                if Self::alive(s) && s.model == model && s.lang == lang {
                    return Ok((s.port, s.gpu));
                }
            }
        }
        self.stop();
        match self.start(data, exe, model, lang, gpu_launch(data, exe, engine_dir)) {
            Err(e) if e == "gpu" => {
                self.gpu_failed.store(true, Ordering::Relaxed);
                self.start(data, exe, model, lang, None)
            }
            r => r,
        }
    }

    fn start(&self, _data: &Path, exe: &Path, model: &Path, lang: &str, gpu: Option<(PathBuf, PathBuf)>) -> Result<(u16, bool), String> {
        let port = crate::util::free_port();
        let is_gpu = gpu.is_some();
        let (prog, cwd) = gpu.clone().unwrap_or((exe.to_path_buf(), exe.parent().unwrap_or(Path::new(".")).to_path_buf()));
        let mut cmd = crate::util::hidden(&prog);
        cmd.args(["-m", &model.to_string_lossy(), "--host", "127.0.0.1", "--port", &port.to_string(), "-l", lang]).current_dir(&cwd).stdout(Stdio::null()).stderr(Stdio::piped());
        if is_gpu {
            cmd.env("PATH", format!("{};{}", cwd.display(), std::env::var("PATH").unwrap_or_default()));
        }
        let mut child = cmd.spawn().map_err(|e| format!("voice-failed: {e}"))?;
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
                    if l.len() > 6000 {
                        let cut = l.len() - 3000;
                        let cut = (cut..l.len()).find(|i| l.is_char_boundary(*i)).unwrap_or(l.len());
                        *l = l[cut..].to_string();
                    }
                }
            });
        }
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(120) {
            if !matches!(child.try_wait(), Ok(None)) {
                if is_gpu {
                    return Err("gpu".into()); // an older card or missing files: the processor from now on
                }
                let l = log.lock().unwrap();
                return Err(format!("voice-failed: {}", &l[l.len().saturating_sub(600)..].chars().collect::<String>()));
            }
            if matches!(crate::util::agent().get(&format!("http://127.0.0.1:{port}/")).timeout(Duration::from_secs(1)).call(), Ok(_) | Err(ureq::Error::Status(..))) {
                *self.server.lock().unwrap() = Some(Server { child, port, model: model.to_path_buf(), lang: lang.into(), gpu: is_gpu });
                return Ok((port, is_gpu));
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        crate::util::kill_child(&mut child);
        Err("voice-failed: timeout".into())
    }

    /// wav: 16 kHz mono PCM WAV bytes. Text, or with `segments` the timed pieces.
    #[allow(clippy::too_many_arguments)]
    pub fn transcribe(&'static self, data: &Path, s: &Settings, engine_dir: &Path, wav: &[u8], segments: bool, lang: Option<String>, prompt: &str) -> Result<Value, String> {
        check_wav(wav)?;
        // Files (segments) are long enough for whisper to tell the language itself.
        let lang = lang.filter(|l| !l.is_empty()).unwrap_or_else(|| if segments { "auto".into() } else { language(s) });
        let format = if segments { "verbose_json" } else { "json" };
        if let Some(url) = fake_url() {
            return read_answer(&post(url.trim_end_matches('/'), wav, format, &lang, prompt)?, segments);
        }
        let exe = installed_exe(data).ok_or("voice-missing")?;
        let model = model_file(data, &s.voice_model).ok_or("voice-missing")?;
        let server_lang = language(s);
        self.gen.fetch_add(1, Ordering::SeqCst); // no idle stop while this request runs
        let r = self.ensure(data, &exe, &model, &server_lang, engine_dir).and_then(|(port, _)| post(&format!("http://127.0.0.1:{port}"), wav, format, &lang, prompt));
        let gpu = self.server.lock().unwrap().as_ref().is_some_and(|s| s.gpu);
        let gen = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        std::thread::spawn(move || {
            std::thread::sleep(if gpu { GPU_IDLE } else { IDLE });
            if self.gen.load(Ordering::SeqCst) == gen {
                self.stop();
            }
        });
        read_answer(&r?, segments)
    }

    /// Before the chat model answers: the graphics card goes back to the model.
    pub fn release(&self) {
        let gpu = self.server.lock().unwrap().as_ref().is_some_and(|s| s.gpu);
        if gpu && self.start.try_lock().is_ok() {
            self.stop();
        }
    }

    pub fn stop(&self) {
        if let Some(mut s) = self.server.lock().unwrap().take() {
            crate::util::kill_child(&mut s.child);
        }
    }

    pub fn running(&self) -> bool {
        self.server.lock().unwrap().as_mut().is_some_and(Self::alive)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_follows_settings() {
        let mut s = Settings::default();
        assert_eq!(language(&s), "ar");
        s.lang = "en".into();
        assert_eq!(language(&s), "auto");
        s.voice_lang = "ar".into();
        assert_eq!(language(&s), "ar");
    }

    #[test]
    fn wav_is_checked() {
        assert!(check_wav(b"not audio").is_err());
        let mut w = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        w.resize(44, 0);
        assert!(check_wav(&w).is_ok());
        let mut big = w.clone();
        big.resize(MAX_WAV_BYTES + 1, 0);
        assert!(check_wav(&big).is_err());
    }

    #[test]
    fn form_has_fields_and_file() {
        let b = multipart("XX", b"RIFFdata", "json", "ar", "");
        let s = String::from_utf8_lossy(&b);
        assert!(s.contains("name=\"language\"\r\n\r\nar\r\n"));
        assert!(s.contains("name=\"response_format\"\r\n\r\njson\r\n"));
        assert!(s.contains("filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFdata\r\n--XX--\r\n"));
        assert!(!s.contains("prompt"));
    }

    #[test]
    fn answers_are_read() {
        assert_eq!(read_answer(&json!({"text": "  مرحبا   بك \n"}), false).unwrap(), json!("مرحبا بك"));
        assert!(read_answer(&json!({"error": "bad"}), false).is_err());
        let v = read_answer(&json!({"segments": [{"start": 0.0, "end": 1.5, "text": " hi "}, {"t0": 150, "t1": 300, "text": "[MUSIC]"}, {"t0": 300, "t1": 420, "text": "there"}]}), true).unwrap();
        assert_eq!(v, json!([{"start": 0.0, "end": 1.5, "text": "hi"}, {"start": 3.0, "end": 4.2, "text": "there"}]));
    }

    #[test]
    fn old_folders_are_reused() {
        let tmp = std::env::temp_dir().join(format!("nakhla-voice-{}", crate::util::random_hex(4)));
        let old = tmp.join("old");
        std::fs::create_dir_all(old.join("voice/bin/b1/Release")).unwrap();
        std::fs::write(old.join("voice/bin/b1/Release").join(EXE), b"x").unwrap();
        std::fs::create_dir_all(old.join("voice/models")).unwrap();
        std::fs::write(old.join("voice/models/ggml-small-q5_1.bin"), b"x").unwrap();
        std::env::set_var("NAKHLA_AI_OLD_DATA", &old);
        let data = tmp.join("data");
        let st = status(&data, "small");
        assert_eq!(st["program"], json!(true));
        assert_eq!(st["model"], json!(true));
        assert_eq!(st["reused"], json!(true));
        assert_eq!(status(&data, "turbo")["model"], json!(false));
        std::env::remove_var("NAKHLA_AI_OLD_DATA");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
