mod chat;
mod chats;
mod download;
mod engines;
mod hardware;
mod migrate;
mod models;
mod settings;
mod util;

use engines::{Manager, StartOptions};
use models::Downloads;
use serde_json::{json, Value};
use settings::Settings;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager as _, State};

pub struct App {
    dir: PathBuf,
    settings: Mutex<Settings>,
    hw: Mutex<Option<hardware::Hardware>>,
    engines: Arc<Manager>,
    downloads: Arc<Downloads>,
    chat_cancel: Mutex<Arc<AtomicBool>>,
}

impl App {
    fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }
    fn settings_file(&self) -> PathBuf {
        self.dir.join("settings.json")
    }
    fn hw(&self) -> hardware::Hardware {
        let mut h = self.hw.lock().unwrap();
        if h.is_none() {
            *h = Some(hardware::detect(&self.dir));
        }
        h.clone().unwrap()
    }
    fn models_dir(&self) -> PathBuf {
        self.dir.join("models")
    }
    fn model_dirs(&self) -> Vec<PathBuf> {
        let mut v = vec![self.models_dir()];
        v.extend(self.settings().model_dirs.iter().map(PathBuf::from));
        v
    }
    fn local_models(&self) -> Vec<models::LocalFile> {
        models::scan(&self.model_dirs(), &models::catalog())
    }
    /// A catalog id or "file:<path>" to a GGUF path on disk.
    fn model_path(&self, model: &str) -> Option<PathBuf> {
        if let Some(p) = model.strip_prefix("file:") {
            return Some(PathBuf::from(p)).filter(|p| p.exists());
        }
        self.local_models().into_iter().find(|f| f.catalog_id.as_deref() == Some(model)).map(|f| PathBuf::from(f.path))
    }
    fn offscreen() -> bool {
        std::env::var_os("NAKHLA_AI_OFFSCREEN").is_some()
    }
}

type S<'a> = State<'a, Arc<App>>;

#[tauri::command]
fn app_info(app: AppHandle, st: S) -> Value {
    json!({"version": app.package_info().version.to_string(), "data": st.dir, "offscreen": App::offscreen(), "migration": util::read_json::<Value>(&st.dir.join("migration.json"))})
}

#[tauri::command]
fn get_settings(st: S) -> Settings {
    st.settings()
}

#[tauri::command]
fn set_settings(st: S, patch: Value) -> Settings {
    let mut s = st.settings.lock().unwrap();
    s.apply(&patch);
    s.save(&st.settings_file());
    s.clone()
}

#[tauri::command]
fn hardware(st: S, refresh: Option<bool>) -> hardware::Hardware {
    if refresh == Some(true) {
        *st.hw.lock().unwrap() = None;
    }
    st.hw()
}

#[tauri::command]
fn engines_overview(st: S) -> Value {
    let hw = st.hw();
    let mut v = st.engines.overview(hw.gpu.is_some());
    v["selected"] = json!(st.settings().engine);
    v["log"] = json!(st.engines.log_tail());
    v
}

#[tauri::command]
fn engine_install(st: S, id: String) {
    st.engines.install_bg(id, st.hw().gpu.map(|g| g.cuda_major));
}

/// Starts the chosen engine with the chosen model (from settings unless given).
#[tauri::command]
fn engine_start(st: S, engine: Option<String>, model: Option<String>) -> Result<(), String> {
    let s = st.settings();
    let engine = engine.unwrap_or(s.engine.clone());
    let model_id = model.unwrap_or(s.model.clone());
    let hw = st.hw();
    let opts = StartOptions { context_size: s.context_size, gpu_layers: s.gpu_layers, kv_cache: s.kv_cache.clone(), cuda_major: hw.gpu.as_ref().map(|g| g.cuda_major) };
    let target = match engine.as_str() {
        "llamacpp" | "koboldcpp" => {
            if model_id.is_empty() {
                String::new() // the engine is installed but nothing is loaded
            } else {
                st.model_path(&model_id).ok_or("model-missing")?.to_string_lossy().into_owned()
            }
        }
        _ => model_id.clone(),
    };
    if target.is_empty() && matches!(engine.as_str(), "llamacpp" | "koboldcpp") {
        st.engines.install_bg(engine, opts.cuda_major);
        return Ok(());
    }
    st.engines.start(engine, model_id, target, opts);
    Ok(())
}

#[tauri::command]
fn engine_stop(st: S) {
    st.engines.stop();
}

#[tauri::command]
fn engine_state(st: S) -> Value {
    let mut v = serde_json::to_value(st.engines.state()).unwrap_or_default();
    v["connection"] = serde_json::to_value(st.engines.connection()).unwrap_or_default();
    v
}

/// Test runs only: kill the engine to check the restart.
#[tauri::command]
fn engine_crash_test(st: S) -> Result<Value, String> {
    if !App::offscreen() {
        return Err("test only".into());
    }
    let before = st.engines.pid();
    Ok(json!({"killed": st.engines.simulate_crash(), "pid": before}))
}

#[tauri::command]
fn models_overview(st: S, engine: Option<String>) -> Value {
    let s = st.settings();
    let engine = engine.unwrap_or(s.engine.clone());
    match engine.as_str() {
        "magnitude" => {
            let state = st.engines.state();
            match st.engines.connection().filter(|c| c.engine == "magnitude") {
                Some(c) => {
                    let mut v = engines::magnitude::list_models(&st.engines.engine_dir("magnitude"), c.port);
                    v["engine"] = json!("magnitude");
                    v
                }
                None => json!({"engine": "magnitude", "needs_engine": true, "state": state, "models": []}),
            }
        }
        "ollama" | "lmstudio" => match engines::external_models(&engine) {
            Some(list) => json!({"engine": engine, "models": list.iter().map(|m| json!({"id": m, "name": m, "installed": true, "fit": "gpu"})).collect::<Vec<_>>(), "recommended": list.first()}),
            None => json!({"engine": engine, "not_running": true, "models": []}),
        },
        _ => {
            let mut v = models::overview(&models::catalog(), &st.hw(), &st.local_models(), &s.lang);
            v["engine"] = json!(engine);
            v["downloads"] = json!(st.downloads.all());
            v
        }
    }
}

#[tauri::command]
fn model_download(app: AppHandle, st: S, id: String) -> Result<(), String> {
    let m = models::catalog().into_iter().find(|m| m.id == id).ok_or("unknown model")?;
    let app2 = app.clone();
    st.downloads.start(m, st.models_dir(), Arc::new(move |s: &models::DlState| {
        let _ = app2.emit("model-progress", s);
    }))
}

#[tauri::command]
fn model_cancel(st: S, id: String) {
    st.downloads.cancel(&id);
}

#[tauri::command]
fn model_delete(st: S, id: String) -> Result<(), String> {
    // Only files in our own models folder; the Electron app's folder is never changed.
    let own = st.models_dir();
    for f in st.local_models().into_iter().filter(|f| f.catalog_id.as_deref() == Some(&id)) {
        let p = PathBuf::from(&f.path);
        if p.starts_with(&own) {
            std::fs::remove_file(&p).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[tauri::command]
fn magnitude_pull(st: S, id: String) -> Result<Value, String> {
    let c = st.engines.connection().filter(|c| c.engine == "magnitude").ok_or("engine-not-ready")?;
    engines::magnitude::cli(&st.engines.engine_dir("magnitude"), c.port, &["models", "pull", &id], std::time::Duration::from_secs(60))
}

#[tauri::command]
fn magnitude_cancel(st: S, id: String) -> Result<Value, String> {
    let c = st.engines.connection().filter(|c| c.engine == "magnitude").ok_or("engine-not-ready")?;
    engines::magnitude::cli(&st.engines.engine_dir("magnitude"), c.port, &["models", "cancel", &id], std::time::Duration::from_secs(60))
}

#[tauri::command]
fn chats_list(st: S) -> Vec<Value> {
    chats::list(&st.dir.join("chats"))
}
#[tauri::command]
fn chat_get(st: S, id: String) -> Result<Value, String> {
    chats::get(&st.dir.join("chats"), &id)
}
#[tauri::command]
fn chat_save(st: S, chat: Value) -> Result<Value, String> {
    chats::save(&st.dir.join("chats"), &chat)
}
#[tauri::command]
fn chat_delete(st: S, id: String) -> Result<(), String> {
    chats::remove(&st.dir.join("chats"), &id)
}
#[tauri::command]
fn chat_rename(st: S, id: String, title: String) -> Result<(), String> {
    chats::rename(&st.dir.join("chats"), &id, &title)
}

/// Streams a reply as `chat-delta` events, then `chat-done` with speed and any error.
#[tauri::command]
fn chat_send(app: AppHandle, st: S, id: String, messages: Vec<Value>) -> Result<(), String> {
    let conn = st.engines.connection().ok_or("engine-not-ready")?;
    let s = st.settings();
    let cancel = Arc::new(AtomicBool::new(false));
    *st.chat_cancel.lock().unwrap() = cancel.clone();
    let entry = models::catalog().into_iter().find(|m| m.id == conn.model_id);
    let sampling = entry.as_ref().map(|m| m.sampling.clone()).unwrap_or(Value::Null);
    // Thinking only when the model is made for it and the user turned it on (like the Electron app).
    let thinking = (conn.engine == "llamacpp").then(|| s.thinking && entry.as_ref().is_some_and(|m| m.thinking));
    let mut msgs = vec![json!({"role": "system", "content": s.system_prompt})];
    msgs.extend(messages.into_iter().filter(|m| m["role"] == "user" || m["role"] == "assistant").map(|m| json!({"role": m["role"], "content": m["content"]})));
    std::thread::spawn(move || {
        let req = chat::Request { base: &conn.base, key: conn.key.as_deref(), model: &conn.model, messages: msgs, temperature: s.temperature, sampling, thinking };
        let r = chat::stream(req, &cancel, |d| {
            let _ = app.emit("chat-delta", json!({"id": id, "content": d.content, "reasoning": d.reasoning}));
        });
        let done = match r {
            Ok(stats) => json!({"id": id, "stats": stats, "model": conn.model, "engine": conn.engine}),
            Err(e) => json!({"id": id, "error": e}),
        };
        let _ = app.emit("chat-done", done);
    });
    Ok(())
}

#[tauri::command]
fn chat_stop(st: S) {
    st.chat_cancel.lock().unwrap().store(true, Ordering::Relaxed);
}

#[tauri::command]
fn migrate_status(st: S) -> Value {
    json!({"done": migrate::done(&st.dir), "source": migrate::find_source(), "summary": util::read_json::<Value>(&st.dir.join("migration.json"))})
}

#[tauri::command]
fn migrate_run(st: S) -> Result<Value, String> {
    let from = migrate::find_source().ok_or("no-source")?;
    let mut s = st.settings.lock().unwrap();
    let r = migrate::run(&from, &st.dir, &mut s);
    s.save(&st.settings_file());
    Ok(r)
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("https://")) || url.contains(['"', ' ', '&', '|', '^']) {
        return Err("bad url".into());
    }
    util::hidden("explorer").arg(url).spawn().map(|_| ()).map_err(|e| e.to_string())
}

fn updater_configured(app: &AppHandle) -> bool {
    app.config().plugins.0.get("updater").map(|u| u["pubkey"].as_str().is_some_and(|k| !k.is_empty()) && u["endpoints"].as_array().is_some_and(|e| !e.is_empty())).unwrap_or(false)
}

#[tauri::command]
async fn update_check(app: AppHandle) -> Result<Value, String> {
    if !updater_configured(&app) {
        return Ok(json!({"enabled": false}));
    }
    use tauri_plugin_updater::UpdaterExt;
    let up = app.updater_builder().build().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())?;
    Ok(json!({"enabled": true, "version": app.package_info().version.to_string(), "update": up.map(|u| json!({"version": u.version, "notes": u.body.unwrap_or_default()}))}))
}

#[tauri::command]
async fn update_install(app: AppHandle) -> Result<(), String> {
    if App::offscreen() {
        return Err("not in test runs".into());
    }
    use tauri_plugin_updater::UpdaterExt;
    let up = app.updater_builder().build().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())?.ok_or("no update")?;
    up.download_and_install(|_, _| {}, || {}).await.map_err(|e| e.to_string())?;
    app.restart();
}

pub fn run() {
    let dir = util::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut s = Settings::load(&dir.join("settings.json"));
    // First run of the new app: bring over the Electron app's data (read only there).
    if !migrate::done(&dir) && !s.onboarded && std::env::var_os("NAKHLA_AI_NO_MIGRATE").is_none() {
        if let Some(from) = migrate::find_source() {
            migrate::run(&from, &dir, &mut s);
            s.save(&dir.join("settings.json"));
        }
    }
    let engines = Manager::new(dir.clone());
    let app_state = Arc::new(App { dir: dir.clone(), settings: Mutex::new(s), hw: Mutex::new(None), engines: engines.clone(), downloads: Arc::new(Downloads::default()), chat_cancel: Mutex::new(Arc::new(AtomicBool::new(false))) });
    let st2 = app_state.clone();
    let on_exit = engines.clone();
    tauri::Builder::default()
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            app_info, get_settings, set_settings, hardware, engines_overview, engine_install, engine_start, engine_stop, engine_state, engine_crash_test,
            models_overview, model_download, model_cancel, model_delete, magnitude_pull, magnitude_cancel,
            chats_list, chat_get, chat_save, chat_delete, chat_rename, chat_send, chat_stop, migrate_status, migrate_run, open_url, update_check, update_install
        ])
        .setup(move |app| {
            if updater_configured(app.handle()) {
                app.handle().plugin(tauri_plugin_updater::Builder::new().build())?;
            }
            let h = app.handle().clone();
            st2.engines.set_emit(Arc::new(move |ev: &str, v: Value| {
                let _ = h.emit(ev, v);
            }));
            if let Some(w) = app.get_webview_window("main") {
                // Automated UI checks keep the window off-screen, with no taskbar button.
                if App::offscreen() {
                    let _ = w.set_position(tauri::PhysicalPosition::new(-6000, -6000));
                    let _ = w.set_skip_taskbar(true);
                }
                let _ = w.show();
            }
            // Hardware is read once in the background so the first screen opens at once.
            let st3 = st2.clone();
            std::thread::spawn(move || {
                st3.hw();
                let s = st3.settings();
                if s.onboarded && !s.model.is_empty() && std::env::var_os("NAKHLA_AI_NO_AUTOSTART").is_none() {
                    let hw = st3.hw();
                    let opts = StartOptions { context_size: s.context_size, gpu_layers: s.gpu_layers, kv_cache: s.kv_cache.clone(), cuda_major: hw.gpu.map(|g| g.cuda_major) };
                    let target = match s.engine.as_str() {
                        "llamacpp" | "koboldcpp" => st3.model_path(&s.model).map(|p| p.to_string_lossy().into_owned()),
                        _ => Some(s.model.clone()),
                    };
                    if let Some(t) = target {
                        st3.engines.start(s.engine.clone(), s.model.clone(), t, opts);
                    }
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while running Nakhla AI")
        .run(move |_app, event| {
            if let tauri::RunEvent::Exit = event {
                on_exit.stop();
            }
        });
}
