//! Saved conversations: one JSON file per chat in <data>/chats, the same format as the
//! Electron app (id, title, updatedAt, messages, pinned, folder), so its files copy over as is.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub fn valid_id(id: &str) -> bool {
    (8..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn file(dir: &Path, id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err("bad chat id".into());
    }
    Ok(dir.join(format!("{id}.json")))
}

/// Only the fields the chat page shows are kept.
pub fn clean_message(m: &Value) -> Value {
    let role = if m["role"] == "assistant" { "assistant" } else { "user" };
    let mut out = json!({ "role": role, "content": m["content"].as_str().unwrap_or("") });
    for k in ["reasoning", "model", "error"] {
        if let Some(s) = m[k].as_str().filter(|s| !s.is_empty()) {
            out[k] = json!(s);
        }
    }
    if m["timings"].is_object() {
        out["timings"] = json!({"predicted_per_second": m["timings"]["predicted_per_second"], "predicted_n": m["timings"]["predicted_n"]});
    }
    if m["stopped"] == true {
        out["stopped"] = json!(true);
    }
    // Kept as they came from the Electron app until their features are ported (pictures,
    // attached files, sources, tool steps, branches, comparisons).
    for k in ["images", "files", "sources", "steps", "journal", "changed", "alts", "altIndex", "compare", "command", "imagePrompt", "thinkStart", "thinkEnd"] {
        if !m[k].is_null() {
            out[k] = m[k].clone();
        }
    }
    out
}

pub fn list(dir: &Path) -> Vec<Value> {
    let mut out: Vec<Value> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
        .filter_map(|e| {
            let c: Value = serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok()?;
            let id = c["id"].as_str()?;
            valid_id(id).then(|| json!({"id": id, "title": c["title"], "updatedAt": c["updatedAt"], "pinned": c["pinned"] == true, "folder": c["folder"].as_str().unwrap_or("")}))
        })
        .collect();
    out.sort_by(|a, b| (b["pinned"] == true).cmp(&(a["pinned"] == true)).then(b["updatedAt"].as_u64().cmp(&a["updatedAt"].as_u64())));
    out
}

pub fn get(dir: &Path, id: &str) -> Result<Value, String> {
    let b = std::fs::read(file(dir, id)?).map_err(|_| "not found".to_string())?;
    serde_json::from_slice(&b).map_err(|e| e.to_string())
}

pub fn save(dir: &Path, chat: &Value) -> Result<Value, String> {
    let id = chat["id"].as_str().ok_or("no id")?;
    let p = file(dir, id)?;
    let existing: Value = crate::util::read_json(&p);
    let msgs: Vec<Value> = chat["messages"].as_array().map(|a| a.iter().take(2000).map(clean_message).collect()).unwrap_or_default();
    let title: String = chat["title"].as_str().unwrap_or("").replace(['\n', '\r'], " ").trim().chars().take(80).collect();
    let mut data = json!({"id": id, "title": title, "updatedAt": crate::util::now_ms(), "messages": msgs});
    if existing["pinned"] == true {
        data["pinned"] = json!(true);
    }
    if let Some(f) = existing["folder"].as_str().filter(|f| !f.is_empty()) {
        data["folder"] = json!(f);
    }
    crate::util::write_json(&p, &data).map_err(|e| e.to_string())?;
    Ok(data)
}

pub fn remove(dir: &Path, id: &str) -> Result<(), String> {
    let _ = std::fs::remove_file(file(dir, id)?);
    Ok(())
}

pub fn rename(dir: &Path, id: &str, title: &str) -> Result<(), String> {
    let mut c = get(dir, id)?;
    c["title"] = json!(title.trim().chars().take(80).collect::<String>());
    crate::util::write_json(&file(dir, id)?, &c).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_and_ids() {
        let d = std::env::temp_dir().join(format!("nakhla-chats-{}", crate::util::now_ms()));
        assert!(save(&d, &json!({"id": "../../evil", "messages": []})).is_err());
        let c = save(&d, &json!({"id": "abcdef12-3456", "title": "سلام\nعليكم", "messages": [{"role": "user", "content": "hi", "junk": 1}, {"role": "assistant", "content": "أهلاً", "timings": {"predicted_n": 3, "predicted_per_second": 9.5, "x": 1}}]})).unwrap();
        assert_eq!(c["title"], "سلام عليكم");
        assert!(c["messages"][0].get("junk").is_none());
        assert_eq!(list(&d).len(), 1);
        assert_eq!(get(&d, "abcdef12-3456").unwrap()["messages"][1]["content"], "أهلاً");
        rename(&d, "abcdef12-3456", "new").unwrap();
        assert_eq!(list(&d)[0]["title"], "new");
        remove(&d, "abcdef12-3456").unwrap();
        assert!(list(&d).is_empty());
        let _ = std::fs::remove_dir_all(d);
    }
}
