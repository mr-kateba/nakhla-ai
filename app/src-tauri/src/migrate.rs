//! First-run import from the Electron app (%APPDATA%\Nakhla AI, or %APPDATA%\Blazma AI for
//! users from 1.0). Read only: nothing in the old folder is changed or removed.
//!   settings  -> mapped to the new settings (language, instructions, context, engine, model)
//!   chats/    -> copied (same file format), existing ids are kept
//!   models/   -> not copied (GBs): the folder is added to `model_dirs` and scanned in place
//!   personas.json, knowledge/ -> copied to <data>/imported/ for the phase that ports them
//! A marker (migration.json) makes it run once.

use crate::settings::{default_prompt, Settings};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub fn find_source() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("NAKHLA_AI_MIGRATE_FROM") {
        let p = PathBuf::from(p);
        return p.join("settings.json").exists().then_some(p);
    }
    let roaming = PathBuf::from(std::env::var_os("APPDATA")?);
    ["Nakhla AI", "Blazma AI"].iter().map(|n| roaming.join(n)).find(|p| p.join("settings.json").exists())
}

pub fn done(data: &Path) -> bool {
    data.join("migration.json").exists()
}

/// Maps the Electron settings onto ours.
pub fn map_settings(old: &Value, s: &mut Settings, from: &Path) {
    let mut patch = json!({});
    if let Some(l) = old["language"].as_str() {
        patch["lang"] = json!(l);
    }
    for (a, b) in [("contextSize", "context_size"), ("gpuLayers", "gpu_layers"), ("kvCache", "kv_cache"), ("temperature", "temperature"), ("memory", "memory"),
        ("memoryEnabled", "memory_enabled"), ("webSearch", "web_search"), ("kbInChat", "kb_in_chat"), ("idleUnloadMin", "idle_unload_min"), ("theme", "theme"),
        ("voiceLang", "voice_lang"), ("voiceModel", "voice_model"), ("quickEnabled", "quick_enabled"), ("agentMode", "agent_mode"), ("mcpServers", "mcp_servers"), ("tasks", "tasks"),
        ("memoryAuto", "memory_auto"), ("shareDeviceInfo", "share_device_info"), ("quickScreenKey", "quick_screen_key"), ("brainFolders", "brain_folders"), ("autoUpdateCheck", "auto_update_check")] {
        if !old[a].is_null() || a == "temperature" {
            patch[b] = old[a].clone();
        }
    }
    if let Some(e) = old["ttsEngine"].as_str() {
        patch["tts_engine"] = json!(if e == "blazma" { "nakhla" } else { e });
    }
    if old["speculative"].as_str().is_some_and(|v| v != "off") {
        patch["speculative"] = json!("ngram"); // the draft-model mode is not ported; ngram needs no extra model
    }
    let lang = old["language"].as_str().unwrap_or("ar");
    if let Some(p) = old["systemPrompt"].as_str().filter(|p| *p != default_prompt(lang)) {
        patch["system_prompt"] = json!(p);
    }
    match old["engineKind"].as_str() {
        Some("magnitude") => patch["engine"] = json!("magnitude"),
        Some("ollama") => patch["engine"] = json!("ollama"),
        Some("lmstudio") => patch["engine"] = json!("lmstudio"),
        _ => patch["engine"] = json!("llamacpp"),
    }
    let model = old["activeModelId"].as_str().filter(|m| !m.starts_with("ext:")).or(old["lastBuiltinModelId"].as_str()).unwrap_or("");
    if crate::models::catalog().iter().any(|m| m.id == model) {
        patch["model"] = json!(model);
        if old["engineKind"] == "magnitude" {
            patch["engine"] = json!("llamacpp"); // Magnitude's own models are not carried over yet
        }
    }
    s.apply(&patch);
    let models = old["modelsDir"].as_str().filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| from.join("models"));
    if models.exists() {
        let m = models.to_string_lossy().into_owned();
        if !s.model_dirs.contains(&m) {
            s.model_dirs.push(m);
        }
    }
}

fn link_dir(from: &Path, to: &Path) -> usize {
    let mut n = 0;
    let Ok(rd) = std::fs::read_dir(from) else { return 0 };
    let _ = std::fs::create_dir_all(to);
    for e in rd.flatten() {
        let p = e.path();
        let dest = to.join(e.file_name());
        if p.is_dir() {
            n += link_dir(&p, &dest);
        } else if dest.exists() || std::fs::hard_link(&p, &dest).is_ok() || std::fs::copy(&p, &dest).is_ok() {
            n += 1;
        }
    }
    n
}

fn copy_dir(from: &Path, to: &Path) -> usize {
    let mut n = 0;
    let Ok(rd) = std::fs::read_dir(from) else { return 0 };
    let _ = std::fs::create_dir_all(to);
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            n += copy_dir(&p, &to.join(e.file_name()));
        } else if std::fs::copy(&p, to.join(e.file_name())).is_ok() {
            n += 1;
        }
    }
    n
}

/// Runs the import. Returns a summary (also written to migration.json).
pub fn run(from: &Path, data: &Path, s: &mut Settings) -> Value {
    let old: Value = crate::util::read_json(&from.join("settings.json"));
    map_settings(&old, s, from);
    // Chats: same format; a file whose id is already here is left alone.
    let chats_to = data.join("chats");
    let _ = std::fs::create_dir_all(&chats_to);
    let mut chats = 0;
    for e in std::fs::read_dir(from.join("chats")).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".json") else { continue };
        if !crate::chats::valid_id(id) || chats_to.join(&name).exists() {
            continue;
        }
        let ok = std::fs::read(e.path()).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).is_some_and(|c| c["id"] == id);
        if ok && std::fs::copy(e.path(), chats_to.join(&name)).is_ok() {
            chats += 1;
        }
    }
    let imported = data.join("imported");
    let mut extra = 0;
    if from.join("personas.json").exists() {
        let _ = std::fs::create_dir_all(&imported);
        extra += std::fs::copy(from.join("personas.json"), imported.join("personas.json")).is_ok() as usize;
    }
    // The knowledge library index has the same format: used in place of an empty one.
    if !data.join("knowledge").join("index.json").exists() {
        extra += copy_dir(&from.join("knowledge"), &data.join("knowledge"));
    }
    // Magnitude's downloaded models: hard links into the new Magnitude home (same drive: no
    // extra space, the old files are not changed), copies across drives.
    let mag_from = from.join("magnitude").join("home").join(".magnitude");
    let mag_to = data.join("engines").join("magnitude").join("home").join(".magnitude");
    let magnitude_files = link_dir(&mag_from.join("models").join("hub"), &mag_to.join("models").join("hub"));
    // Not its `state` folder: Magnitude refuses to start when anyone but itself created that one.
    let models = crate::models::scan(&s.model_dirs.iter().map(PathBuf::from).collect::<Vec<_>>(), &crate::models::catalog());
    let summary = json!({
        "from": from, "at": crate::util::now_ms(), "chats": chats, "models": models.len(),
        "model_ids": models.iter().filter_map(|m| m.catalog_id.clone()).collect::<Vec<_>>(),
        "other_files": extra, "magnitude_files": magnitude_files, "lang": s.lang, "engine": s.engine, "model": s.model,
    });
    let _ = crate::util::write_json(&data.join("migration.json"), &summary);
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imports_from_an_electron_folder() {
        let root = std::env::temp_dir().join(format!("nakhla-mig-{}", crate::util::now_ms()));
        let old = root.join("Blazma AI");
        let data = root.join("new");
        std::fs::create_dir_all(old.join("chats")).unwrap();
        std::fs::write(old.join("settings.json"), serde_json::to_vec(&json!({"language": "en", "contextSize": 65536, "kvCache": "q8_0", "engineKind": "auto", "activeModelId": "qwen3.5-0.8b", "systemPrompt": default_prompt("en"), "temperature": null, "apiKey": "secret"})).unwrap()).unwrap();
        std::fs::write(old.join("chats/06a50cbe-19ef.json"), serde_json::to_vec(&json!({"id": "06a50cbe-19ef", "title": "t", "updatedAt": 1, "messages": [{"role": "user", "content": "x"}]})).unwrap()).unwrap();
        std::fs::write(old.join("chats/broken.json"), b"{").unwrap();
        let snap = old.join("models/models--unsloth--Qwen3.5-0.8B-GGUF/snapshots/abc");
        std::fs::create_dir_all(&snap).unwrap();
        std::fs::write(snap.join("Qwen3.5-0.8B-Q4_K_M.gguf"), b"gguf").unwrap();
        std::fs::create_dir_all(old.join("knowledge")).unwrap();
        std::fs::write(old.join("knowledge/index.json"), b"{}").unwrap();
        let hub = old.join("magnitude/home/.magnitude/models/hub/models--org--m/blobs");
        std::fs::create_dir_all(&hub).unwrap();
        std::fs::write(hub.join("abc"), b"weights").unwrap();
        std::fs::create_dir_all(old.join("magnitude/home/.magnitude/state")).unwrap();
        std::fs::write(old.join("magnitude/home/.magnitude/state/models.json"), b"{}").unwrap();

        let mut s = Settings::default();
        let r = run(&old, &data, &mut s);
        assert_eq!(r["chats"], 1);
        assert_eq!(r["model_ids"], json!(["qwen3.5-0.8b"]));
        assert_eq!((s.lang.as_str(), s.context_size, s.model.as_str()), ("en", 65536, "qwen3.5-0.8b"));
        assert_eq!(s.system_prompt, default_prompt("en"));
        assert!(data.join("knowledge/index.json").exists());
        assert_eq!(r["magnitude_files"], 1);
        assert_eq!(std::fs::read(data.join("engines/magnitude/home/.magnitude/models/hub/models--org--m/blobs/abc")).unwrap(), b"weights");
        assert!(!data.join("engines/magnitude/home/.magnitude/state").exists(), "Magnitude must create its own state folder");
        assert!(done(&data));
        assert!(!serde_json::to_string(&s).unwrap().contains("secret"));
        // The old folder is untouched.
        assert!(old.join("chats/06a50cbe-19ef.json").exists() && snap.join("Qwen3.5-0.8B-Q4_K_M.gguf").exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
