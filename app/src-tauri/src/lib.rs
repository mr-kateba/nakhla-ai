mod agent;
mod api;
mod brain;
mod chat;
mod chatmgmt;
mod chats;
mod coder;
mod device;
mod download;
mod engines;
mod features;
mod hardware;
mod images;
mod knowledge;
mod mcp;
mod migrate;
mod models;
mod personas;
mod quick;
mod settings;
mod tasks;
mod speech;
mod studio;
mod translate;
mod tts;
mod util;
mod voice;
mod vscode;
mod web;
mod webhost;

use engines::{Manager, StartOptions};
use models::Downloads;
use serde_json::{json, Value};
use settings::Settings;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager as _, State};

pub struct App {
    pub(crate) dir: PathBuf,
    pub(crate) settings: Mutex<Settings>,
    hw: Mutex<Option<hardware::Hardware>>,
    pub(crate) engines: Arc<Manager>,
    downloads: Arc<Downloads>,
    chat_cancel: Mutex<Arc<AtomicBool>>,
    pub(crate) embedder: knowledge::Embedder,
    pub(crate) kb_cancel: Arc<AtomicBool>,
}

impl App {
    pub(crate) fn settings(&self) -> Settings {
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
    pub(crate) fn model_dirs(&self) -> Vec<PathBuf> {
        let mut v = vec![self.models_dir()];
        v.extend(self.settings().model_dirs.iter().map(PathBuf::from));
        v
    }
    fn local_models(&self) -> Vec<models::LocalFile> {
        models::scan(&self.model_dirs(), &models::catalog())
    }
    pub(crate) fn offscreen() -> bool {
        std::env::var_os("NAKHLA_AI_OFFSCREEN").is_some()
    }

    /// Starts an engine with a model: llama.cpp / KoboldCpp get the GGUF path (and its vision
    /// projector), the others the model name. An empty model only installs the GGUF engines.
    fn start_engine(&self, engine: String, model_id: String) -> Result<(), String> {
        let s = self.settings();
        let hw = self.hw();
        let local = self.local_models();
        let file = if let Some(p) = model_id.strip_prefix("file:") {
            local.iter().find(|f| f.path == p).cloned()
        } else {
            local.iter().find(|f| f.catalog_id.as_deref() == Some(model_id.as_str())).cloned()
        };
        let opts = StartOptions {
            context_size: s.context_size,
            gpu_layers: s.gpu_layers,
            kv_cache: s.kv_cache.clone(),
            cuda_major: hw.gpu.as_ref().map(|g| g.cuda_major),
            mmproj: file.as_ref().and_then(|f| f.mmproj.clone()).map(PathBuf::from),
            speculative: s.speculative.clone(),
            idle_unload_min: s.idle_unload_min,
            // Other programs reach the engine through the local API server (api.rs), so the
            // engine itself always gets a random port and key.
            api_key: None,
            port: None,
        };
        match engine.as_str() {
            "llamacpp" | "koboldcpp" => {
                if model_id.is_empty() {
                    self.engines.install_bg(engine, opts.cuda_major);
                    return Ok(());
                }
                let f = file.ok_or("model-missing")?;
                self.engines.start(engine, model_id, f.path, opts);
            }
            _ => self.engines.start(engine, model_id.clone(), model_id, opts),
        }
        Ok(())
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

/// Work that waits (a program, the network, the disk) goes here. A plain command runs on the
/// thread that draws the window: whatever waits there freezes the whole app.
async fn off_ui<T: Send + 'static>(st: &S<'_>, f: impl FnOnce(&App) -> T + Send + 'static) -> Result<T, String> {
    let st = st.inner().clone();
    tauri::async_runtime::spawn_blocking(move || f(&st)).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn hardware(st: S<'_>, refresh: Option<bool>) -> Result<hardware::Hardware, String> {
    off_ui(&st, move |st| {
        if refresh == Some(true) {
            *st.hw.lock().unwrap() = None;
        }
        st.hw()
    })
    .await
}

#[tauri::command]
async fn engines_overview(st: S<'_>) -> Result<Value, String> {
    off_ui(&st, |st| {
        let hw = st.hw();
        let mut v = st.engines.overview(hw.gpu.is_some());
        v["selected"] = json!(st.settings().engine);
        v["log"] = json!(st.engines.log_tail());
        v
    })
    .await
}

#[tauri::command]
async fn engine_install(st: S<'_>, id: String) -> Result<(), String> {
    off_ui(&st, move |st| st.engines.install_bg(id, st.hw().gpu.map(|g| g.cuda_major))).await
}

/// Starts the chosen engine with the chosen model (from settings unless given).
#[tauri::command]
async fn engine_start(st: S<'_>, engine: Option<String>, model: Option<String>) -> Result<(), String> {
    off_ui(&st, move |st| {
        let s = st.settings();
        st.start_engine(engine.unwrap_or(s.engine), model.unwrap_or(s.model))
    })
    .await?
}

#[tauri::command]
async fn engine_stop(st: S<'_>) -> Result<(), String> {
    off_ui(&st, |st| st.engines.stop()).await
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
async fn models_overview(st: S<'_>, engine: Option<String>) -> Result<Value, String> {
    off_ui(&st, move |st| models_overview_now(st, engine)).await
}

fn models_overview_now(st: &App, engine: Option<String>) -> Value {
    let s = st.settings();
    let engine = engine.unwrap_or(s.engine.clone());
    match engine.as_str() {
        "magnitude" => {
            let state = st.engines.state();
            match st.engines.link().filter(|c| c.engine == "magnitude") {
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
async fn model_delete(st: S<'_>, id: String) -> Result<(), String> {
    off_ui(&st, move |st| model_delete_now(st, id)).await?
}

fn model_delete_now(st: &App, id: String) -> Result<(), String> {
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
async fn magnitude_pull(st: S<'_>, id: String) -> Result<Value, String> {
    off_ui(&st, move |st| magnitude_models(st, "pull", &id)).await?
}

#[tauri::command]
async fn magnitude_cancel(st: S<'_>, id: String) -> Result<Value, String> {
    off_ui(&st, move |st| magnitude_models(st, "cancel", &id)).await?
}

fn magnitude_models(st: &App, what: &str, id: &str) -> Result<Value, String> {
    let c = st.engines.link().filter(|c| c.engine == "magnitude").ok_or("engine-not-ready")?;
    engines::magnitude::cli(&st.engines.engine_dir("magnitude"), c.port, &["models", what, id], std::time::Duration::from_secs(60))
}

#[tauri::command(async)]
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
fn chat_send(app: AppHandle, st: S, id: String, messages: Vec<Value>, system: Option<String>, tools: Option<Value>) -> Result<(), String> {
    let conn = st.engines.connection().ok_or("engine-not-ready")?;
    let s = st.settings();
    let cancel = Arc::new(AtomicBool::new(false));
    *st.chat_cancel.lock().unwrap() = cancel.clone();
    let entry = models::catalog().into_iter().find(|m| m.id == conn.model_id);
    let mut sampling = entry.as_ref().map(|m| m.sampling.clone()).unwrap_or(Value::Null);
    // Tools offered to the model (agent mode, MCP); its calls come back in chat-done.
    if let Some(t) = tools.filter(|t| t.as_array().is_some_and(|a| !a.is_empty())) {
        if !sampling.is_object() {
            sampling = json!({});
        }
        sampling["tools"] = t;
    }
    // Thinking only when the model is made for it and the user turned it on (like the Electron app).
    let thinking = (conn.engine == "llamacpp" || conn.engine == "koboldcpp").then(|| s.thinking && entry.as_ref().is_some_and(|m| m.thinking));
    let system = system.filter(|x| !x.trim().is_empty()).unwrap_or(s.system_prompt.clone());
    let mut msgs = vec![json!({"role": "system", "content": system})];
    // Content is text or OpenAI parts (text + image_url); pictures only reach a model that can see.
    msgs.extend(messages.into_iter().filter(|m| m["role"] == "user" || m["role"] == "assistant" || m["role"] == "tool").map(|m| {
        let c = if m["content"].is_array() && !conn.vision { json!(m["content"][0]["text"].as_str().unwrap_or("")) } else { m["content"].clone() };
        let mut out = json!({"role": m["role"], "content": c});
        // A tool round: the model's calls, then each answer with its call id.
        if m["tool_calls"].is_array() {
            out["tool_calls"] = m["tool_calls"].clone();
        }
        if m["role"] == "tool" {
            out["tool_call_id"] = m["tool_call_id"].clone();
        }
        out
    }));
    std::thread::spawn(move || {
        let req = chat::Request { base: &conn.base, key: conn.key.as_deref(), model: &conn.model, messages: msgs, temperature: s.temperature, sampling, thinking };
        let r = chat::stream(req, &cancel, |d| {
            let _ = app.emit("chat-delta", json!({"id": id, "content": d.content, "reasoning": d.reasoning}));
        });
        let done = match r {
            Ok(stats) => json!({"id": id, "tool_calls": stats.tool_calls, "stats": stats, "model": conn.model, "engine": conn.engine}),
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

#[tauri::command(async)]
fn migrate_status(st: S) -> Value {
    json!({"done": migrate::done(&st.dir), "source": migrate::find_source(), "summary": util::read_json::<Value>(&st.dir.join("migration.json"))})
}

#[tauri::command(async)]
fn migrate_run(st: S) -> Result<Value, String> {
    let from = migrate::find_source().ok_or("no-source")?;
    let mut s = st.settings.lock().unwrap();
    let r = migrate::run(&from, &st.dir, &mut s);
    s.save(&st.settings_file());
    Ok(r)
}

/// Windows' app colour setting ("light" | "dark"), for the "like Windows" look: the web view's
/// prefers-color-scheme does not follow it.
#[tauri::command]
fn system_theme() -> &'static str {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
        let w = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (key, val) = (w(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"), w("AppsUseLightTheme"));
        let mut v: u32 = 0;
        let mut len = 4u32;
        if RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), val.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut v as *mut u32).cast(), &mut len) == 0 {
            return if v == 0 { "dark" } else { "light" };
        }
    }
    "dark"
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

/// The updater. NAKHLA_AI_UPDATE_URL (https only) points the release tests at a version that is not
/// the latest yet; the installer must still carry our signature.
fn updater(app: &AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    use tauri_plugin_updater::UpdaterExt;
    let mut b = app.updater_builder();
    if let Some(u) = std::env::var("NAKHLA_AI_UPDATE_URL").ok().and_then(|u| u.parse().ok()) {
        b = b.endpoints(vec![u]).map_err(|e| e.to_string())?;
    }
    // On Windows the updater ends this process itself (no Exit event): stop what we started first.
    let engines = app.state::<Arc<App>>().engines.clone();
    b.on_before_exit(move || stop_children(&engines)).build().map_err(|e| e.to_string())
}

/// Every program the app runs beside itself (engine, MCP servers, whisper, VS Code, drawing).
fn stop_children(engines: &Manager) {
    engines.stop();
    mcp::stop_all();
    voice::whisper().stop();
    studio::stop_all();
}

#[tauri::command]
async fn update_check(app: AppHandle) -> Result<Value, String> {
    if !updater_configured(&app) {
        return Ok(json!({"enabled": false}));
    }
    let up = updater(&app)?.check().await.map_err(|e| format!("network: {e}"))?;
    Ok(json!({"enabled": true, "version": app.package_info().version.to_string(), "update": up.map(|u| json!({"version": u.version, "notes": u.body.unwrap_or_default()}))}))
}

#[tauri::command]
async fn update_install(app: AppHandle) -> Result<(), String> {
    if App::offscreen() {
        return Err("not in test runs".into());
    }
    let up = updater(&app)?.check().await.map_err(|e| format!("network: {e}"))?.ok_or("no update")?;
    let (h, mut done, mut last) = (app.clone(), 0u64, std::time::Instant::now());
    let bytes = up
        .download(
            move |n, total| {
                done += n as u64;
                if last.elapsed().as_millis() > 150 || total == Some(done) {
                    last = std::time::Instant::now();
                    let _ = h.emit("update-progress", json!({"done": done, "total": total}));
                }
            },
            || {},
        )
        .await
        .map_err(|e| format!("update-install: {e}"))?;
    up.install(bytes).map_err(|e| format!("update-install: {e}"))?;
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
    // An engine left running by a crash of the app (same PID and start time only).
    engines.cleanup_orphan();
    let downloads = Arc::new(Downloads::load(dir.join("downloads.json"), &dir.join("models")));
    let app_state = Arc::new(App { dir: dir.clone(), settings: Mutex::new(s), hw: Mutex::new(None), engines: engines.clone(), downloads, chat_cancel: Mutex::new(Arc::new(AtomicBool::new(false))), embedder: knowledge::Embedder::default(), kb_cancel: Arc::new(AtomicBool::new(false)) });
    let st2 = app_state.clone();
    let on_exit = engines.clone();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(app_state)
        .manage(Arc::new(device::Monitor::default()))
        .manage(Arc::new(api::ApiServer::default()))
        .manage(Arc::new(quick::Quick::default()))
        .invoke_handler(tauri::generate_handler![
            app_info, get_settings, set_settings, hardware, engines_overview, engine_install, engine_start, engine_stop, engine_state, engine_crash_test,
            models_overview, model_download, model_cancel, model_delete, magnitude_pull, magnitude_cancel,
            chats_list, chat_get, chat_save, chat_delete, chat_rename, chat_send, chat_stop, migrate_status, migrate_run, open_url, system_theme, update_check, update_install,
            features::kb_status, features::kb_add_folder, features::kb_remove_folder, features::kb_plan, features::kb_read, features::kb_add_text, features::kb_mark_error, features::kb_release, features::kb_search, features::kb_model_download, features::kb_model_cancel, features::pick_folder, features::web_search, features::web_open,
            agent::agent_places, agent::agent_read, agent::agent_plan, agent::agent_run, agent::agent_undo, agent::agent_bytes,
            mcp::mcp_ensure, mcp::mcp_tools, mcp::mcp_call, mcp::mcp_stop, tasks::tasks_run,
            chatmgmt::chats_search, chatmgmt::chat_set_meta, chatmgmt::chats_backup, chatmgmt::chats_restore, chatmgmt::personas_list, chatmgmt::persona_save, chatmgmt::persona_delete,
            device::device_info, device::device_start, device::device_stop, device::device_sample, device::device_summary, device::device_benchmark, device::device_benchmarks, device::api_status, device::api_set_enabled, device::api_new_key, device::api_set_port,
            quick::quick_status, quick::quick_set, quick::quick_context, quick::quick_hide, quick::quick_replace, quick::quick_to_chat, quick::quick_open_test,
            speech::voice_status, speech::voice_install, speech::voice_cancel, speech::voice_transcribe, speech::tts_status, speech::tts_plan, speech::tts_install, speech::tts_cancel, speech::tts_synth,
            speech::translate_parse_docx, speech::translate_parse_pdf, speech::translate_build, speech::translate_reveal, speech::llm_complete, speech::llm_cancel,
            brain::brain_status, brain::brain_enable, brain::brain_add_folder, brain::brain_remove_folder, brain::brain_refresh, brain::brain_unfinished, brain::idle_seconds_cmd, brain::brain_test_idle, device::device_report,
            studio::images_status, studio::images_plan, studio::images_install, studio::images_cancel, studio::images_generate, studio::images_list, studio::images_get, studio::images_delete, studio::images_save,
            studio::vscode_status, studio::vscode_plan, studio::vscode_install, studio::vscode_cancel, studio::vscode_show, studio::vscode_bounds, studio::vscode_hide, studio::vscode_restart, studio::vscode_open_folder, studio::vscode_open_projects, studio::vscode_snippet, studio::vscode_connect_ai, studio::vscode_ask_ai, studio::vscode_code_complete
        ])
        .setup(move |app| {
            if updater_configured(app.handle()) {
                app.handle().plugin(tauri_plugin_updater::Builder::new().build())?;
            }
            app.state::<Arc<device::Monitor>>().inner().clone().spawn(app.handle().clone(), st2.clone());
            device::api_apply(&st2, app.state::<Arc<api::ApiServer>>().inner());
            let s = st2.settings();
            let _ = app.state::<Arc<quick::Quick>>().inner().apply(app.handle(), s.quick_enabled, &s.quick_key);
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
            tasks::start_scheduler(st2.clone(), app.handle().clone());
            brain::start(st2.clone(), app.handle().clone());
            // Hardware is read once in the background so the first screen opens at once.
            // The start-up choice is read now: by the time the hardware is read the first-run steps
            // (or the test harness) may have set a model, and that path starts the engine itself.
            let st3 = st2.clone();
            let s = st3.settings();
            std::thread::spawn(move || {
                st3.hw();
                if s.onboarded && !s.model.is_empty() && std::env::var_os("NAKHLA_AI_NO_AUTOSTART").is_none() {
                    // A model whose file is gone must not look like an engine that is just "stopped".
                    if let Err(e) = st3.start_engine(s.engine.clone(), s.model.clone()) {
                        st3.engines.fail(&s.engine, &s.model, e);
                    }
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while running Nakhla AI")
        .run(move |_app, event| {
            if let tauri::RunEvent::Exit = event {
                stop_children(&on_exit);
            }
        });
}
