//! Commands for voice input (whisper.cpp), reading aloud (Piper) and translating a whole file.
//! Audio and file bytes travel as raw IPC bodies (no JSON number arrays); WAV comes back as an
//! ArrayBuffer. The state lives in `App`, the voice server in `voice::whisper()`.

use crate::{translate, tts, voice, App};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::{AppHandle, Emitter, State};

type S<'a> = State<'a, Arc<App>>;

static TTS_CANCEL: AtomicBool = AtomicBool::new(false);
static LLM_CANCEL: AtomicBool = AtomicBool::new(false);

fn raw(req: &Request<'_>) -> Result<Vec<u8>, String> {
    match req.body() {
        InvokeBody::Raw(b) => Ok(b.clone()),
        _ => Err("bad-request".into()),
    }
}

fn header(req: &Request<'_>, name: &str) -> Option<String> {
    req.headers().get(name).and_then(|v| v.to_str().ok()).map(String::from)
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())
}

// ---------- voice input ----------

#[tauri::command(async)]
pub fn voice_status(st: S) -> Value {
    let mut v = voice::status(&st.dir, &st.settings().voice_model);
    v["running"] = json!(voice::whisper().running());
    v["lang"] = json!(voice::language(&st.settings()));
    v
}

/// Downloads the program and model; `voice-progress` events {stage, done, total}.
#[tauri::command]
pub async fn voice_install(app: AppHandle, st: S<'_>) -> Result<Value, String> {
    let (dir, kind) = (st.dir.clone(), st.settings().voice_model);
    let cancel = voice::whisper().cancel.clone();
    cancel.store(false, Ordering::Relaxed);
    blocking(move || voice::install(&dir, &kind, &cancel, |stage, done, total| {
        let _ = app.emit("voice-progress", json!({"stage": stage, "done": done, "total": total}));
    }))
    .await?
}

#[tauri::command]
pub fn voice_cancel() {
    voice::whisper().cancel.store(true, Ordering::Relaxed);
}

/// Body: 16 kHz mono WAV bytes. Header `x-segments: 1` returns the timed pieces.
#[tauri::command]
pub async fn voice_transcribe(st: S<'_>, request: Request<'_>) -> Result<Value, String> {
    let wav = raw(&request)?;
    let segments = header(&request, "x-segments").as_deref() == Some("1");
    let lang = header(&request, "x-lang");
    let (dir, s, engine_dir) = (st.dir.clone(), st.settings(), st.engines.engine_dir("llamacpp"));
    blocking(move || {
        let w = voice::whisper();
        let r = w.transcribe(&dir, &s, &engine_dir, &wav, segments, lang, "");
        w.release(); // the graphics card goes back to the chat model
        r
    })
    .await?
}

// ---------- reading aloud ----------

#[tauri::command(async)]
pub fn tts_status(st: S) -> Value {
    tts::status(&st.dir)
}

#[tauri::command]
pub async fn tts_plan() -> Result<Value, String> {
    blocking(tts::plan).await?
}

#[tauri::command]
pub async fn tts_install(app: AppHandle, st: S<'_>) -> Result<Value, String> {
    let dir = st.dir.clone();
    TTS_CANCEL.store(false, Ordering::Relaxed);
    blocking(move || tts::install(&dir, &TTS_CANCEL, |stage, done, total| {
        let _ = app.emit("tts-progress", json!({"stage": stage, "done": done, "total": total}));
    }))
    .await?
}

#[tauri::command]
pub fn tts_cancel() {
    TTS_CANCEL.store(true, Ordering::Relaxed);
}

/// Text (one piece of up to 2000 characters) -> WAV bytes (an ArrayBuffer; empty for no text).
#[tauri::command]
pub async fn tts_synth(st: S<'_>, text: String) -> Result<Response, String> {
    let dir = st.dir.clone();
    Ok(Response::new(blocking(move || tts::synth(&dir, &text)).await??))
}

// ---------- translating a file ----------

/// Body: the .docx bytes; header `x-name`: the file name, URI-encoded.
#[tauri::command]
pub async fn translate_parse_docx(request: Request<'_>) -> Result<Value, String> {
    let bytes = raw(&request)?;
    if bytes.len() > translate::MAX_BYTES {
        return Err("file-too-big".into());
    }
    let name = header(&request, "x-name").map(|n| decode_uri(&n)).unwrap_or_else(|| "file.docx".into());
    blocking(move || {
        let (job, units) = translate::parse_docx(bytes)?;
        translate::check_units(&units)?;
        Ok(json!({"id": translate::remember(&name, job), "units": units, "kind": "docx"}))
    })
    .await?
}

/// The text of each PDF page (read by pdf.js in the page).
#[tauri::command(async)]
pub fn translate_parse_pdf(name: String, pages: Vec<String>) -> Result<Value, String> {
    let (job, units) = translate::parse_pdf_pages(&pages)?;
    translate::check_units(&units)?;
    Ok(json!({"id": translate::remember(&name, job), "units": units, "kind": "pdf"}))
}

/// Writes the translated Word file: a save box (test runs: the data folder's "translated").
/// Returns {saved, path}.
#[tauri::command]
pub async fn translate_build(app: AppHandle, st: S<'_>, id: String, translations: Vec<String>, lang: String, suffix: String) -> Result<Value, String> {
    let (file, bytes) = translate::build(&id, &translations, &lang, &suffix)?;
    let path: Option<PathBuf> = if App::offscreen() {
        let d = st.dir.join("translated");
        std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
        Some(d.join(&file))
    } else {
        use tauri_plugin_dialog::DialogExt;
        let (tx, rx) = std::sync::mpsc::channel();
        app.dialog().file().set_file_name(&file).add_filter("Word", &["docx"]).save_file(move |f| {
            let _ = tx.send(f.and_then(|p| p.into_path().ok()));
        });
        blocking(move || rx.recv().ok().flatten()).await?
    };
    let Some(path) = path else { return Ok(json!({"saved": false})) };
    std::fs::write(&path, bytes).map_err(|e| format!("file-write: {e}"))?;
    Ok(json!({"saved": true, "path": path}))
}

/// Shows the saved file in Explorer.
#[tauri::command]
pub fn translate_reveal(path: String) -> Result<(), String> {
    let p = PathBuf::from(&path);
    if App::offscreen() || !p.is_file() || p.extension().and_then(|e| e.to_str()) != Some("docx") {
        return Ok(());
    }
    crate::util::hidden("explorer").arg(format!("/select,{}", p.display())).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// One whole (not streamed) answer from the running model, for translating pieces of text.
#[tauri::command]
pub async fn llm_complete(st: S<'_>, messages: Vec<Value>, max_tokens: Option<u32>) -> Result<String, String> {
    let conn = st.engines.connection().ok_or("engine-not-ready")?;
    let entry = crate::models::catalog().into_iter().find(|m| m.id == conn.model_id);
    let mut sampling = entry.as_ref().map(|m| m.sampling.clone()).unwrap_or(json!({}));
    if !sampling.is_object() {
        sampling = json!({});
    }
    // The model's own sampling advice; a low temperature only for models without it.
    let temperature = if sampling.get("temperature").is_some() { None } else { Some(0.2) };
    if let Some(n) = max_tokens {
        sampling["max_tokens"] = json!(n.clamp(16, 8192));
    }
    let thinking = (conn.engine == "llamacpp" || conn.engine == "koboldcpp").then_some(false);
    LLM_CANCEL.store(false, Ordering::Relaxed);
    blocking(move || {
        let mut out = String::new();
        let req = crate::chat::Request { base: &conn.base, key: conn.key.as_deref(), model: &conn.model, messages, temperature, sampling, thinking };
        let stats = crate::chat::stream(req, &LLM_CANCEL, |d| out.push_str(&d.content))?;
        if stats.stopped && LLM_CANCEL.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        Ok(strip_think(&out))
    })
    .await?
}

#[tauri::command]
pub fn llm_cancel() {
    LLM_CANCEL.store(true, Ordering::Relaxed);
}

/// A reply without a leading <think>…</think> block (models that think anyway).
pub fn strip_think(s: &str) -> String {
    let t = s.trim_start();
    if let Some(rest) = t.strip_prefix("<think>") {
        if let Some(i) = rest.find("</think>") {
            return rest[i + 8..].trim().to_string();
        }
    }
    s.trim().to_string()
}

/// encodeURIComponent undone (bad sequences are kept as they are).
pub fn decode_uri(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_names_decode() {
        assert_eq!(decode_uri("%D8%AA%D9%82%D8%B1%D9%8A%D8%B1.docx"), "تقرير.docx");
        assert_eq!(decode_uri("a%2"), "a%2");
        assert_eq!(decode_uri("100%"), "100%");
    }

    #[test]
    fn think_is_stripped() {
        assert_eq!(strip_think("<think>hmm</think>\n⟦1⟧ مرحبا"), "⟦1⟧ مرحبا");
        assert_eq!(strip_think("  plain "), "plain");
    }
}
