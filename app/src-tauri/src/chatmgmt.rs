//! Commands for chat management: search, pin / folder, backup and restore (the Electron app's
//! file format, with the settings and personas it carries), personas.

use crate::{chats, personas, App};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, State};

type S<'a> = State<'a, Arc<App>>;

/// Settings a backup carries: (Electron name, our name). No keys, ports or folders.
const BACKUP_SETTINGS: [(&str, &str); 15] = [
    ("memory", "memory"), ("memoryEnabled", "memory_enabled"), ("systemPrompt", "system_prompt"), ("language", "lang"), ("theme", "theme"),
    ("temperature", "temperature"), ("webSearch", "web_search"), ("kbInChat", "kb_in_chat"), ("contextSize", "context_size"), ("kvCache", "kv_cache"),
    ("quickEnabled", "quick_enabled"), ("quickKey", "quick_key"), ("tasks", "tasks"), ("agentMode", "agent_mode"), ("mcpServers", "mcp_servers"),
];

pub fn backup_data(st: &App) -> Value {
    let mut data = chats::export_all(&st.dir.join("chats"));
    let s = serde_json::to_value(st.settings()).unwrap_or_default();
    data["settings"] = Value::Object(BACKUP_SETTINGS.iter().map(|(e, r)| (e.to_string(), s[*r].clone())).collect());
    data["personas"] = json!(personas::list(&st.dir));
    data
}

pub fn restore_data(st: &App, data: &Value) -> Result<Value, String> {
    let r = chats::import_all(&st.dir.join("chats"), data).map_err(|e| format!("backup-invalid: {e}"))?;
    if let Some(o) = data["settings"].as_object() {
        let patch: serde_json::Map<String, Value> = BACKUP_SETTINGS.iter().filter_map(|(e, ours)| o.get(*e).map(|v| (ours.to_string(), v.clone()))).collect();
        let mut s = st.settings.lock().unwrap();
        s.apply(&Value::Object(patch));
        s.save(&st.settings_file());
    }
    for p in data["personas"].as_array().into_iter().flatten().take(200) {
        let _ = personas::save(&st.dir, p);
    }
    Ok(r)
}

async fn pick_file(app: &AppHandle, save: bool, name: String) -> Option<PathBuf> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = std::sync::mpsc::channel();
    let d = app.dialog().file().add_filter("JSON", &["json"]);
    if save {
        d.set_file_name(name).save_file(move |f| {
            let _ = tx.send(f.and_then(|p| p.into_path().ok()));
        });
    } else {
        d.pick_file(move |f| {
            let _ = tx.send(f.and_then(|p| p.into_path().ok()));
        });
    }
    tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten()).await.ok().flatten()
}

/// Test runs pass a path instead of the file dialog (refused outside them).
fn test_path(path: Option<String>) -> Result<Option<PathBuf>, String> {
    match path {
        Some(_) if std::env::var_os("NAKHLA_AI_OFFSCREEN").is_none() => Err("test only".into()),
        p => Ok(p.map(PathBuf::from)),
    }
}

#[tauri::command]
pub fn chats_search(st: S, query: String) -> Vec<Value> {
    chats::search(&st.dir.join("chats"), &query.chars().take(200).collect::<String>())
}

#[tauri::command]
pub fn chat_set_meta(st: S, id: String, pinned: Option<bool>, folder: Option<String>) -> Result<Value, String> {
    chats::set_meta(&st.dir.join("chats"), &id, pinned, folder.as_deref())
}

/// Saves every chat (with memory, instructions and personas) to a file the user picks. Null = cancelled.
#[tauri::command]
pub async fn chats_backup(app: AppHandle, st: S<'_>, path: Option<String>) -> Result<Option<Value>, String> {
    let file = match test_path(path)? {
        Some(p) => p,
        None => {
            let name = format!("nakhla-chats-{}.json", today());
            match pick_file(&app, true, name).await {
                Some(p) => p,
                None => return Ok(None),
            }
        }
    };
    let data = backup_data(&st);
    std::fs::write(&file, serde_json::to_vec(&data).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(Some(json!({"count": data["chats"].as_array().map_or(0, |a| a.len())})))
}

#[tauri::command]
pub async fn chats_restore(app: AppHandle, st: S<'_>, path: Option<String>) -> Result<Option<Value>, String> {
    let file = match test_path(path)? {
        Some(p) => p,
        None => match pick_file(&app, false, String::new()).await {
            Some(p) => p,
            None => return Ok(None),
        },
    };
    if std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0) > 1 << 30 {
        return Err("backup-invalid: file over 1 GB".into());
    }
    let data: Value = serde_json::from_slice(&std::fs::read(&file).map_err(|e| e.to_string())?).map_err(|e| format!("backup-invalid: {e}"))?;
    restore_data(&st, &data).map(Some)
}

fn today() -> String {
    // yyyy-mm-dd from the Unix day (civil-from-days).
    let z = (crate::util::now_ms() / 86_400_000) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[tauri::command]
pub fn personas_list(st: S) -> Vec<Value> {
    personas::list(&st.dir)
}
#[tauri::command]
pub fn persona_save(st: S, persona: Value) -> Result<Value, String> {
    personas::save(&st.dir, &persona)
}
#[tauri::command]
pub fn persona_delete(st: S, id: String) -> Result<(), String> {
    personas::remove(&st.dir, &id)
}

#[cfg(test)]
mod tests {
    #[test]
    fn date_format() {
        let d = super::today();
        assert_eq!((d.len(), &d[4..5], &d[7..8]), (10, "-", "-"));
        assert!(d.starts_with("20"));
    }
}
