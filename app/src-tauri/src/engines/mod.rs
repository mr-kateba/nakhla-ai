//! Engines: the programs that run the models. Managed ones (llama.cpp, Magnitude, KoboldCpp)
//! are downloaded into the app's data folder, checked, run hidden on a loopback port, watched
//! (health) and restarted after a crash. Ollama and LM Studio are only found and connected to.
//! Every engine speaks the OpenAI chat API, so the chat code is the same for all.

pub mod koboldcpp;
pub mod llamacpp;
pub mod magnitude;

use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub type Emit = Arc<dyn Fn(&str, Value) + Send + Sync>;
pub type Progress<'a> = &'a mut dyn FnMut(&str, u64, u64);

#[derive(Serialize, Clone, Debug)]
pub struct EngineInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub license: &'static str,
    pub managed: bool,       // downloaded and run by the app
    pub download_mb: u64,    // about how much the first start downloads
    pub models: &'static str, // "gguf" (the shared catalog) | "own" (the engine's own list)
    pub homepage: &'static str,
}

pub fn infos() -> Vec<EngineInfo> {
    vec![
        EngineInfo { id: "llamacpp", name: "llama.cpp", license: "MIT", managed: true, download_mb: 640, models: "gguf", homepage: "https://github.com/ggml-org/llama.cpp" },
        EngineInfo { id: "magnitude", name: "Magnitude", license: "Apache-2.0", managed: true, download_mb: 120, models: "own", homepage: "https://magnitude.dev" },
        EngineInfo { id: "koboldcpp", name: "KoboldCpp", license: "AGPL-3.0", managed: true, download_mb: 630, models: "gguf", homepage: "https://github.com/LostRuins/koboldcpp" },
        EngineInfo { id: "ollama", name: "Ollama", license: "MIT", managed: false, download_mb: 0, models: "own", homepage: "https://ollama.com" },
        EngineInfo { id: "lmstudio", name: "LM Studio", license: "proprietary", managed: false, download_mb: 0, models: "own", homepage: "https://lmstudio.ai" },
    ]
}

/// How to (re)start an engine's server process.
#[derive(Clone, Debug)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
    pub health: String,       // URL that answers 200 when ready
    pub start_timeout: Duration,
}

/// Where the chat goes once an engine is ready.
#[derive(Serialize, Clone, Debug, Default)]
pub struct Connection {
    pub engine: String,
    pub base: String, // OpenAI base, e.g. http://127.0.0.1:18090/v1
    #[serde(skip)]
    pub key: Option<String>,
    pub model: String, // the name sent in each request
    pub model_id: String,
    pub port: u16,
    /// The model was started with its vision projector: messages may carry pictures.
    pub vision: bool,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct EngineState {
    pub engine: String,
    pub phase: String, // stopped | installing | installed | starting | idle (runs, no model yet) | ready | error
    pub stage: String, // download | extract | verify | test | load
    pub done: u64,
    pub total: u64,
    pub model_id: String,
    pub error: Option<String>,
    pub restarts: u32,
}

pub struct Manager {
    pub dir: PathBuf,
    emit: Mutex<Option<Emit>>,
    state: Mutex<EngineState>,
    child: Mutex<Option<Child>>,
    conn: Mutex<Option<Connection>>,
    cancel: Mutex<Arc<AtomicBool>>,
    run_id: AtomicU64,
    log: Mutex<Vec<String>>,
    install_lock: Mutex<()>,
}

pub const MAX_RESTARTS: u32 = 3;

impl Manager {
    pub fn new(dir: PathBuf) -> Arc<Manager> {
        Arc::new(Manager {
            dir,
            emit: Mutex::new(None),
            state: Mutex::new(EngineState { phase: "stopped".into(), ..Default::default() }),
            child: Mutex::new(None),
            conn: Mutex::new(None),
            cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
            run_id: AtomicU64::new(0),
            log: Mutex::new(vec![]),
            install_lock: Mutex::new(()),
        })
    }

    pub fn set_emit(&self, e: Emit) {
        *self.emit.lock().unwrap() = Some(e);
    }

    pub fn engine_dir(&self, id: &str) -> PathBuf {
        self.dir.join("engines").join(id)
    }

    pub fn state(&self) -> EngineState {
        self.state.lock().unwrap().clone()
    }

    pub fn connection(&self) -> Option<Connection> {
        if self.state().phase == "ready" {
            self.conn.lock().unwrap().clone()
        } else {
            None
        }
    }

    /// The running engine even before a model is chosen (Magnitude's own list and downloads).
    pub fn link(&self) -> Option<Connection> {
        if matches!(self.state().phase.as_str(), "ready" | "idle") {
            self.conn.lock().unwrap().clone()
        } else {
            None
        }
    }

    /// Shows why an engine could not even be started.
    pub fn fail(&self, engine: &str, model_id: &str, e: String) {
        self.update(|s| *s = EngineState { engine: engine.into(), model_id: model_id.into(), phase: "error".into(), error: Some(e), ..Default::default() });
    }

    pub fn log_tail(&self) -> String {
        let l = self.log.lock().unwrap();
        l[l.len().saturating_sub(40)..].join("\n")
    }

    fn push_log(&self, line: String) {
        let mut l = self.log.lock().unwrap();
        l.push(line);
        if l.len() > 400 {
            l.remove(0);
        }
    }

    fn update(&self, f: impl FnOnce(&mut EngineState)) {
        let s = {
            let mut st = self.state.lock().unwrap();
            f(&mut st);
            st.clone()
        };
        if let Some(e) = self.emit.lock().unwrap().as_ref() {
            e("engine-state", serde_json::to_value(&s).unwrap_or_default());
        }
    }

    pub fn installed(&self, id: &str) -> bool {
        match id {
            "llamacpp" => llamacpp::installed(&self.engine_dir(id)).is_some(),
            "magnitude" => magnitude::installed(&self.engine_dir(id)).is_some(),
            "koboldcpp" => koboldcpp::installed(&self.engine_dir(id)).is_some(),
            _ => true,
        }
    }

    /// Engines page / onboarding: each engine with whether it is here or reachable.
    pub fn overview(&self, has_nvidia: bool) -> Value {
        let (ollama, lmstudio) = std::thread::scope(|s| {
            let a = s.spawn(|| external_models("ollama").is_some());
            let b = s.spawn(|| external_models("lmstudio").is_some());
            (a.join().unwrap_or(false), b.join().unwrap_or(false))
        });
        let list: Vec<Value> = infos()
            .into_iter()
            .map(|i| {
                let found = match i.id {
                    "ollama" => ollama,
                    "lmstudio" => lmstudio,
                    id => self.installed(id),
                };
                json!({ "info": i, "installed": found, "recommended": i.id == "llamacpp", "nvidia": has_nvidia })
            })
            .collect();
        json!({ "engines": list, "state": self.state() })
    }

    /// Download + check an engine without starting it (onboarding does this while the
    /// model downloads).
    pub fn install(self: &Arc<Self>, id: &str, cuda_major: Option<u32>) -> Result<PathBuf, String> {
        // One install at a time: a start that comes during a background install waits for it.
        let _one = self.install_lock.lock().unwrap_or_else(|e| e.into_inner());
        let cancel = self.cancel.lock().unwrap().clone();
        let dir = self.engine_dir(id);
        let me = self.clone();
        let mut last = Instant::now() - Duration::from_secs(1);
        let mut progress = |stage: &str, done: u64, total: u64| {
            if last.elapsed().as_millis() >= 250 || done == total {
                last = Instant::now();
                let stage = stage.to_string();
                me.update(|s| {
                    s.phase = "installing".into();
                    s.stage = stage;
                    s.done = done;
                    s.total = total;
                });
            }
        };
        match id {
            "llamacpp" => llamacpp::install(&dir, cuda_major, &cancel, &mut progress),
            "magnitude" => magnitude::install(&dir, &cancel, &mut progress),
            "koboldcpp" => koboldcpp::install(&dir, cuda_major.is_some(), &cancel, &mut progress),
            _ => Ok(PathBuf::new()),
        }
    }

    /// Install in the background; the state shows progress, then "installed" or the error.
    pub fn install_bg(self: &Arc<Self>, id: String, cuda_major: Option<u32>) {
        if self.state().phase == "installing" {
            return;
        }
        *self.cancel.lock().unwrap() = Arc::new(AtomicBool::new(false));
        let me = self.clone();
        std::thread::spawn(move || {
            me.update(|s| *s = EngineState { engine: id.clone(), phase: "installing".into(), ..Default::default() });
            let r = me.install(&id, cuda_major);
            me.update(|s| match r {
                Ok(_) => s.phase = "installed".into(),
                Err(e) => {
                    s.phase = if e == "cancelled" { "stopped".into() } else { "error".into() };
                    s.error = Some(e);
                }
            });
        });
    }

    pub fn cancel_install(&self) {
        self.cancel.lock().unwrap().store(true, Ordering::Relaxed);
    }

    /// Install if needed, start hidden, wait for health, then watch it. `model` is a GGUF path
    /// for llama.cpp / KoboldCpp and the engine's own model name otherwise.
    pub fn start(self: &Arc<Self>, engine: String, model_id: String, model: String, opts: StartOptions) {
        let run = self.run_id.fetch_add(1, Ordering::SeqCst) + 1;
        *self.cancel.lock().unwrap() = Arc::new(AtomicBool::new(false));
        self.stop_process();
        let me = self.clone();
        std::thread::spawn(move || {
            me.update(|s| *s = EngineState { engine: engine.clone(), phase: "installing".into(), model_id: model_id.clone(), ..Default::default() });
            let r = me.start_inner(run, &engine, &model_id, &model, &opts);
            if me.run_id.load(Ordering::SeqCst) != run {
                return;
            }
            if let Err(e) = r {
                me.stop_process();
                me.update(|s| {
                    s.phase = "error".into();
                    s.error = Some(e);
                });
            }
        });
    }

    fn start_inner(self: &Arc<Self>, run: u64, engine: &str, model_id: &str, model: &str, opts: &StartOptions) -> Result<(), String> {
        let dir = self.engine_dir(engine);
        let (launch, mut conn) = match engine {
            "llamacpp" => {
                let exe = match llamacpp::installed(&dir) {
                    Some(e) => e,
                    None => self.install(engine, opts.cuda_major)?,
                };
                llamacpp::launch(&exe, Path::new(model), opts)
            }
            "koboldcpp" => {
                let exe = match koboldcpp::installed(&dir) {
                    Some(e) => e,
                    None => self.install(engine, opts.cuda_major)?,
                };
                koboldcpp::launch(&exe, Path::new(model), opts)
            }
            "magnitude" => {
                if magnitude::installed(&dir).is_none() {
                    self.install(engine, None)?;
                }
                magnitude::launch(&dir)?
            }
            "ollama" | "lmstudio" => {
                let base = external_base(engine);
                if external_models(engine).is_none() {
                    return Err(format!("{engine}-not-running"));
                }
                let conn = Connection { engine: engine.into(), base: format!("{base}/v1"), key: None, model: model.into(), model_id: model_id.into(), port: 0, vision: false };
                *self.conn.lock().unwrap() = Some(conn);
                self.update(|s| s.phase = if model.is_empty() { "idle" } else { "ready" }.into());
                self.watch_external(run, engine.to_string());
                return Ok(());
            }
            other => return Err(format!("unknown engine {other}")),
        };
        if self.run_id.load(Ordering::SeqCst) != run {
            return Ok(());
        }
        conn.model_id = model_id.into();
        conn.vision = opts.mmproj.is_some() && engine != "magnitude";
        if engine == "magnitude" {
            conn.model = model.into();
        }
        self.update(|s| {
            s.phase = "starting".into();
            s.stage = "load".into();
            s.done = 0;
            s.total = 0;
        });
        self.spawn(&launch)?;
        self.wait_ready(run, &launch)?;
        if engine == "magnitude" && !model.is_empty() {
            // Load now so the first message does not wait for it.
            magnitude::load(&dir, conn.port, model)?;
        }
        let phase = if engine == "magnitude" && model.is_empty() { "idle" } else { "ready" };
        *self.conn.lock().unwrap() = Some(conn);
        self.update(|s| s.phase = phase.into());
        self.watch(run, launch, phase);
        Ok(())
    }

    fn spawn(&self, l: &Launch) -> Result<(), String> {
        let mut cmd = crate::util::hidden(&l.program);
        cmd.args(&l.args).current_dir(&l.cwd).stdout(Stdio::piped()).stderr(Stdio::piped());
        for (k, v) in &l.env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().map_err(|e| format!("spawn {}: {e}", l.program.display()))?;
        let me_log = |r: Box<dyn std::io::Read + Send>, log: Arc<Mutex<Vec<String>>>| {
            std::thread::spawn(move || {
                use std::io::BufRead;
                for line in std::io::BufReader::new(r).lines().map_while(Result::ok) {
                    let mut l = log.lock().unwrap();
                    l.push(line);
                    if l.len() > 400 {
                        l.remove(0);
                    }
                }
            });
        };
        let shared = Arc::new(Mutex::new(vec![]));
        if let Some(o) = child.stdout.take() {
            me_log(Box::new(o), shared.clone());
        }
        if let Some(e) = child.stderr.take() {
            me_log(Box::new(e), shared.clone());
        }
        // Copy the reader threads' lines into the manager log from time to time.
        *LOG_SINK.lock().unwrap() = Some(shared);
        self.push_log(format!("nakhla: started {} (pid {})", l.program.display(), child.id()));
        // Remembered so a crash of the app does not leave the engine running (cleanup_orphan).
        let pid = child.id();
        let _ = crate::util::write_json(&self.dir.join("engines").join("running.json"), &json!({"pid": pid, "started": crate::util::process_start_time(pid), "program": l.program}));
        *self.child.lock().unwrap() = Some(child);
        Ok(())
    }

    /// An engine left running by an app that crashed or was killed: stop it, but only when that
    /// PID is still the very process we started (same start time).
    pub fn cleanup_orphan(&self) -> bool {
        let f = self.dir.join("engines").join("running.json");
        let v: Value = crate::util::read_json(&f);
        let _ = std::fs::remove_file(&f);
        let (Some(pid), Some(started)) = (v["pid"].as_u64(), v["started"].as_u64()) else { return false };
        if crate::util::process_start_time(pid as u32) != Some(started) {
            return false;
        }
        crate::util::kill_tree(pid as u32);
        true
    }

    fn drain_log(&self) {
        if let Some(s) = LOG_SINK.lock().unwrap().as_ref() {
            let lines: Vec<String> = std::mem::take(&mut *s.lock().unwrap());
            for l in lines {
                self.push_log(l);
            }
        }
    }

    fn exited(&self) -> bool {
        let mut c = self.child.lock().unwrap();
        match c.as_mut() {
            Some(ch) => !matches!(ch.try_wait(), Ok(None)),
            None => true,
        }
    }

    fn wait_ready(&self, run: u64, l: &Launch) -> Result<(), String> {
        let t0 = Instant::now();
        loop {
            if self.run_id.load(Ordering::SeqCst) != run {
                return Err("superseded".into());
            }
            self.drain_log();
            if self.exited() {
                return Err(format!("engine-exited\n{}", self.log_tail()));
            }
            let (code, _) = crate::util::probe(&l.health, None);
            if code == 200 {
                return Ok(());
            }
            if t0.elapsed() > l.start_timeout {
                return Err(format!("start-timeout\n{}", self.log_tail()));
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    }

    /// Ollama and LM Studio are not ours: when the user closes them the app must stop saying "ready".
    fn watch_external(self: &Arc<Self>, run: u64, engine: String) {
        let me = self.clone();
        std::thread::spawn(move || {
            let mut missed = 0;
            loop {
                std::thread::sleep(Duration::from_secs(4));
                if me.run_id.load(Ordering::SeqCst) != run {
                    return;
                }
                missed = if external_models(&engine).is_some() { 0 } else { missed + 1 };
                if missed >= 2 && me.run_id.load(Ordering::SeqCst) == run {
                    *me.conn.lock().unwrap() = None;
                    me.update(|s| {
                        s.phase = "error".into();
                        s.error = Some(format!("{engine}-not-running"));
                    });
                    return;
                }
            }
        });
    }

    /// Health watch: a crash after it had worked starts it again, up to MAX_RESTARTS times.
    fn watch(self: &Arc<Self>, run: u64, l: Launch, phase: &'static str) {
        let me = self.clone();
        std::thread::spawn(move || {
            let mut restarts = 0u32;
            loop {
                std::thread::sleep(Duration::from_millis(1000));
                if me.run_id.load(Ordering::SeqCst) != run {
                    return;
                }
                me.drain_log();
                if !me.exited() {
                    continue;
                }
                me.push_log("nakhla: engine exited".into());
                if restarts >= MAX_RESTARTS {
                    me.update(|s| {
                        s.phase = "error".into();
                        s.error = Some(format!("engine-crashed\n{}", me.log_tail()));
                    });
                    return;
                }
                restarts += 1;
                me.update(|s| {
                    s.phase = "starting".into();
                    s.restarts = restarts;
                });
                std::thread::sleep(Duration::from_millis(1500 * restarts as u64));
                if me.run_id.load(Ordering::SeqCst) != run {
                    return;
                }
                if me.spawn(&l).is_err() || me.wait_ready(run, &l).is_err() {
                    continue;
                }
                me.update(|s| s.phase = phase.into());
            }
        });
    }

    fn stop_process(&self) {
        if let Some(mut c) = self.child.lock().unwrap().take() {
            crate::util::kill_child(&mut c);
            let _ = std::fs::remove_file(self.dir.join("engines").join("running.json"));
        }
        *self.conn.lock().unwrap() = None;
    }

    /// Stops the engine (and the watch). Only our own child process tree is touched.
    pub fn stop(&self) {
        self.run_id.fetch_add(1, Ordering::SeqCst);
        self.cancel_install();
        self.stop_process();
        self.update(|s| {
            s.phase = "stopped".into();
            s.error = None;
        });
    }

    /// Test hook: kill the running engine as a crash would.
    pub fn simulate_crash(&self) -> bool {
        if let Some(c) = self.child.lock().unwrap().as_mut() {
            crate::util::kill_tree(c.id());
            return true;
        }
        false
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.lock().unwrap().as_ref().map(|c| c.id())
    }
}

static LOG_SINK: Mutex<Option<Arc<Mutex<Vec<String>>>>> = Mutex::new(None);

#[derive(Clone, Debug, Default)]
pub struct StartOptions {
    pub context_size: u32,
    pub gpu_layers: i32,
    pub kv_cache: String,
    pub cuda_major: Option<u32>,
    /// Vision projector next to the model: the chat can send pictures.
    pub mmproj: Option<PathBuf>,
    /// Speculative decoding: "off" | "ngram" (no extra model).
    pub speculative: String,
    /// Minutes without a request before the model leaves memory (0 = never).
    pub idle_unload_min: u32,
    /// Local API for other programs: a fixed key and port instead of random ones.
    pub api_key: Option<String>,
    pub port: Option<u16>,
}

pub fn external_base(id: &str) -> String {
    let env = format!("NAKHLA_AI_{}_URL", id.to_uppercase());
    std::env::var(env).unwrap_or_else(|_| if id == "ollama" { "http://127.0.0.1:11434".into() } else { "http://127.0.0.1:1234".into() })
}

/// The models a running Ollama / LM Studio offers (None when it is not running).
pub fn external_models(id: &str) -> Option<Vec<String>> {
    let base = external_base(id);
    // Windows takes 2 seconds to refuse a closed local port; a program that runs answers at once.
    if let Some(addr) = base.strip_prefix("http://").and_then(|a| a.trim_end_matches('/').parse::<std::net::SocketAddr>().ok()) {
        std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(250)).ok()?;
    }
    let (code, body) = crate::util::probe(&format!("{base}/v1/models"), None);
    if code != 200 {
        return None;
    }
    let mut v: Vec<String> = body?["data"].as_array()?.iter().filter_map(|m| m["id"].as_str()).filter(|id| !id.to_lowercase().contains("embed")).map(String::from).collect();
    v.sort();
    Some(v)
}

/// Unpacks a zip into `dest`, refusing paths that leave it.
pub fn unzip(archive: &Path, dest: &Path) -> Result<(), String> {
    let f = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel) = e.enclosed_name() else { return Err("unsafe path in archive".into()) };
        let out = dest.join(rel);
        if e.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut e, &mut w).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// GitHub's "sha256:<hex>" asset digest.
pub fn digest_sha(a: &Value) -> Option<String> {
    a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).filter(|h| h.len() == 64).map(String::from)
}

pub fn dl_err(e: crate::download::DlError) -> String {
    e.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unzip_refuses_escape() {
        let d = std::env::temp_dir().join(format!("nakhla-zip-{}", crate::util::now_ms()));
        std::fs::create_dir_all(&d).unwrap();
        let zp = d.join("a.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
            let o: zip::write::SimpleFileOptions = Default::default();
            w.start_file("bin/llama-server.exe", o).unwrap();
            std::io::Write::write_all(&mut w, b"exe").unwrap();
            w.finish().unwrap();
        }
        unzip(&zp, &d.join("out")).unwrap();
        assert_eq!(std::fs::read(d.join("out/bin/llama-server.exe")).unwrap(), b"exe");
        let bad = d.join("b.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&bad).unwrap());
            w.start_file("../evil.txt", zip::write::SimpleFileOptions::default()).unwrap();
            w.finish().unwrap();
        }
        assert!(unzip(&bad, &d.join("out2")).is_err());
        assert!(!d.join("evil.txt").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_program_that_is_not_running_is_known_at_once() {
        std::env::set_var("NAKHLA_AI_LMSTUDIO_URL", format!("http://127.0.0.1:{}", crate::util::free_port()));
        let t = Instant::now();
        assert!(external_models("lmstudio").is_none());
        assert!(t.elapsed() < Duration::from_millis(800), "{:?}", t.elapsed());
        std::env::remove_var("NAKHLA_AI_LMSTUDIO_URL");
    }

    #[test]
    fn engine_list() {
        let ids: Vec<&str> = infos().iter().map(|i| i.id).collect();
        assert_eq!(ids, ["llamacpp", "magnitude", "koboldcpp", "ollama", "lmstudio"]);
    }
}
