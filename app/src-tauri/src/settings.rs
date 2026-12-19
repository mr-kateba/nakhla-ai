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
    pub memory: Vec<Value>,     // facts kept from the Electron app ([{id, text}]), used in a later phase
}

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
    }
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
