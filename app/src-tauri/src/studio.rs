//! Commands for the Images page (images.rs) and the VS Code page (vscode.rs, coder.rs).
//!
//! VS Code is shown in a second webview placed over the page's `#code-host` box (the Electron app
//! used a WebContentsView the same way). It only ever shows the local VS Code server: other
//! addresses open in the browser. VS Code's own webviews (Markdown preview, Continue's chat) load
//! from `https://<id>.vscode-cdn.net/.../pre/`; those few files ship in the downloaded server, so
//! they are served from disk (works offline, nothing is fetched from Microsoft's CDN).

use crate::{coder, images, vscode, App};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

type S<'a> = State<'a, Arc<App>>;

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())
}

// ---------- images ----------

static IMG_INSTALL_CANCEL: AtomicBool = AtomicBool::new(false);

#[tauri::command]
pub fn images_status(st: S) -> Value {
    let mut v = images::status(&st.dir);
    let vram = st.hw().gpu.map(|g| g.vram_mb).unwrap_or(0);
    v["size"] = json!(images::pick_size(None, vram));
    v["sizes"] = json!(images::SIZES);
    v["gpu"] = json!(vram > 0);
    v
}

#[tauri::command]
pub async fn images_plan(st: S<'_>) -> Result<Value, String> {
    let dir = st.dir.clone();
    blocking(move || images::plan(&dir)).await?
}

/// Downloads the program and models; `images-progress` events {stage, done, total}.
#[tauri::command]
pub async fn images_install(app: AppHandle, st: S<'_>) -> Result<Value, String> {
    let dir = st.dir.clone();
    let gpu = st.hw().gpu.is_some();
    IMG_INSTALL_CANCEL.store(false, Ordering::Relaxed);
    blocking(move || images::install(&dir, gpu, &IMG_INSTALL_CANCEL, |stage, done, total| {
        let _ = app.emit("images-progress", json!({"stage": stage, "done": done, "total": total}));
    }))
    .await?
}

#[tauri::command]
pub fn images_cancel() {
    IMG_INSTALL_CANCEL.store(true, Ordering::Relaxed);
    images::cancel();
}

/// One picture. The chat model is stopped while drawing (both would fight for memory) and
/// started again afterwards.
#[tauri::command]
pub async fn images_generate(st: S<'_>, prompt: String, size: Option<String>) -> Result<Value, String> {
    let vram = st.hw().gpu.map(|g| g.vram_mb).unwrap_or(0);
    let size = images::pick_size(size.as_deref(), vram).to_string();
    let phase = st.engines.state().phase;
    let was_running = phase == "ready" || phase == "starting";
    let restart = st.engines.state().model_id;
    let (engine, app) = (st.settings().engine, st.inner().clone());
    if was_running && std::env::var_os("NAKHLA_AI_SD_URL").is_none() {
        st.engines.stop();
    }
    let dir = st.dir.clone();
    let r = blocking(move || images::generate(&dir, &prompt, &size)).await?;
    if was_running && std::env::var_os("NAKHLA_AI_SD_URL").is_none() && !restart.is_empty() {
        let _ = app.start_engine(engine, restart);
    }
    r
}

#[tauri::command]
pub fn images_list(st: S) -> Vec<Value> {
    images::list(&st.dir)
}

#[tauri::command]
pub fn images_get(st: S, id: String) -> Result<String, String> {
    images::data_url(&st.dir, &id)
}

#[tauri::command]
pub fn images_delete(st: S, id: String) -> Result<(), String> {
    images::remove(&st.dir, &id)
}

/// Save a copy as PNG: a save box (test runs: the data folder's "saved").
#[tauri::command]
pub async fn images_save(app: AppHandle, st: S<'_>, id: String) -> Result<Value, String> {
    let src = images::png_path(&st.dir, &id)?;
    let path: Option<PathBuf> = if App::offscreen() {
        let d = st.dir.join("saved");
        std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
        Some(d.join(format!("nakhla-image-{id}.png")))
    } else {
        use tauri_plugin_dialog::DialogExt;
        let (tx, rx) = std::sync::mpsc::channel();
        app.dialog().file().set_file_name("nakhla-image.png").add_filter("PNG", &["png"]).save_file(move |f| {
            let _ = tx.send(f.and_then(|p| p.into_path().ok()));
        });
        blocking(move || rx.recv().ok().flatten()).await?
    };
    let Some(path) = path else { return Ok(json!({"saved": false})) };
    std::fs::copy(&src, &path).map_err(|e| format!("file-write: {e}"))?;
    Ok(json!({"saved": true, "path": path}))
}

// ---------- VS Code ----------

const LABEL: &str = "vscode";
const WEBVIEW_PRE: &str = "/out/vs/workbench/contrib/webview/browser/pre/";

static WANT_VISIBLE: AtomicBool = AtomicBool::new(false);
/// A folder to open the next time the page shows (then cleared).
static PENDING_FOLDER: Mutex<Option<PathBuf>> = Mutex::new(None);
static VSCODE_CANCEL: AtomicBool = AtomicBool::new(false);

#[derive(Deserialize, Clone, Copy, Debug)]
pub struct Bounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Bounds {
    fn ok(&self) -> bool {
        [self.x, self.y, self.width, self.height].iter().all(|v| v.is_finite()) && self.width >= 0.0 && self.height >= 0.0
    }
    fn rect(&self) -> tauri::Rect {
        tauri::Rect { position: tauri::LogicalPosition::new(self.x.round(), self.y.round()).into(), size: tauri::LogicalSize::new(self.width.round(), self.height.round()).into() }
    }
}

fn dark(st: &App) -> bool {
    st.settings().theme != "light"
}

/// The folder shown in the page's bar: open in the editor, waiting to open, or the projects folder.
fn current_folder(app: &AppHandle) -> String {
    let pending = PENDING_FOLDER.lock().unwrap().as_ref().map(|p| p.to_string_lossy().to_string());
    pending.or_else(|| app.get_webview(LABEL).and_then(|w| w.url().ok()).and_then(|u| vscode::folder_of(u.as_str()))).unwrap_or_else(|| vscode::projects_dir().to_string_lossy().to_string())
}

/// Async: reading the view's state waits on the main thread.
#[tauri::command]
pub async fn vscode_status(app: AppHandle, st: S<'_>) -> Result<Value, String> {
    let mut v = vscode::status(&st.dir);
    let s = st.settings();
    v["codeComplete"] = json!(coder::enabled(&st.dir));
    v["aiReady"] = json!(v["ai"].as_bool().unwrap_or(false) && s.api_enabled && !s.api_key.is_empty());
    v["folder"] = json!(current_folder(&app));
    v["shown"] = json!(app.get_webview(LABEL).is_some() && WANT_VISIBLE.load(Ordering::Relaxed));
    v["visible"] = json!(view_visible(&app));
    Ok(v)
}

/// What WebView2 itself says about the editor's view (None without one).
fn view_visible(app: &AppHandle) -> Option<bool> {
    let w = app.get_webview(LABEL)?;
    #[cfg(windows)]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        w.with_webview(move |pw| unsafe {
            let mut v = windows::core::BOOL(0);
            let _ = pw.controller().IsVisible(&mut v);
            let _ = tx.send(v.as_bool());
        })
        .ok()?;
        rx.recv_timeout(std::time::Duration::from_secs(3)).ok()
    }
    #[cfg(not(windows))]
    {
        let _ = w;
        None
    }
}

#[tauri::command]
pub async fn vscode_plan() -> Result<Value, String> {
    blocking(vscode::plan).await?
}

/// `vscode-progress` events {stage: download | extract, done, total}.
#[tauri::command]
pub async fn vscode_install(app: AppHandle, st: S<'_>) -> Result<Value, String> {
    let dir = st.dir.clone();
    VSCODE_CANCEL.store(false, Ordering::Relaxed);
    blocking(move || vscode::install(&dir, &VSCODE_CANCEL, |stage, done, total| {
        let _ = app.emit("vscode-progress", json!({"stage": stage, "done": done, "total": total}));
    }))
    .await?
}

#[tauri::command]
pub fn vscode_cancel() {
    VSCODE_CANCEL.store(true, Ordering::Relaxed);
}

fn base_of_url(u: &tauri::Url) -> String {
    format!("{}://{}:{}", u.scheme(), u.host_str().unwrap_or(""), u.port_or_known_default().unwrap_or(0))
}

fn is_own(u: &tauri::Url) -> bool {
    vscode::server().base().is_some_and(|b| base_of_url(u) == b)
}

/// Links leave to the browser (never in test runs: nothing may open on the desktop).
fn open_outside(u: &tauri::Url) {
    if !App::offscreen() && (u.scheme() == "https" || u.scheme() == "http") {
        let _ = crate::util::hidden("explorer").arg(u.as_str()).spawn();
    }
}

/// Serves `.../pre/<file>` for `https://*.vscode-cdn.net` from the installed server.
#[cfg(windows)]
fn serve_webview_host(w: &tauri::Webview, data: PathBuf) {
    let _ = w.with_webview(move |pw| unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use webview2_com::WebResourceRequestedEventHandler;
        use windows::core::{Interface, HSTRING, PWSTR};
        let Ok(core) = pw.controller().CoreWebView2() else { return };
        let env = pw.environment();
        let filter = HSTRING::from("https://*.vscode-cdn.net/*");
        match core.cast::<ICoreWebView2_22>() {
            Ok(c22) => {
                let _ = c22.AddWebResourceRequestedFilterWithRequestSourceKinds(&filter, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL);
            }
            Err(_) => {
                let _ = core.AddWebResourceRequestedFilter(&filter, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
            }
        }
        let mut token = Default::default();
        let _ = core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let req = args.Request()?;
                let mut uri = PWSTR::null();
                req.Uri(&mut uri)?;
                let uri = webview2_com::take_pwstr(uri);
                let (status, kind, body) = match pre_file(&data, &uri) {
                    Some((kind, body)) => (200, kind, body),
                    None => (404, "text/plain", b"Not found".to_vec()),
                };
                let headers = HSTRING::from(format!("Content-Type: {kind}\r\nService-Worker-Allowed: /\r\nCache-Control: no-cache"));
                let stream = windows::Win32::UI::Shell::SHCreateMemStream(Some(&body));
                let reason = HSTRING::from(if status == 200 { "OK" } else { "Not Found" });
                let resp = env.CreateWebResourceResponse(stream.as_ref(), status, &reason, &headers)?;
                args.SetResponse(&resp)?;
                Ok(())
            })),
            &mut token,
        );
    });
}

/// (content type, bytes) of a webview host file named in a vscode-cdn.net address.
pub fn pre_file(data: &std::path::Path, uri: &str) -> Option<(&'static str, Vec<u8>)> {
    let u = tauri::Url::parse(uri).ok()?;
    if !u.host_str()?.ends_with(".vscode-cdn.net") {
        return None;
    }
    let path = u.path();
    let at = path.find(WEBVIEW_PRE)?;
    let name = &path[at + WEBVIEW_PRE.len()..];
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_') || name.starts_with('.') {
        return None;
    }
    let kind = if name.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if name.ends_with(".js") {
        "text/javascript; charset=utf-8"
    } else {
        return None;
    };
    let dir = vscode::installed_root(data)?;
    std::fs::read(dir.join("out").join("vs").join("workbench").join("contrib").join("webview").join("browser").join("pre").join(name)).ok().map(|b| (kind, b))
}

fn make_view(app: &AppHandle, data: PathBuf, url: &str, b: Bounds) -> Result<tauri::Webview, String> {
    let win = app.get_window("main").ok_or("vscode-failed: no window")?;
    let url = tauri::Url::parse(url).map_err(|e| format!("vscode-failed: {e}"))?;
    let builder = tauri::webview::WebviewBuilder::new(LABEL, tauri::WebviewUrl::External(url))
        .background_color(tauri::window::Color(11, 11, 12, 255))
        .on_navigation(|u| {
            if is_own(u) || u.scheme() == "about" || u.scheme() == "data" || u.scheme() == "blob" {
                return true;
            }
            open_outside(u);
            false
        })
        .on_new_window(|u, _| {
            if !is_own(&u) {
                open_outside(&u);
            }
            tauri::webview::NewWindowResponse::Deny
        })
        // Clipboard for copy/paste from the menus; nothing else (camera, location…).
        .on_permission_request(|_, kind| {
            use tauri::webview::{PermissionKind, PermissionResponse};
            match kind {
                PermissionKind::ClipboardRead => PermissionResponse::Allow,
                _ => PermissionResponse::Deny,
            }
        });
    let w = win.add_child(builder, tauri::LogicalPosition::new(b.x, b.y), tauri::LogicalSize::new(b.width.max(1.0), b.height.max(1.0))).map_err(|e| format!("vscode-failed: {e}"))?;
    #[cfg(windows)]
    serve_webview_host(&w, data);
    #[cfg(not(windows))]
    let _ = data;
    Ok(w)
}

/// Shows the editor over the page's box; starts the server first when needed.
#[tauri::command]
pub async fn vscode_show(app: AppHandle, st: S<'_>, bounds: Bounds) -> Result<Value, String> {
    if !bounds.ok() {
        return Err("vscode-failed: bad bounds".into());
    }
    WANT_VISIBLE.store(true, Ordering::Relaxed);
    let projects = vscode::projects_dir();
    let _ = std::fs::create_dir_all(&projects);
    let (dir, is_dark) = (st.dir.clone(), dark(&st));
    let (port, token) = blocking(move || vscode::server().ensure(&dir, is_dark)).await??;
    refresh_ai_config(&st);
    // Code completion in the background; the page opens meanwhile.
    if coder::enabled(&st.dir) {
        let (d, e) = (st.dir.clone(), st.engines.engine_dir("llamacpp"));
        let lang = st.settings().lang;
        std::thread::spawn(move || {
            if let Ok((p, k)) = coder::coder().ensure(&d, &e) {
                vscode::sync_autocomplete(&d, Some((p, &k)), coder::MODEL_NAME, &lang);
            }
        });
    }
    let base = format!("http://127.0.0.1:{port}");
    if !WANT_VISIBLE.load(Ordering::Relaxed) {
        return Ok(json!({"base": base, "shown": false})); // the page was left meanwhile
    }
    let pending = PENDING_FOLDER.lock().unwrap().take();
    match app.get_webview(LABEL) {
        None => {
            let url = vscode::url_for(port, &token, Some(pending.as_deref().unwrap_or(&projects)));
            make_view(&app, st.dir.clone(), &url, bounds)?;
        }
        Some(w) => {
            let on_server = w.url().ok().is_some_and(|u| base_of_url(&u) == base);
            if pending.is_some() || !on_server {
                let url = vscode::url_for(port, &token, Some(pending.as_deref().unwrap_or(&projects)));
                w.navigate(tauri::Url::parse(&url).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            }
            let _ = w.set_bounds(bounds.rect());
            let _ = w.show();
        }
    }
    let shown = WANT_VISIBLE.load(Ordering::Relaxed);
    if let Some(w) = app.get_webview(LABEL) {
        if shown {
            let _ = w.set_focus();
        } else {
            let _ = w.hide();
        }
    }
    Ok(json!({"base": base, "shown": shown}))
}

#[tauri::command]
pub fn vscode_bounds(app: AppHandle, bounds: Bounds) {
    if let (true, Some(w)) = (bounds.ok() && WANT_VISIBLE.load(Ordering::Relaxed), app.get_webview(LABEL)) {
        let _ = w.set_bounds(bounds.rect());
    }
}

/// The page is left (or a box is shown over the editor): the view steps aside, focus goes back.
#[tauri::command]
pub fn vscode_hide(app: AppHandle) {
    WANT_VISIBLE.store(false, Ordering::Relaxed);
    if let Some(w) = app.get_webview(LABEL) {
        let _ = w.hide();
    }
    if let Some(m) = app.get_webview("main") {
        let _ = m.set_focus();
    }
}

/// Stops the server (and its terminals); the next show starts it again.
#[tauri::command]
pub fn vscode_restart(app: AppHandle) {
    vscode_hide(app.clone());
    if let Some(w) = app.get_webview(LABEL) {
        let _ = w.close();
    }
    vscode::server().stop();
}

#[tauri::command]
pub async fn vscode_open_folder(app: AppHandle) -> Result<Option<String>, String> {
    let picked = crate::features::pick_folder(app).await;
    if let Some(p) = &picked {
        *PENDING_FOLDER.lock().unwrap() = Some(PathBuf::from(p));
    }
    Ok(picked)
}

#[tauri::command]
pub fn vscode_open_projects() -> Result<String, String> {
    let p = vscode::projects_dir();
    std::fs::create_dir_all(&p).map_err(|e| format!("file-write: {e}"))?;
    *PENDING_FOLDER.lock().unwrap() = Some(p.clone());
    Ok(p.to_string_lossy().to_string())
}

/// Code from the chat: saved in its own folder under the projects folder, opened next.
#[tauri::command]
pub fn vscode_snippet(st: S, code: String, lang: String) -> Result<String, String> {
    let code: String = code.chars().take(2_000_000).collect();
    let dir = vscode::save_snippet(&code, &lang, &st.settings().lang)?;
    *PENDING_FOLDER.lock().unwrap() = Some(dir.clone());
    Ok(dir.to_string_lossy().to_string())
}

/// Points Continue at the running model through the local API (when both are there).
fn refresh_ai_config(st: &App) -> bool {
    let s = st.settings();
    if !vscode::ai_installed(&st.dir) || !s.api_enabled || s.api_key.is_empty() {
        return false;
    }
    let model = st.engines.connection().map(|c| c.model).unwrap_or_default();
    vscode::sync_continue_config(&st.dir, s.api_port, &s.api_key, &model, &s.lang).is_ok()
}

/// Turns on the local API (fixed key) if needed, installs Continue from Open VSX, points it at
/// the running model and reloads the editor.
#[tauri::command]
pub async fn vscode_connect_ai(app: AppHandle, st: S<'_>, srv: State<'_, Arc<crate::api::ApiServer>>) -> Result<bool, String> {
    let s = st.settings();
    if !s.api_enabled || s.api_key.is_empty() {
        let key = if s.api_key.is_empty() { crate::device::new_api_key() } else { s.api_key.clone() };
        {
            let mut g = st.settings.lock().unwrap();
            g.apply(&json!({"api_enabled": true, "api_key": key}));
            g.save(&st.dir.join("settings.json"));
        }
        if let Some(e) = crate::device::api_apply(st.inner(), &srv) {
            return Err(format!("api-failed: {e}"));
        }
    }
    let dir = st.dir.clone();
    blocking(move || vscode::install_ai(&dir)).await??;
    refresh_ai_config(&st);
    if let Some(w) = app.get_webview(LABEL) {
        let _ = w.reload();
    }
    Ok(true)
}

/// Continue's chat box: its own shortcut (Ctrl+L) given to the editor page.
#[tauri::command]
pub fn vscode_ask_ai(app: AppHandle) -> bool {
    let Some(w) = app.get_webview(LABEL).filter(|_| WANT_VISIBLE.load(Ordering::Relaxed)) else { return false };
    let _ = w.set_focus();
    let js = "(() => { const t = document.activeElement || document.body; for (const type of ['keydown', 'keyup']) t.dispatchEvent(new KeyboardEvent(type, { key: 'l', code: 'KeyL', keyCode: 76, which: 76, ctrlKey: true, bubbles: true, cancelable: true })); })()";
    w.eval(js).is_ok()
}

/// Code completion on/off: the coding model's server, and Continue pointed at it.
#[tauri::command]
pub async fn vscode_code_complete(st: S<'_>, on: bool) -> Result<bool, String> {
    coder::set_enabled(&st.dir, on);
    let lang = st.settings().lang;
    if !on {
        coder::coder().stop();
        vscode::sync_autocomplete(&st.dir, None, "", &lang);
        return Ok(false);
    }
    if !vscode::ai_installed(&st.dir) {
        return Ok(false);
    }
    let (d, e) = (st.dir.clone(), st.engines.engine_dir("llamacpp"));
    let r = blocking(move || coder::coder().ensure(&d, &e)).await?;
    match r {
        Ok((p, k)) => Ok(vscode::sync_autocomplete(&st.dir, Some((p, &k)), coder::MODEL_NAME, &lang)),
        Err(e) => {
            coder::set_enabled(&st.dir, false);
            Err(e)
        }
    }
}

/// On exit: the editor server (and its terminals) and the completion model go too.
pub fn stop_all() {
    vscode::server().stop();
    coder::coder().stop();
    images::cancel();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_webview_host_files_are_served() {
        let d = std::env::temp_dir().join(format!("nakhla-pre-{}", crate::util::random_hex(6)));
        let root = d.join("vs");
        let pre = root.join("out/vs/workbench/contrib/webview/browser/pre");
        std::fs::create_dir_all(&pre).unwrap();
        std::fs::write(root.join("out/server-main.js"), "").unwrap();
        std::fs::write(root.join(if cfg!(windows) { "node.exe" } else { "node" }), "").unwrap();
        std::fs::write(pre.join("index.html"), "<p>").unwrap();
        std::fs::write(pre.join("service-worker.js"), "x").unwrap();
        std::env::set_var("NAKHLA_AI_VSCODE_DIR", &root);
        let base = "https://0abc.vscode-cdn.net/insider/ef65/out/vs/workbench/contrib/webview/browser/pre/";
        let (k, b) = pre_file(&d, &format!("{base}index.html?id=1&parentId=2")).unwrap();
        assert_eq!((k, b.as_slice()), ("text/html; charset=utf-8", b"<p>".as_slice()));
        assert_eq!(pre_file(&d, &format!("{base}service-worker.js")).unwrap().0, "text/javascript; charset=utf-8");
        assert!(pre_file(&d, &format!("{base}..%2Fx.js")).is_none());
        assert!(pre_file(&d, &format!("{base}missing.js")).is_none());
        assert!(pre_file(&d, "https://evil.example/out/vs/workbench/contrib/webview/browser/pre/index.html").is_none());
        std::env::remove_var("NAKHLA_AI_VSCODE_DIR");
        let _ = std::fs::remove_dir_all(d);
    }
}
