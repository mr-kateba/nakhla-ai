//! Settings: one JSON file, every field checked on load and on change.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

pub const DEFAULT_PROMPT_AR: &str = "أنت مساعد ذكي ومفيد. أجب باللغة العربية الفصحى بوضوح ودقة، إلا إذا طلب المستخدم لغة أخرى.";
pub const DEFAULT_PROMPT_EN: &str = "You are a helpful, knowledgeable assistant. Answer clearly and accurately, in the language the user writes in.";

pub const ENGINES: [&str; 5] = ["llamacpp", "magnitude", "koboldcpp", "ollama", "lmstudio"];

pub fn default_prompt(lang: &str) -> &'static str {
    if lang == "en" {
        DEFAULT_PROMPT_EN
    } else {
        DEFAULT_PROMPT_AR
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub lang: String,           // "ar" | "en"
    pub mode: String,           // "simple" | "advanced"
    pub onboarded: bool,        // the first-run steps were finished or skipped
    pub engine: String,         // one of ENGINES
    pub model: String,          // catalog id, "file:<path>" or the engine's own model name
    pub context_size: u32,      // 512..262144
    pub gpu_layers: i32,        // -1 = automatic
    pub kv_cache: String,       // f16 | q8_0 | q4_0
    pub temperature: Option<f32>,
    pub thinking: bool,         // think before answering (models that can)
    pub system_prompt: String,
    pub model_dirs: Vec<String>, // extra folders scanned for GGUF files (e.g. the Electron app's models)
    pub memory: Vec<Value>,     // facts about the user ([{id, text, auto?}]), same shape as the Electron app
    pub memory_enabled: bool,   // add the facts to every chat
    pub persona: String,        // the chosen persona id ("general" = none)
    pub speculative: String,    // "off" | "ngram"
    pub idle_unload_min: u32,   // 0, 5, 15, 30, 60
    pub api_enabled: bool,      // other programs on this computer may use the engine
    pub api_key: String,        // fixed key for them (48 hex)
    pub api_port: u16,
    pub theme: String,          // dark | light | system
    pub web_search: bool,       // the model may search the web
    pub kb_in_chat: bool,       // answer from the knowledge library
    pub voice_lang: String,     // ui | auto | ar | en
    pub tts_voice: String,      // "" = the Windows voice for the language
    pub voice_model: String,    // small | turbo (whisper model for voice input)
    pub tts_engine: String,     // auto | nakhla | windows (who reads replies aloud)
    pub quick_enabled: bool,
    pub quick_key: String,
    pub agent_mode: bool,
    pub agent_folder: String,   // the only folder agent mode may read and write
    pub mcp_servers: Vec<Value>, // [{id, name, command, args: [], enabled}]
    pub tasks: Vec<Value>,      // [{id, title, prompt, time: "HH:MM", days: [0-6], enabled, lastRun}]
    pub memory_auto: bool,      // learn lasting facts about the user from the chats
    pub share_device_info: bool, // add a hardware summary to the instructions
    pub quick_screen_key: String, // a picture of the screen for the quick assistant ("" = off)
    pub brain_enabled: bool,    // "عقل جهازك": the user's folders read and kept up to date
    pub brain_folders: Vec<String>,
    pub auto_update_check: bool, // look for a new version when the app starts
}

/// Keys copied as given when they have the right JSON type (bounded lists and strings).
const FREE_STRINGS: [(&str, usize); 4] = [("persona", 80), ("tts_voice", 200), ("agent_folder", 400), ("quick_key", 40)];

impl Default for Settings {
    fn default() -> Self {
        Settings {
            lang: "ar".into(),
            mode: "simple".into(),
            onboarded: false,
            engine: "llamacpp".into(),
            model: String::new(),
            context_size: 8192,
            gpu_layers: -1,
            kv_cache: "q8_0".into(),
            temperature: None,
            thinking: false,
            system_prompt: DEFAULT_PROMPT_AR.into(),
            model_dirs: vec![],
            memory: vec![],
            memory_enabled: true,
            persona: "general".into(),
            speculative: "off".into(),
            idle_unload_min: 0,
            api_enabled: false,
            api_key: String::new(),
            api_port: 18080,
            theme: "dark".into(),
            web_search: false,
            kb_in_chat: false,
            voice_lang: "ui".into(),
            tts_voice: String::new(),
            voice_model: "small".into(),
            tts_engine: "auto".into(),
            quick_enabled: false,
            quick_key: "Alt+Space".into(),
            agent_mode: false,
            agent_folder: String::new(),
            mcp_servers: vec![],
            tasks: vec![],
            memory_auto: true,
            share_device_info: false,
            quick_screen_key: "Alt+Shift+Space".into(),
            brain_enabled: false,
            brain_folders: vec![],
            auto_update_check: true,
        }
    }
}

impl Settings {
    pub fn load(p: &Path) -> Settings {
        let raw: Value = crate::util::read_json(p);
        let mut s = Settings::default();
        s.apply(&raw);
        s
    }

    pub fn save(&self, p: &Path) {
        let _ = crate::util::write_json(p, self);
    }

    /// Takes the valid keys of `patch`, ignores the rest. A new language brings its
    /// default instructions unless the user had edited them.
    pub fn apply(&mut self, patch: &Value) {
        let Some(o) = patch.as_object() else { return };
        let str_in = |k: &str, allowed: &[&str]| o.get(k).and_then(|v| v.as_str()).filter(|v| allowed.contains(v)).map(String::from);
        if let Some(v) = str_in("lang", &["ar", "en"]) {
            if v != self.lang && self.system_prompt == default_prompt(&self.lang) {
                self.system_prompt = default_prompt(&v).into();
            }
            self.lang = v;
        }
        if let Some(v) = str_in("mode", &["simple", "advanced"]) {
            self.mode = v;
        }
        if let Some(v) = o.get("thinking").and_then(|v| v.as_bool()) {
            self.thinking = v;
        }
        if let Some(v) = o.get("onboarded").and_then(|v| v.as_bool()) {
            self.onboarded = v;
        }
        if let Some(v) = str_in("engine", &ENGINES) {
            self.engine = v;
        }
        if let Some(v) = o.get("model").and_then(|v| v.as_str()).filter(|v| v.len() <= 600) {
            self.model = v.into();
        }
        if let Some(v) = o.get("context_size").and_then(|v| v.as_u64()).filter(|v| (512..=262_144).contains(v)) {
            self.context_size = v as u32;
        }
        if let Some(v) = o.get("gpu_layers").and_then(|v| v.as_i64()).filter(|v| (-1..=999).contains(v)) {
            self.gpu_layers = v as i32;
        }
        if let Some(v) = str_in("kv_cache", &["f16", "q8_0", "q4_0"]) {
            self.kv_cache = v;
        }
        if let Some(v) = o.get("temperature") {
            if v.is_null() {
                self.temperature = None;
            } else if let Some(t) = v.as_f64().filter(|t| (0.0..=2.0).contains(t)) {
                self.temperature = Some(t as f32);
            }
        }
        if let Some(v) = o.get("system_prompt").and_then(|v| v.as_str()).filter(|v| v.chars().count() <= 20_000) {
            self.system_prompt = v.into();
        }
        if let Some(v) = o.get("model_dirs").and_then(|v| v.as_array()) {
            self.model_dirs = v.iter().filter_map(|d| d.as_str()).filter(|d| d.len() <= 400).take(20).map(String::from).collect();
        }
        if let Some(v) = o.get("memory").and_then(|v| v.as_array()) {
            self.memory = v.iter().filter(|m| m["id"].is_string() && m["text"].as_str().is_some_and(|t| t.chars().count() <= 500)).take(200).cloned().collect();
        }
        let b = |k: &str| o.get(k).and_then(|v| v.as_bool());
        if let Some(v) = b("memory_enabled") { self.memory_enabled = v; }
        if let Some(v) = b("api_enabled") { self.api_enabled = v; }
        if let Some(v) = b("web_search") { self.web_search = v; }
        if let Some(v) = b("kb_in_chat") { self.kb_in_chat = v; }
        if let Some(v) = b("quick_enabled") { self.quick_enabled = v; }
        if let Some(v) = b("agent_mode") { self.agent_mode = v; }
        if let Some(v) = b("memory_auto") { self.memory_auto = v; }
        if let Some(v) = b("share_device_info") { self.share_device_info = v; }
        if let Some(v) = b("brain_enabled") { self.brain_enabled = v; }
        if let Some(v) = b("auto_update_check") { self.auto_update_check = v; }
        if let Some(v) = o.get("quick_screen_key").and_then(|v| v.as_str()).filter(|v| v.is_empty() || shortcut_ok(v)) { self.quick_screen_key = v.into(); }
        if let Some(v) = o.get("brain_folders").and_then(|v| v.as_array()).filter(|a| a.len() <= 20 && a.iter().all(|d| d.as_str().is_some_and(|d| !d.is_empty() && d.len() <= 400))) {
            self.brain_folders = v.iter().filter_map(|d| d.as_str()).map(String::from).collect();
        }
        if let Some(v) = str_in("speculative", &["off", "ngram"]) { self.speculative = v; }
        if let Some(v) = str_in("theme", &["dark", "light", "system"]) { self.theme = v; }
        if let Some(v) = str_in("voice_lang", &["ui", "auto", "ar", "en"]) { self.voice_lang = v; }
        if let Some(v) = str_in("voice_model", &["small", "turbo"]) { self.voice_model = v; }
        if let Some(v) = str_in("tts_engine", &["auto", "nakhla", "windows"]) { self.tts_engine = v; }
        if let Some(v) = o.get("idle_unload_min").and_then(|v| v.as_u64()).filter(|v| [0, 5, 15, 30, 60].contains(v)) { self.idle_unload_min = v as u32; }
        if let Some(v) = o.get("api_port").and_then(|v| v.as_u64()).filter(|v| (1024..=65535).contains(v)) { self.api_port = v as u16; }
        if let Some(v) = o.get("api_key").and_then(|v| v.as_str()).filter(|k| { let h = k.strip_prefix("bz-").unwrap_or(k); k.is_empty() || (h.len() == 48 && h.chars().all(|c| c.is_ascii_hexdigit())) }) { self.api_key = v.into(); }
        for (k, max) in FREE_STRINGS {
            if let Some(v) = o.get(k).and_then(|v| v.as_str()).filter(|v| v.chars().count() <= max) {
                match k {
                    "persona" => self.persona = v.into(),
                    "tts_voice" => self.tts_voice = v.into(),
                    "agent_folder" => self.agent_folder = v.into(),
                    _ => self.quick_key = v.into(),
                }
            }
        }
        if let Some(v) = o.get("mcp_servers").and_then(|v| v.as_array()) {
            self.mcp_servers = v.iter().filter(|s| s["id"].is_string() && s["name"].as_str().is_some_and(|n| n.len() <= 60) && s["command"].as_str().is_some_and(|c| !c.is_empty() && c.len() <= 500) && s["args"].as_array().is_some_and(|a| a.len() <= 40 && a.iter().all(|x| x.as_str().is_some_and(|x| x.len() <= 1000)))).take(20).cloned().collect();
        }
        if let Some(v) = o.get("tasks").and_then(|v| v.as_array()) {
            let time_ok = |t: &str| t.len() == 5 && t.as_bytes()[2] == b':' && t[..2].parse::<u32>().is_ok_and(|h| h < 24) && t[3..].parse::<u32>().is_ok_and(|m| m < 60);
            self.tasks = v.iter().filter(|t| t["id"].is_string() && t["title"].as_str().is_some_and(|s| s.chars().count() <= 80) && t["prompt"].as_str().is_some_and(|s| s.chars().count() <= 4000) && t["time"].as_str().is_some_and(time_ok) && t["days"].as_array().is_some_and(|d| d.iter().all(|x| x.as_u64().is_some_and(|x| x <= 6)))).take(30).cloned().collect();
        }
    }
}

/// "Ctrl+Shift+K", "Alt+Space", "F9": 1-3 modifiers + a letter, digit, Space or F1-F12 (the
/// Electron app's accelerator rule; a bare F-key is allowed).
pub fn shortcut_ok(v: &str) -> bool {
    let parts: Vec<&str> = v.split('+').collect();
    let (key, mods) = parts.split_last().unwrap_or((&"", &[]));
    let key_ok = (key.len() == 1 && key.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
        || *key == "Space"
        || key.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=12).contains(&n) && !key[1..].starts_with('0'));
    let mods_ok = mods.len() <= 3 && mods.iter().all(|m| ["Ctrl", "Alt", "Shift", "Super"].contains(m));
    key_ok && mods_ok && (!mods.is_empty() || key.starts_with('F') && key.len() > 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_are_arabic_simple() {
        let s = Settings::default();
        assert_eq!(s.lang, "ar");
        assert_eq!(s.mode, "simple");
        assert!(!s.onboarded);
    }

    #[test]
    fn rejects_bad_values() {
        let mut s = Settings::default();
        s.apply(&json!({"lang": "fr", "engine": "nope", "context_size": 10, "kv_cache": "x", "temperature": 9, "gpu_layers": -5}));
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn language_brings_its_prompt_unless_edited() {
        let mut s = Settings::default();
        s.apply(&json!({"lang": "en"}));
        assert_eq!(s.system_prompt, DEFAULT_PROMPT_EN);
        s.apply(&json!({"system_prompt": "mine"}));
        s.apply(&json!({"lang": "ar"}));
        assert_eq!(s.system_prompt, "mine");
    }

    #[test]
    fn newer_keys_checked() {
        let mut s = Settings::default();
        assert!(s.memory_auto && s.auto_update_check && !s.share_device_info && !s.brain_enabled);
        s.apply(&json!({"memory_auto": false, "share_device_info": true, "quick_screen_key": "Ctrl+Shift+S", "brain_folders": ["C:\\Users\\x\\Documents"], "auto_update_check": false}));
        assert_eq!((s.memory_auto, s.share_device_info, s.quick_screen_key.as_str(), s.brain_folders.len(), s.auto_update_check), (false, true, "Ctrl+Shift+S", 1, false));
        s.apply(&json!({"quick_screen_key": "Space", "brain_folders": [1, 2]}));
        assert_eq!((s.quick_screen_key.as_str(), s.brain_folders.len()), ("Ctrl+Shift+S", 1));
        s.apply(&json!({"quick_screen_key": ""}));
        assert_eq!(s.quick_screen_key, "");
        assert!(shortcut_ok("Alt+Shift+Space") && shortcut_ok("F9") && !shortcut_ok("Alt+F13") && !shortcut_ok("Hyper+K") && !shortcut_ok("A"));
    }

    #[test]
    fn load_survives_garbage_file() {
        let p = std::env::temp_dir().join(format!("nakhla-ai-settings-{}.json", crate::util::now_ms()));
        std::fs::write(&p, b"{not json").unwrap();
        assert_eq!(Settings::load(&p), Settings::default());
        std::fs::write(&p, br#"{"lang":"en","engine":"magnitude","temperature":null}"#).unwrap();
        let s = Settings::load(&p);
        assert_eq!((s.lang.as_str(), s.engine.as_str()), ("en", "magnitude"));
        let _ = std::fs::remove_file(p);
    }
}
