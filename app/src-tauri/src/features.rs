//! Commands of the features ported in phase 2 (knowledge library, …). The state lives in `App`.

use crate::{knowledge, App};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

type S<'a> = State<'a, Arc<App>>;

// ---------- knowledge library ----------

fn kb_exe(st: &App) -> Result<PathBuf, String> {
    crate::engines::llamacpp::installed(&st.engines.engine_dir("llamacpp")).ok_or_else(|| "kb-no-engine".to_string())
}

fn kb_model(st: &App) -> Option<PathBuf> {
    knowledge::find_model(&st.model_dirs())
}

#[tauri::command(async)]
pub fn kb_status(st: S) -> Value {
    let mut v = knowledge::status(&st.dir);
    v["model"] = json!(kb_model(&st));
    v["engine"] = json!(kb_exe(&st).is_ok());
    v
}

#[tauri::command]
pub fn kb_add_folder(st: S, path: String) -> Result<Value, String> {
    let p = PathBuf::from(&path);
    if !p.is_dir() {
        return Err("kb-not-folder".into());
    }
    let mut idx = knowledge::load(&st.dir);
    let abs = std::fs::canonicalize(&p).map(|c| c.to_string_lossy().trim_start_matches(r"\\?\").to_string()).unwrap_or(path);
    let folders = idx["folders"].as_array_mut().ok_or("bad index")?;
    if !folders.iter().any(|f| f == &json!(abs)) {
        folders.push(json!(abs));
    }
    knowledge::save(&st.dir, &idx);
    Ok(knowledge::status(&st.dir))
}

#[tauri::command]
pub fn kb_remove_folder(st: S, path: String) -> Value {
    let mut idx = knowledge::load(&st.dir);
    if let Some(f) = idx["folders"].as_array_mut() {
        f.retain(|x| x != &json!(path));
    }
    let prefix = format!("{}{}", path.trim_end_matches(['\\', '/']), std::path::MAIN_SEPARATOR).to_lowercase();
    if let Some(files) = idx["files"].as_object_mut() {
        files.retain(|k, _| !k.to_lowercase().starts_with(&prefix));
    }
    knowledge::save(&st.dir, &idx);
    knowledge::status(&st.dir)
}

#[tauri::command(async)]
pub fn kb_plan(st: S) -> Vec<Value> {
    knowledge::plan(&st.dir)
}

/// The bytes of a file inside a library folder, for the page's document reader.
#[tauri::command(async)]
pub fn kb_read(st: S, path: String) -> Result<tauri::ipc::Response, String> {
    let p = Path::new(&path);
    if !knowledge::inside_folders(&st.dir, p) {
        return Err("kb-outside".into());
    }
    let meta = std::fs::metadata(p).map_err(|e| e.to_string())?;
    if meta.len() > knowledge::MAX_FILE_BYTES {
        return Err("file-too-big".into());
    }
    Ok(tauri::ipc::Response::new(std::fs::read(p).map_err(|e| e.to_string())?))
}

#[tauri::command]
pub async fn kb_add_text(st: S<'_>, path: String, size: u64, mtime: f64, text: String) -> Result<usize, String> {
    if !knowledge::inside_folders(&st.dir, Path::new(&path)) {
        return Err("kb-outside".into());
    }
    let exe = kb_exe(&st)?;
    let model = kb_model(&st).ok_or("kb-no-model")?;
    let app = st.inner().clone();
    tauri::async_runtime::spawn_blocking(move || knowledge::add_text(&app.dir, &app.embedder, &exe, &model, &path, size, mtime, &text)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn kb_mark_error(st: S, path: String, size: u64, mtime: f64, code: String) {
    knowledge::mark_error(&st.dir, &path, size, mtime, &code.chars().take(60).collect::<String>());
}

/// The model leaves memory: after indexing, and right after each question.
#[tauri::command]
pub fn kb_release(st: S) {
    st.embedder.stop();
}

#[tauri::command]
pub async fn kb_search(st: S<'_>, question: String, limit: Option<usize>) -> Result<Vec<Value>, String> {
    let idx = knowledge::load(&st.dir);
    if idx["files"].as_object().is_none_or(|f| f.is_empty()) {
        return Ok(vec![]);
    }
    let exe = kb_exe(&st)?;
    let model = kb_model(&st).ok_or("kb-no-model")?;
    let app = st.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let q = app.embedder.embed(&exe, &model, &[knowledge::query_text(&question)])?;
        app.embedder.stop();
        Ok(knowledge::rank(&idx, &q[0], limit.unwrap_or(5).min(12)))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Downloads the embedding model (about 640 MB) with `kb-model-progress` events.
#[tauri::command]
pub fn kb_model_download(app: AppHandle, st: S) -> Result<(), String> {
    if kb_model(&st).is_some() {
        return Ok(());
    }
    let dir = st.dir.join("models").join(knowledge::EMBED_REPO.replace('/', "--"));
    let cancel = st.kb_cancel.clone();
    cancel.store(false, std::sync::atomic::Ordering::Relaxed);
    std::thread::spawn(move || {
        let r = (|| -> Result<(), String> {
            let files = crate::models::resolve_files(knowledge::EMBED_REPO, knowledge::EMBED_QUANT)?;
            let (path, size, sha) = files.first().cloned().ok_or("no file")?;
            let url = format!("https://huggingface.co/{}/resolve/main/{path}", knowledge::EMBED_REPO);
            let mut last = std::time::Instant::now();
            crate::download::download(&url, &dir.join(path.rsplit('/').next().unwrap_or(&path)), Some(size), sha.as_deref(), &cancel, |d, t| {
                if last.elapsed().as_millis() > 250 {
                    last = std::time::Instant::now();
                    let _ = app.emit("kb-model-progress", json!({"state": "downloading", "done": d, "total": t}));
                }
            })
            .map_err(|e| e.to_string())
        })();
        let _ = app.emit("kb-model-progress", match r {
            Ok(()) => json!({"state": "done"}),
            Err(e) => json!({"state": if e == "cancelled" { "paused" } else { "error" }, "error": e}),
        });
    });
    Ok(())
}

#[tauri::command]
pub fn kb_model_cancel(st: S) {
    st.kb_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
}

// ---------- web search ----------

#[tauri::command]
pub async fn web_search(query: String) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || crate::web::search(&query)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn web_open(url: String) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || crate::web::open_page(&url)).await.map_err(|e| e.to_string())?
}

/// A folder chosen in the system dialog (or None).
#[tauri::command]
pub async fn pick_folder(app: AppHandle) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = std::sync::mpsc::channel();
    app.dialog().file().pick_folder(move |f| {
        let _ = tx.send(f.and_then(|p| p.into_path().ok()).map(|p| p.to_string_lossy().into_owned()));
    });
    tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten()).await.ok().flatten()
}
