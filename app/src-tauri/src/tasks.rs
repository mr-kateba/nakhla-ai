//! Scheduled tasks (Tools page), ported from the Electron app's tasks.js: a prompt that runs at a
//! set time on chosen days while the app is open. The answer is saved as a chat in the "المهام"
//! folder and announced to the page (`tasks-done`), which shows it.

use crate::App;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};

/// Local wall-clock now: (ms since 1970 UTC, ms since local midnight, weekday 0 = Sunday).
pub fn local_now() -> (i64, i64, u32) {
    let now = crate::util::now_ms() as i64;
    #[cfg(windows)]
    unsafe {
        let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        let since = ((t.wHour as i64 * 60 + t.wMinute as i64) * 60 + t.wSecond as i64) * 1000 + t.wMilliseconds as i64;
        (now, since, t.wDayOfWeek as u32)
    }
    #[cfg(not(windows))]
    {
        let since = now.rem_euclid(86_400_000);
        (now, since, ((now.div_euclid(86_400_000) + 4) % 7) as u32)
    }
}

fn hm(time: &str) -> Option<(i64, i64)> {
    let (h, m) = time.split_once(':')?;
    let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some((h, m))
}

/// Runs once a day, any time in the two hours after its time (the PC may have slept that minute).
pub fn due(task: &Value, now: i64, since_midnight: i64, weekday: u32) -> bool {
    if task["enabled"] != true || !task["days"].as_array().is_some_and(|d| d.iter().any(|x| x.as_u64() == Some(weekday as u64))) {
        return false;
    }
    let Some((h, m)) = hm(task["time"].as_str().unwrap_or("")) else { return false };
    let at = now - since_midnight + (h * 60 + m) * 60_000;
    let ran = task["lastRun"].as_i64().or_else(|| task["lastRun"].as_f64().map(|f| f as i64)).is_some_and(|l| l >= at);
    now >= at && now - at < 2 * 3600 * 1000 && !ran
}

fn running() -> &'static Mutex<HashSet<String>> {
    static R: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

const DAYS_AR: [&str; 7] = ["الأحد", "الاثنين", "الثلاثاء", "الأربعاء", "الخميس", "الجمعة", "السبت"];
const DAYS_EN: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

pub fn today_text(lang: &str) -> (String, String) {
    let (now, since, wd) = local_now();
    let (y, m, d) = crate::agent::civil((now - since + 12 * 3600 * 1000).div_euclid(86_400_000));
    let date = format!("{y}-{m:02}-{d:02}");
    let line = if lang == "en" { format!("Today is {}, {date}.", DAYS_EN[wd as usize % 7]) } else { format!("اليوم {}، {date}.", DAYS_AR[wd as usize % 7]) };
    (line, date)
}

fn mark_run(st: &App, id: &str) {
    let mut s = st.settings.lock().unwrap();
    let tasks: Vec<Value> = s.tasks.iter().map(|t| if t["id"] == json!(id) { let mut t = t.clone(); t["lastRun"] = json!(crate::util::now_ms()); t } else { t.clone() }).collect();
    s.apply(&json!({"tasks": tasks}));
    s.save(&st.dir.join("settings.json"));
}

/// Web results for the prompt, as instructions with numbered sources (like the chat's globe).
fn web_context(prompt: &str, lang: &str) -> (String, Vec<Value>) {
    let Ok(r) = crate::web::search(prompt) else { return (String::new(), vec![]) };
    let top: Vec<Value> = r["results"].as_array().cloned().unwrap_or_default().into_iter().take(4).collect();
    let blocks: Vec<String> = top.iter().enumerate().map(|(i, x)| {
        let body = if i < 2 { crate::web::open_page(x["url"].as_str().unwrap_or("")).ok().and_then(|p| p["text"].as_str().map(|t| t.chars().take(2500).collect::<String>())) } else { None };
        format!("[{}] {} — {}\n{}", i + 1, x["title"].as_str().unwrap_or(""), x["url"].as_str().unwrap_or(""), body.unwrap_or_else(|| x["snippet"].as_str().unwrap_or("").to_string()))
    }).collect();
    if blocks.is_empty() {
        return (String::new(), vec![]);
    }
    let head = if lang == "en" { "Web search results that may help. Cite the source number like [1]." } else { "نتائج بحث من الإنترنت قد تفيد. اذكر رقم المصدر مثل [1]." };
    (format!("{head}\n\n{}", blocks.join("\n\n")), top.iter().map(|x| json!({"title": x["title"], "url": x["url"]})).collect())
}

/// Runs one task now: the answer becomes a chat in the tasks folder.
pub fn run(st: &App, app: Option<&AppHandle>, id: &str) -> Result<Value, String> {
    let s = st.settings();
    let task = s.tasks.iter().find(|t| t["id"] == json!(id)).cloned().ok_or("task-missing")?;
    let conn = st.engines.connection().ok_or("engine-not-ready")?;
    if !running().lock().unwrap().insert(id.to_string()) {
        return Err("task-busy".into());
    }
    let r = (|| {
        let prompt = task["prompt"].as_str().unwrap_or("").to_string();
        let (today, date) = today_text(&s.lang);
        let mut system = format!("{}\n\n{today}", s.system_prompt);
        let memory: Vec<String> = if s.memory_enabled { s.memory.iter().filter_map(|m| m["text"].as_str().map(|t| format!("- {t}"))).collect() } else { vec![] };
        if !memory.is_empty() {
            system += &format!("\n\n{}\n{}", if s.lang == "en" { "What you know about the user:" } else { "معلومات عن المستخدم:" }, memory.join("\n"));
        }
        let mut sources = vec![];
        if task["web"] == true {
            let (ctx, src) = web_context(&prompt, &s.lang);
            if !ctx.is_empty() {
                system += &format!("\n\n{ctx}");
                sources = src;
            }
        }
        let entry = crate::models::catalog().into_iter().find(|m| m.id == conn.model_id);
        let sampling = entry.as_ref().map(|m| m.sampling.clone()).unwrap_or(Value::Null);
        let thinking = (conn.engine == "llamacpp" || conn.engine == "koboldcpp").then_some(false);
        let req = crate::chat::Request { base: &conn.base, key: conn.key.as_deref(), model: &conn.model, messages: vec![json!({"role": "system", "content": system}), json!({"role": "user", "content": prompt})], temperature: s.temperature, sampling, thinking };
        let mut content = String::new();
        let stats = crate::chat::stream(req, &AtomicBool::new(false), |d| content.push_str(&d.content))?;
        let content = content.trim().to_string();
        if content.is_empty() {
            return Err("task-empty".to_string());
        }
        let chat_id = format!("task-{}", crate::util::random_hex(12));
        let title = format!("{} · {date}", task["title"].as_str().unwrap_or(""));
        let dir = st.dir.join("chats");
        let mut chat = crate::chats::save(&dir, &json!({"id": chat_id, "title": title, "messages": [
            {"role": "user", "content": prompt},
            {"role": "assistant", "content": content, "sources": sources, "model": conn.model, "timings": {"predicted_per_second": stats.tps, "predicted_n": stats.tokens}},
        ]}))?;
        chat["folder"] = json!(if s.lang == "en" { "Tasks" } else { "المهام" });
        crate::util::write_json(&dir.join(format!("{chat_id}.json")), &chat).map_err(|e| e.to_string())?;
        Ok(json!({"chatId": chat_id, "title": task["title"]}))
    })();
    running().lock().unwrap().remove(id);
    mark_run(st, id);
    if let (Ok(v), Some(a)) = (&r, app) {
        let _ = a.emit("tasks-done", v.clone());
    }
    r
}

/// Checks the tasks every 30 seconds while the app runs.
pub fn start_scheduler(st: Arc<App>, app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(30));
        let (now, since, wd) = local_now();
        let due_ids: Vec<String> = st.settings().tasks.iter().filter(|t| due(t, now, since, wd)).filter_map(|t| t["id"].as_str().map(String::from)).collect();
        if due_ids.is_empty() || st.engines.connection().is_none() {
            continue;
        }
        for id in due_ids {
            let (st2, app2) = (st.clone(), app.clone());
            std::thread::spawn(move || {
                let _ = run(&st2, Some(&app2), &id);
            });
        }
    });
}

type S<'a> = State<'a, Arc<App>>;

#[tauri::command]
pub async fn tasks_run(app: AppHandle, st: S<'_>, id: String) -> Result<Value, String> {
    let a = st.inner().clone();
    tauri::async_runtime::spawn_blocking(move || run(&a, Some(&app), &id)).await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn due_once_a_day_in_its_window() {
        let midnight = 1_800_000_000_000i64;
        let t = json!({"id": "a", "enabled": true, "days": [1, 3], "time": "08:30"});
        let at = midnight + (8 * 60 + 30) * 60_000;
        let since = |now: i64| now - midnight;
        assert!(!due(&t, at - 60_000, since(at - 60_000), 1), "before its time");
        assert!(due(&t, at, since(at), 1));
        assert!(due(&t, at + 90 * 60_000, since(at + 90 * 60_000), 1), "PC was asleep at 08:30");
        assert!(!due(&t, at + 3 * 3600_000, since(at + 3 * 3600_000), 1), "too late today");
        assert!(!due(&t, at, since(at), 2), "not on Tuesday");
        let mut ran = t.clone();
        ran["lastRun"] = json!(at + 1000);
        assert!(!due(&ran, at + 60_000, since(at + 60_000), 1), "already ran today");
        ran["lastRun"] = json!(at - 86_400_000);
        assert!(due(&ran, at + 60_000, since(at + 60_000), 1), "ran yesterday");
        let mut off = t.clone();
        off["enabled"] = json!(false);
        assert!(!due(&off, at, since(at), 1));
        assert!(!due(&json!({"enabled": true, "days": [1], "time": "25:00"}), at, since(at), 1));
    }

    #[test]
    fn today_line_has_a_date() {
        let (ar, date) = today_text("ar");
        assert!(ar.starts_with("اليوم") && ar.contains(&date) && date.len() == 10);
        assert!(today_text("en").0.starts_with("Today is"));
    }
}
