//! Commands for chat management: search, pin / folder, backup and restore (the Electron app's
//! file format, with the settings and personas it carries), personas.

use crate::{chats, personas, App};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, State};

type S<'a> = State<'a, Arc<App>>;

/// Settings a backup carries: (Electron name, our name). No keys, ports or folders.
const BACKUP_SETTINGS: [(&str, &str); 20] = [
    ("memory", "memory"), ("memoryEnabled", "memory_enabled"), ("systemPrompt", "system_prompt"), ("language", "lang"), ("theme", "theme"),
    ("temperature", "temperature"), ("webSearch", "web_search"), ("kbInChat", "kb_in_chat"), ("contextSize", "context_size"), ("kvCache", "kv_cache"),
    ("quickEnabled", "quick_enabled"), ("quickKey", "quick_key"), ("tasks", "tasks"), ("agentMode", "agent_mode"), ("mcpServers", "mcp_servers"),
    ("memoryAuto", "memory_auto"), ("shareDeviceInfo", "share_device_info"), ("quickScreenKey", "quick_screen_key"), ("brainFolders", "brain_folders"), ("autoUpdateCheck", "auto_update_check"),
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
    if data["settings"].is_object() {
        let mut s = st.settings.lock().unwrap();
        s.apply(&settings_patch(&data["settings"]));
        s.save(&st.settings_file());
    }
    for p in data["personas"].as_array().into_iter().flatten().take(200) {
        let _ = personas::save(&st.dir, p);
    }
    Ok(r)
}

/// A backup's settings (Electron names) as a patch of ours; anything else in it is ignored.
fn settings_patch(saved: &Value) -> Value {
    let o = saved.as_object().cloned().unwrap_or_default();
    Value::Object(BACKUP_SETTINGS.iter().filter_map(|(e, ours)| o.get(*e).map(|v| (ours.to_string(), v.clone()))).collect())
}

pub(crate) async fn pick_file(app: &AppHandle, save: bool, name: String) -> Option<PathBuf> {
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
pub(crate) fn test_path(path: Option<String>) -> Result<Option<PathBuf>, String> {
    match path {
        Some(_) if std::env::var_os("NAKHLA_AI_OFFSCREEN").is_none() => Err("test only".into()),
        p => Ok(p.map(PathBuf::from)),
    }
}

#[tauri::command(async)]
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

pub(crate) fn today() -> String {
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
    fn backup_carries_every_listed_setting() {
        use crate::settings::Settings;
        let ours = serde_json::to_value(Settings::default()).unwrap();
        for (_, k) in super::BACKUP_SETTINGS {
            assert!(ours.get(k).is_some(), "{k} is not a setting");
        }
        let saved = serde_json::json!({"memoryAuto": false, "shareDeviceInfo": true, "quickScreenKey": "Ctrl+Alt+P", "brainFolders": ["D:\\\\Docs"], "autoUpdateCheck": false, "apiKey": "bz-no", "api_port": 1});
        let mut s = Settings::default();
        s.apply(&super::settings_patch(&saved));
        assert_eq!((s.memory_auto, s.share_device_info, s.quick_screen_key.as_str(), s.brain_folders.clone(), s.auto_update_check), (false, true, "Ctrl+Alt+P", vec!["D:\\\\Docs".to_string()], false));
        assert_eq!((s.api_key.as_str(), s.api_port), ("", 18080), "keys and ports never come from a backup");
    }
    #[test]
    fn date_format() {
        let d = super::today();
        assert_eq!((d.len(), &d[4..5], &d[7..8]), (10, "-", "-"));
        assert!(d.starts_with("20"));
    }
}
