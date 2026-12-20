//! Saved conversations: one JSON file per chat in <data>/chats, the same format as the
//! Electron app (id, title, updatedAt, messages, pinned, folder), so its files copy over as is.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const MAX_TITLE: usize = 80;
const MAX_FOLDER: usize = 40;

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

/// A folder name: one line, no control characters, at most 40 characters.
pub fn clean_folder(f: &str) -> String {
    let s: String = f.chars().map(|c| if (c as u32) < 0x20 || c as u32 == 0x7f { ' ' } else { c }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_FOLDER).collect()
}

fn clean_title(t: &str) -> String {
    t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_TITLE).collect()
}

fn persona_ok(p: &Value) -> Option<String> {
    p.as_str().filter(|p| (1..=64).contains(&p.len()) && p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')).map(String::from)
}

pub fn save(dir: &Path, chat: &Value) -> Result<Value, String> {
    let id = chat["id"].as_str().ok_or("no id")?;
    let p = file(dir, id)?;
    let existing: Value = crate::util::read_json(&p);
    let msgs: Vec<Value> = chat["messages"].as_array().map(|a| a.iter().take(2000).map(clean_message).collect()).unwrap_or_default();
    // A renamed chat keeps its name (the list renames it, the page may still hold the old one).
    let title = existing["title"].as_str().filter(|t| !t.is_empty()).map(String::from).unwrap_or_else(|| clean_title(chat["title"].as_str().unwrap_or("")));
    let now = crate::util::now_ms();
    let mut data = json!({"id": id, "title": title, "createdAt": existing["createdAt"].as_u64().unwrap_or(now), "updatedAt": now, "messages": msgs});
    if let Some(pid) = persona_ok(&chat["personaId"]) {
        data["personaId"] = json!(pid);
    }
    // Pin and folder are set from the list (set_meta) and kept when the chat is saved.
    if existing["pinned"] == true {
        data["pinned"] = json!(true);
    }
    let f = clean_folder(existing["folder"].as_str().unwrap_or(""));
    if !f.is_empty() {
        data["folder"] = json!(f);
    }
    crate::util::write_json(&p, &data).map_err(|e| e.to_string())?;
    Ok(data)
}

/// Pin / unpin, or move to a folder ("" = no folder). The date is kept, so the chat does not jump.
pub fn set_meta(dir: &Path, id: &str, pinned: Option<bool>, folder: Option<&str>) -> Result<Value, String> {
    let mut c = get(dir, id)?;
    let o = c.as_object_mut().ok_or("bad chat")?;
    match pinned {
        Some(true) => {
            o.insert("pinned".into(), json!(true));
        }
        Some(false) => {
            o.remove("pinned");
        }
        None => {}
    }
    if let Some(f) = folder {
        let f = clean_folder(f);
        if f.is_empty() {
            o.remove("folder");
        } else {
            o.insert("folder".into(), json!(f));
        }
    }
    crate::util::write_json(&file(dir, id)?, &c).map_err(|e| e.to_string())?;
    Ok(json!({"id": id, "pinned": c["pinned"] == true, "folder": c["folder"].as_str().unwrap_or("")}))
}

/// Every chat in one file (the Electron app's backup format).
pub fn export_all(dir: &Path) -> Value {
    let chats: Vec<Value> = list(dir).iter().filter_map(|m| get(dir, m["id"].as_str()?).ok()).collect();
    json!({"app": "Nakhla AI", "kind": "chats-backup", "version": 1, "exportedAt": crate::util::now_ms(), "chats": chats})
}

/// Chats from a backup. Each one is cleaned like a saved chat; one already here is replaced only by a newer copy.
pub fn import_all(dir: &Path, data: &Value) -> Result<Value, String> {
    let list = data["chats"].as_array().filter(|_| data["kind"] == "chats-backup").ok_or("not a chats backup")?;
    let (mut added, mut updated, mut skipped) = (0, 0, 0);
    for c in list.iter().take(20000) {
        let (Some(id), Some(msgs)) = (c["id"].as_str().filter(|i| valid_id(i)), c["messages"].as_array()) else {
            skipped += 1;
            continue;
        };
        let existing = get(dir, id).ok();
        let updated_at = c["updatedAt"].as_u64().filter(|v| *v > 0).unwrap_or_else(crate::util::now_ms);
        if existing.as_ref().is_some_and(|e| e["updatedAt"].as_u64().unwrap_or(0) >= updated_at) {
            skipped += 1;
            continue;
        }
        let mut out = json!({
            "id": id,
            "title": clean_title(c["title"].as_str().unwrap_or("")),
            "createdAt": c["createdAt"].as_u64().unwrap_or(updated_at),
            "updatedAt": updated_at,
            "messages": msgs.iter().take(5000).map(clean_message).collect::<Vec<_>>(),
        });
        if let Some(pid) = persona_ok(&c["personaId"]) {
            out["personaId"] = json!(pid);
        }
        if c["pinned"] == true {
            out["pinned"] = json!(true);
        }
        let f = clean_folder(c["folder"].as_str().unwrap_or(""));
        if !f.is_empty() {
            out["folder"] = json!(f);
        }
        crate::util::write_json(&file(dir, id)?, &out).map_err(|e| e.to_string())?;
        if existing.is_some() {
            updated += 1;
        } else {
            added += 1;
        }
    }
    Ok(json!({"added": added, "updated": updated, "skipped": skipped}))
}

const fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x064B..=0x065F | 0x0670 | 0x0640)
}

/// Arabic-aware folding, one char for one char: one alef, yeh and teh marbuta, Arabic-Indic
/// digits as 0-9, lower case. Diacritics and tatweel are dropped before (see `strip`).
fn fold_char(c: char) -> char {
    match c {
        '\u{0622}' | '\u{0623}' | '\u{0625}' | '\u{0671}' => '\u{0627}',
        '\u{0649}' => '\u{064A}',
        '\u{0629}' => '\u{0647}',
        '\u{0660}'..='\u{0669}' => char::from(b'0' + (c as u32 - 0x0660) as u8),
        _ => c.to_lowercase().next().unwrap_or(c),
    }
}

fn strip(t: &str) -> Vec<char> {
    t.chars().filter(|c| !is_mark(*c)).collect()
}

fn fold(t: &str) -> String {
    strip(t).into_iter().map(fold_char).collect()
}

/// Every word of the query must be in the chat (title or messages). Best first (most hits),
/// with a snippet around the first hit and the index of that message.
pub fn search(dir: &Path, query: &str) -> Vec<Value> {
    // "ال" is dropped so الأطفال also finds للأطفال and أطفال.
    let words: Vec<String> = fold(query)
        .split_whitespace()
        .take(8)
        .map(|w| if w.chars().count() > 4 && w.starts_with("\u{0627}\u{0644}") { w.chars().skip(2).collect() } else { w.to_string() })
        .collect();
    if words.is_empty() {
        return list(dir);
    }
    let mut out = vec![];
    for meta in list(dir) {
        let Ok(chat) = get(dir, meta["id"].as_str().unwrap_or("")) else { continue };
        let empty = vec![];
        let msgs = chat["messages"].as_array().unwrap_or(&empty);
        let texts: Vec<String> = msgs.iter().map(|m| fold(m["content"].as_str().unwrap_or(""))).collect();
        let all = format!("{}\n{}", fold(chat["title"].as_str().unwrap_or("")), texts.join("\n"));
        if !words.iter().all(|w| all.contains(w.as_str())) {
            continue;
        }
        let hits: usize = words.iter().map(|w| all.matches(w.as_str()).count()).sum();
        let (mut best, mut idx) = (0, -1i64);
        for (k, t) in texts.iter().enumerate() {
            let n = words.iter().filter(|w| t.contains(w.as_str())).count();
            if n > best {
                best = n;
                idx = k as i64;
            }
        }
        let mut snippet = String::new();
        if idx >= 0 {
            let plain = strip(msgs[idx as usize]["content"].as_str().unwrap_or(""));
            let folded: Vec<char> = plain.iter().map(|c| fold_char(*c)).collect();
            let w: Vec<char> = words.iter().find(|w| texts[idx as usize].contains(w.as_str())).unwrap().chars().collect();
            let i = folded.windows(w.len().max(1)).position(|x| x == w.as_slice()).unwrap_or(0);
            let piece: String = plain[i.saturating_sub(30)..(i + w.len() + 60).min(plain.len())].iter().collect();
            snippet = format!("{}{}", if i > 30 { "…" } else { "" }, piece.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        let mut m = meta.clone();
        m["snippet"] = json!(snippet);
        m["messageIndex"] = json!(idx);
        m["hits"] = json!(hits);
        out.push(m);
    }
    out.sort_by(|a, b| b["hits"].as_u64().cmp(&a["hits"].as_u64()));
    out
}

pub fn remove(dir: &Path, id: &str) -> Result<(), String> {
    let _ = std::fs::remove_file(file(dir, id)?);
    Ok(())
}

pub fn rename(dir: &Path, id: &str, title: &str) -> Result<(), String> {
    let mut c = get(dir, id)?;
    let t = clean_title(title);
    if !t.is_empty() {
        c["title"] = json!(t);
    }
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

    #[test]
    fn meta_search_backup() {
        let d = std::env::temp_dir().join(format!("nakhla-chats2-{}", crate::util::now_ms()));
        save(&d, &json!({"id": "aaaaaaaa-1", "title": "first", "personaId": "teacher", "messages": [{"role": "user", "content": "كيف أعلّم الأطفال القراءة؟"}, {"role": "assistant", "content": "ابدأ بالحروف"}]})).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        save(&d, &json!({"id": "bbbbbbbb-2", "title": "second", "personaId": "../x", "messages": [{"role": "user", "content": "Rust lifetimes"}]})).unwrap();
        assert_eq!(list(&d)[0]["id"], "bbbbbbbb-2");
        let c = get(&d, "aaaaaaaa-1").unwrap();
        assert_eq!(c["personaId"], "teacher");
        assert!(c["createdAt"].as_u64().is_some());
        assert!(get(&d, "bbbbbbbb-2").unwrap().get("personaId").is_none());
        // pin keeps the date and goes first; folder is cleaned; save keeps both
        let before = get(&d, "aaaaaaaa-1").unwrap()["updatedAt"].clone();
        set_meta(&d, "aaaaaaaa-1", Some(true), Some("  دراسة\n  ")).unwrap();
        let c = get(&d, "aaaaaaaa-1").unwrap();
        assert_eq!((c["updatedAt"].clone(), c["folder"].as_str().unwrap()), (before, "دراسة"));
        assert_eq!(list(&d)[0]["id"], "aaaaaaaa-1");
        save(&d, &c).unwrap();
        assert_eq!(list(&d)[0]["folder"], "دراسة");
        set_meta(&d, "aaaaaaaa-1", Some(false), Some("")).unwrap();
        let c = get(&d, "aaaaaaaa-1").unwrap();
        assert!(c.get("pinned").is_none() && c.get("folder").is_none());
        // rename sticks over a later save with the old title
        rename(&d, "aaaaaaaa-1", "  new   name ").unwrap();
        save(&d, &json!({"id": "aaaaaaaa-1", "title": "first", "messages": c["messages"]})).unwrap();
        assert_eq!(get(&d, "aaaaaaaa-1").unwrap()["title"], "new name");
        // Arabic-aware search: hamza, teh marbuta, diacritics, "ال"
        let r = search(&d, "اطفال");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0]["messageIndex"], 0);
        assert!(r[0]["snippet"].as_str().unwrap().contains("الأطفال"));
        assert_eq!(search(&d, "الأطفال القراءه").len(), 1);
        assert_eq!(search(&d, "RUST").len(), 1);
        assert!(search(&d, "rust أطفال").is_empty());
        assert_eq!(search(&d, "  ").len(), 2);
        // backup round trip in the Electron format
        let b = export_all(&d);
        assert_eq!((b["kind"].as_str(), b["chats"].as_array().unwrap().len()), (Some("chats-backup"), 2));
        let d2 = d.join("other");
        let r = import_all(&d2, &b).unwrap();
        assert_eq!((r["added"].as_u64(), r["skipped"].as_u64()), (Some(2), Some(0)));
        assert_eq!(import_all(&d2, &b).unwrap()["skipped"], 2);
        let mut newer = b.clone();
        newer["chats"][0]["updatedAt"] = json!(u64::MAX / 2);
        newer["chats"].as_array_mut().unwrap().push(json!({"id": "../bad", "messages": []}));
        let r = import_all(&d2, &newer).unwrap();
        assert_eq!((r["updated"].as_u64(), r["skipped"].as_u64()), (Some(1), Some(2)));
        assert!(import_all(&d2, &json!({"kind": "x"})).is_err());
        let _ = std::fs::remove_dir_all(d);
    }
}
