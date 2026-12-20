//! Custom personas made by the user (name, emoji, instructions sent as the system prompt), in
//! <data>/personas.json, the same format as the Electron app. The built-in ones live in the UI.
//! Before the first save the file copied over by the migration (imported/personas.json) is read.

use serde_json::{json, Value};
use std::path::Path;

const MAX: usize = 50;

pub fn list(data: &Path) -> Vec<Value> {
    let own = data.join("personas.json");
    let p = if own.exists() { own } else { data.join("imported").join("personas.json") };
    let v: Value = crate::util::read_json(&p);
    v.as_array().map(|a| a.iter().filter(|p| p["id"].is_string() && p["name"].is_string() && p["prompt"].is_string()).cloned().collect()).unwrap_or_default()
}

fn custom_id(id: &str) -> bool {
    id.len() == 19 && id.starts_with("custom-") && id[7..].chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

pub fn save(data: &Path, p: &Value) -> Result<Value, String> {
    let name: String = p["name"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect();
    let prompt: String = p["prompt"].as_str().unwrap_or("").trim().chars().take(8000).collect();
    if name.is_empty() || prompt.is_empty() {
        return Err("persona-invalid".into());
    }
    let icon: String = p["icon"].as_str().unwrap_or("").trim().chars().take(2).collect();
    let icon = if icon.is_empty() { "🙂".to_string() } else { icon };
    let id = p["id"].as_str().filter(|i| custom_id(i)).map(String::from).unwrap_or_else(|| format!("custom-{}", crate::util::random_hex(12)));
    let mut next: Vec<Value> = list(data).into_iter().filter(|x| x["id"] != id.as_str()).collect();
    if next.len() >= MAX {
        return Err("persona-invalid".into());
    }
    let folders: Vec<Value> = p["folders"].as_array().map(|a| a.iter().filter(|f| f.as_str().is_some_and(|f| f.len() < 1000)).take(20).cloned().collect()).unwrap_or_default();
    let mut saved = json!({"id": id, "name": name, "icon": icon, "prompt": prompt});
    if !folders.is_empty() {
        if p["strict"] == true {
            saved["strict"] = json!(true);
        }
        saved["folders"] = json!(folders);
    }
    next.push(saved.clone());
    crate::util::write_json(&data.join("personas.json"), &next).map_err(|e| e.to_string())?;
    Ok(saved)
}

pub fn remove(data: &Path, id: &str) -> Result<(), String> {
    let next: Vec<Value> = list(data).into_iter().filter(|x| x["id"] != id).collect();
    crate::util::write_json(&data.join("personas.json"), &next).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn save_edit_remove_and_imported() {
        let d = std::env::temp_dir().join(format!("nakhla-personas-{}", crate::util::now_ms()));
        std::fs::create_dir_all(d.join("imported")).unwrap();
        std::fs::write(d.join("imported/personas.json"), r#"[{"id":"custom-0123456789ab","name":"Old","icon":"🧪","prompt":"p"}]"#).unwrap();
        assert_eq!(list(&d).len(), 1);
        assert!(save(&d, &json!({"name": " ", "prompt": "x"})).is_err());
        let p = save(&d, &json!({"id": "evil/../x", "name": "مدرب   رياضة", "prompt": " تمارين ", "icon": "🏋️‍♂️x", "strict": true})).unwrap();
        assert!(custom_id(p["id"].as_str().unwrap()));
        assert_eq!((p["name"].as_str(), p["prompt"].as_str()), (Some("مدرب رياضة"), Some("تمارين")));
        assert!(p.get("strict").is_none());
        assert_eq!(list(&d).len(), 2);
        let e = save(&d, &json!({"id": p["id"], "name": "B", "prompt": "q"})).unwrap();
        assert_eq!(e["id"], p["id"]);
        assert_eq!(list(&d).len(), 2);
        remove(&d, "custom-0123456789ab").unwrap();
        assert_eq!(list(&d).len(), 1);
        let _ = std::fs::remove_dir_all(d);
    }
}
