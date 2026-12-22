//! "عقل جهازك" (the Electron app's brain.js): the user's folders (Desktop, Documents, Downloads,
//! Pictures by default) are read and kept up to date, so the chat can find a file by what is in it.
//! - Names: every file under the folders, in memory and in <data>/brain/names.json, so find_files
//!   answers from the list instead of walking the disk.
//! - Contents: the folders are library folders (knowledge.rs); the page reads new and changed
//!   files into the library (kb.js `indexAll`) when the computer has been idle for a minute, and
//!   stops as soon as the user is back.

use crate::{agent, knowledge, App};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, State};

type S<'a> = State<'a, Arc<App>>;

const MAX_NAMES: usize = 300_000;
const DEPTH: u32 = 10;
pub const IDLE_SECONDS: u64 = 60;
/// A pass (names + new or changed files) at most this often, and only while idle.
const PASS_EVERY_MS: u64 = 30 * 60 * 1000;

static NAMES: Mutex<Option<Vec<String>>> = Mutex::new(None);
/// The folders of a turned-on brain (empty when off), for `names_under`.
static ACTIVE: Mutex<Vec<String>> = Mutex::new(Vec::new());
static LAST_PASS: AtomicU64 = AtomicU64::new(0);
/// Test runs set the idle time (seconds; -1 = the real one).
static TEST_IDLE: AtomicI64 = AtomicI64::new(-1);

fn names_file(data: &Path) -> PathBuf {
    data.join("brain").join("names.json")
}

/// Desktop, Documents, Downloads and Pictures.
pub fn default_folders() -> Vec<String> {
    agent::places().into_iter().filter(|(k, _)| ["desktop", "documents", "downloads", "pictures"].contains(k)).map(|(_, p)| p.to_string_lossy().into_owned()).collect()
}

/// The long, real form used by the library index (same as `kb_add_folder`).
fn canon(p: &str) -> String {
    std::fs::canonicalize(p).map(|c| c.to_string_lossy().trim_start_matches(r"\\?\").to_string()).unwrap_or_else(|_| p.trim_end_matches(['\\', '/']).to_string())
}

fn under(file: &str, folder: &str) -> bool {
    file.to_lowercase().starts_with(&format!("{}{}", folder.trim_end_matches(['\\', '/']).to_lowercase(), std::path::MAIN_SEPARATOR))
}

/// Seconds since the last keyboard or mouse input.
pub fn idle_seconds() -> u64 {
    let t = TEST_IDLE.load(Ordering::Relaxed);
    if t >= 0 {
        return t as u64;
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::SystemInformation::GetTickCount;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
        let mut li = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        if GetLastInputInfo(&mut li) != 0 {
            return u64::from(GetTickCount().wrapping_sub(li.dwTime) / 1000);
        }
    }
    0
}

/// Every file under the folders (hidden folders, node_modules and the recycle bin skipped).
pub fn build_names(data: &Path, folders: &[String]) -> usize {
    let mut list: Vec<String> = vec![];
    for d in folders.iter().filter(|d| Path::new(d).is_dir()) {
        if list.len() >= MAX_NAMES {
            break;
        }
        list.extend(agent::walk(Path::new(d), DEPTH, MAX_NAMES - list.len(), true).into_iter().map(|p| p.to_string_lossy().into_owned()));
    }
    let n = list.len();
    let _ = crate::util::write_json(&names_file(data), &json!({"at": crate::util::now_ms(), "names": list}));
    *NAMES.lock().unwrap() = Some(list);
    n
}

fn ensure_loaded(data: &Path) {
    let mut g = NAMES.lock().unwrap();
    if g.is_none() {
        let v: Value = crate::util::read_json(&names_file(data));
        *g = v["names"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect());
    }
}

/// Files under these folders from the list, or None when the list does not cover them all
/// (the brain is off, not built yet, or a folder outside it): then the caller walks the disk.
pub fn names_under(roots: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let active = ACTIVE.lock().unwrap().clone();
    if active.is_empty() || roots.is_empty() {
        return None;
    }
    let roots: Vec<String> = roots.iter().map(|r| r.to_string_lossy().trim_end_matches(['\\', '/']).to_string()).collect();
    let covered = |r: &String| active.iter().any(|d| r.eq_ignore_ascii_case(d.trim_end_matches(['\\', '/'])) || under(r, d));
    if !roots.iter().all(covered) {
        return None;
    }
    let g = NAMES.lock().unwrap();
    let names = g.as_ref()?;
    Some(names.iter().filter(|p| roots.iter().any(|r| under(p, r))).map(PathBuf::from).collect())
}

/// Library folders follow the brain's: `before` ones that are gone are removed (with their
/// passages), `after` ones are added. The user's own library folders stay.
fn sync_library(data: &Path, before: &[String], after: &[String]) {
    let mut idx = knowledge::load(data);
    let gone: Vec<&String> = before.iter().filter(|d| !after.iter().any(|a| a.eq_ignore_ascii_case(d))).collect();
    if let Some(f) = idx["folders"].as_array_mut() {
        f.retain(|x| !gone.iter().any(|g| x.as_str().is_some_and(|x| x.eq_ignore_ascii_case(g))));
        for a in after {
            if !f.iter().any(|x| x.as_str().is_some_and(|x| x.eq_ignore_ascii_case(a))) {
                f.push(json!(a));
            }
        }
    }
    if let Some(files) = idx["files"].as_object_mut() {
        files.retain(|k, _| !gone.iter().any(|g| under(k, g)));
    }
    knowledge::save(data, &idx);
}

pub fn status(st: &App) -> Value {
    let s = st.settings();
    ensure_loaded(&st.dir);
    let idx = knowledge::load(&st.dir);
    let mine: Vec<&String> = s.brain_folders.iter().collect();
    let (mut read, mut failed, mut passages) = (0, 0, 0);
    for (k, f) in idx["files"].as_object().into_iter().flatten() {
        if mine.iter().any(|d| under(k, d)) {
            if f["error"].is_string() {
                failed += 1;
            } else {
                read += 1;
                passages += f["chunks"].as_array().map_or(0, |c| c.len());
            }
        }
    }
    let known = if s.brain_enabled { NAMES.lock().unwrap().as_ref().map_or(0, |n| n.len()) } else { 0 };
    json!({
        "enabled": s.brain_enabled, "folders": s.brain_folders, "known": known, "read": read, "failed": failed, "passages": passages,
        "updatedAt": idx["updatedAt"], "lastPass": LAST_PASS.load(Ordering::Relaxed),
        "engine": crate::engines::llamacpp::installed(&st.engines.engine_dir("llamacpp")).is_some(),
        "model": knowledge::find_model(&st.model_dirs()).is_some(),
    })
}

fn set_active(enabled: bool, folders: &[String]) {
    *ACTIVE.lock().unwrap() = if enabled { folders.to_vec() } else { vec![] };
}

fn save_folders(st: &App, on: bool, folders: Vec<String>) {
    let mut s = st.settings.lock().unwrap();
    s.apply(&json!({"brain_enabled": on, "brain_folders": folders}));
    s.save(&st.dir.join("settings.json"));
}

/// The pass: names now; the page then reads new and changed files into the library.
fn pass(st: &App) -> usize {
    let s = st.settings();
    let n = build_names(&st.dir, &s.brain_folders);
    LAST_PASS.store(crate::util::now_ms(), Ordering::Relaxed);
    n
}

/// Background check every 30 s: a pass when the brain is on, the computer has been idle for a
/// minute and the last pass is old. The page hears `brain-pass` and reads the files.
pub fn start(st: Arc<App>, app: AppHandle) {
    let s = st.settings();
    set_active(s.brain_enabled, &s.brain_folders);
    let tick = std::env::var("NAKHLA_AI_BRAIN_TICK_MS").ok().filter(|_| App::offscreen()).and_then(|v| v.parse().ok()).unwrap_or(30_000u64);
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(tick));
        let s = st.settings();
        let due = crate::util::now_ms().saturating_sub(LAST_PASS.load(Ordering::Relaxed)) >= PASS_EVERY_MS;
        if s.brain_enabled && due && idle_seconds() >= IDLE_SECONDS {
            pass(&st);
            let _ = app.emit("brain-pass", status(&st));
        }
    });
}

#[tauri::command(async)]
pub fn brain_status(st: S) -> Value {
    status(&st)
}

/// On (with the default folders when none were chosen) or off. Off takes the brain's folders out
/// of the library and forgets the names.
#[tauri::command]
pub async fn brain_enable(st: S<'_>, on: bool) -> Result<Value, String> {
    let st = st.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let s = st.settings();
        if on {
            let list: Vec<String> = if s.brain_folders.is_empty() { default_folders() } else { s.brain_folders.clone() };
            let list: Vec<String> = list.iter().filter(|d| Path::new(d).is_dir()).map(|d| canon(d)).take(20).collect();
            sync_library(&st.dir, &s.brain_folders, &list);
            save_folders(&st, true, list.clone());
            set_active(true, &list);
            pass(&st);
        } else {
            sync_library(&st.dir, &s.brain_folders, &[]);
            save_folders(&st, false, s.brain_folders.clone());
            set_active(false, &[]);
            *NAMES.lock().unwrap() = None;
            let _ = std::fs::remove_file(names_file(&st.dir));
        }
        status(&st)
    })
    .await
    .map_err(|e| e.to_string())
}

fn set_folders(st: &App, list: Vec<String>) -> Result<Value, String> {
    let s = st.settings();
    let mut next: Vec<String> = vec![];
    for d in list.iter().filter(|d| Path::new(d).is_dir()).map(|d| canon(d)) {
        if !next.iter().any(|x| x.eq_ignore_ascii_case(&d)) {
            next.push(d);
        }
    }
    next.truncate(20);
    if s.brain_enabled {
        sync_library(&st.dir, &s.brain_folders, &next);
    }
    save_folders(st, s.brain_enabled, next.clone());
    set_active(s.brain_enabled, &next);
    if s.brain_enabled {
        pass(st);
    }
    Ok(status(st))
}

#[tauri::command]
pub async fn brain_add_folder(st: S<'_>, path: String) -> Result<Value, String> {
    if !Path::new(&path).is_dir() {
        return Err("kb-not-folder".into());
    }
    let st = st.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut list = st.settings().brain_folders;
        list.push(path);
        set_folders(&st, list)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn brain_remove_folder(st: S<'_>, path: String) -> Result<Value, String> {
    let st = st.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let list = st.settings().brain_folders.into_iter().filter(|d| !d.eq_ignore_ascii_case(&path)).collect();
        set_folders(&st, list)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// "حدّث الآن": the names at once; the page reads the files right after.
#[tauri::command]
pub async fn brain_refresh(st: S<'_>) -> Result<Value, String> {
    let st = st.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if !st.settings().brain_enabled {
            return Err("brain-off".to_string());
        }
        pass(&st);
        Ok(status(&st))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The page stopped reading because the user came back: the next idle minute continues.
#[tauri::command]
pub fn brain_unfinished() {
    LAST_PASS.store(0, Ordering::Relaxed);
}

#[tauri::command]
pub fn idle_seconds_cmd() -> u64 {
    idle_seconds()
}

/// Test runs only: pretend the computer has been idle this long (-1 = the real idle time).
#[tauri::command]
pub fn brain_test_idle(secs: i64) -> Result<(), String> {
    if !App::offscreen() {
        return Err("test only".into());
    }
    TEST_IDLE.store(secs, Ordering::Relaxed);
    LAST_PASS.store(0, Ordering::Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_cover_only_brain_folders() {
        let d = std::env::temp_dir().join(format!("nakhla-brain-{}", crate::util::now_ms()));
        let docs = d.join("docs");
        std::fs::create_dir_all(docs.join("sub")).unwrap();
        std::fs::create_dir_all(docs.join(".hidden")).unwrap();
        std::fs::write(docs.join("عقد أحمد.pdf"), "x").unwrap();
        std::fs::write(docs.join("sub").join("bill.txt"), "x").unwrap();
        std::fs::write(docs.join(".hidden").join("x.txt"), "x").unwrap();
        let folder = canon(&docs.to_string_lossy());
        assert_eq!(build_names(&d, &[folder.clone()]), 2);
        set_active(true, &[folder.clone()]);
        let sub = names_under(&[PathBuf::from(&folder).join("sub")]).unwrap();
        assert_eq!(sub.len(), 1);
        assert_eq!(names_under(&[PathBuf::from(&folder)]).unwrap().len(), 2);
        assert!(names_under(&[d.join("elsewhere")]).is_none(), "a folder outside the brain is walked");
        set_active(false, &[]);
        assert!(names_under(&[PathBuf::from(&folder)]).is_none());
        // Library folders follow: added, then removed with their passages; the user's own stay.
        let mut idx = knowledge::load(&d);
        idx["folders"] = json!(["C:\\mine"]);
        idx["files"] = json!({format!("{folder}\\a.txt"): {"chunks": []}, "C:\\mine\\b.txt": {"chunks": []}});
        knowledge::save(&d, &idx);
        sync_library(&d, &[], &[folder.clone()]);
        assert_eq!(knowledge::load(&d)["folders"].as_array().unwrap().len(), 2);
        sync_library(&d, &[folder.clone()], &[]);
        let idx = knowledge::load(&d);
        assert_eq!(idx["folders"], json!(["C:\\mine"]));
        assert_eq!(idx["files"].as_object().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(d);
    }
}
