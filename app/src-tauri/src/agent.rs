//! "وضع الوكيل" (agent mode), ported from the Electron app's agent.js: the model works on the
//! user's files with tools. Reading runs at once; every change is first planned (nothing touched,
//! the chat shows it and asks), then run for real into a journal so the whole request can be
//! undone. Deleting goes to the Recycle Bin. Windows, Program Files, ProgramData, AppData and this
//! app's own folders are never touched, programs are not run (opening an executable type is
//! refused; open_app starts Start-menu shortcuts only). With `agent_folder` set, the agent only
//! sees that folder.

use crate::App;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};
use tauri::State;

const MAX_LIST: usize = 300;
const MAX_WALK: usize = 30000;
const MAX_ITEMS: usize = 1000;
const MAX_READ: usize = 20000;
const MAX_WRITE: usize = 500_000;

pub fn err(code: &str, detail: impl std::fmt::Display) -> String {
    format!("{code}: {detail}")
}

// ---------- places ----------

/// The usual user folders (Desktop, Documents…), with their Arabic and English names.
pub fn places() -> Vec<(&'static str, PathBuf)> {
    let all = [
        ("home", dirs::home_dir()),
        ("desktop", dirs::desktop_dir()),
        ("documents", dirs::document_dir()),
        ("downloads", dirs::download_dir()),
        ("pictures", dirs::picture_dir()),
        ("videos", dirs::video_dir()),
        ("music", dirs::audio_dir()),
    ];
    all.into_iter().filter_map(|(k, v)| v.map(|p| (k, p))).collect()
}

const ALIASES: [(&str, &[&str]); 7] = [
    ("desktop", &["desktop", "سطح المكتب", "المكتب"]),
    ("documents", &["documents", "my documents", "المستندات", "مستنداتي", "الوثائق"]),
    ("downloads", &["downloads", "download", "التنزيلات", "التحميلات", "تنزيلات"]),
    ("pictures", &["pictures", "photos", "الصور", "صوري"]),
    ("videos", &["videos", "الفيديو", "الفيديوهات", "مقاطع الفيديو"]),
    ("music", &["music", "الموسيقى", "الصوتيات"]),
    ("home", &["~", "home", "المجلد الرئيسي"]),
];

/// `..` and `.` resolved without touching the disk (the path may not exist yet).
pub fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                if out.parent().is_some() {
                    out.pop();
                }
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\Users\\Public".into())))
}

/// A path from the model: "Downloads", "التنزيلات\pdf", "~/x", "C:\a".
pub fn expand(p: &str) -> Result<PathBuf, String> {
    let s = p.trim().trim_matches(['"', '\'']).trim();
    if s.is_empty() {
        return Err(err("agent-bad-path", "empty"));
    }
    let parts: Vec<&str> = s.split(['\\', '/']).collect();
    let first = parts[0].to_lowercase();
    let known = places();
    let mut out = PathBuf::from(s);
    for (key, names) in ALIASES {
        if names.contains(&first.as_str()) {
            if let Some((_, base)) = known.iter().find(|(k, _)| *k == key) {
                out = parts[1..].iter().filter(|x| !x.is_empty()).fold(base.clone(), |a, b| a.join(b));
                break;
            }
        }
    }
    if !out.is_absolute() {
        out = home().join(out);
    }
    Ok(lexical(&out))
}

fn low(p: &Path) -> String {
    p.to_string_lossy().trim_start_matches(r"\\?\").replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// `p` is `d` or inside it (both lower case, no trailing slash).
pub fn under(p: &str, d: &str) -> bool {
    p == d || p.starts_with(&format!("{d}\\"))
}

/// What the agent may use: its own folder (when set) and never the protected places.
#[derive(Clone)]
pub struct Guard {
    pub denied: Vec<String>,
    pub only: Option<String>,
    pub lang: String,
}

/// The real, long form of a path (8.3 short names and links resolved) as far as it exists.
fn resolved(abs: &Path) -> PathBuf {
    let mut base = abs.to_path_buf();
    let mut rest = vec![];
    while !base.exists() {
        match (base.file_name().map(|n| n.to_os_string()), base.parent()) {
            (Some(n), Some(par)) => {
                rest.push(n);
                base = par.to_path_buf();
            }
            _ => return abs.to_path_buf(),
        }
    }
    match std::fs::canonicalize(&base) {
        Ok(real) => rest.iter().rev().fold(PathBuf::from(real.to_string_lossy().trim_start_matches(r"\\?\")), |a, b| a.join(b)),
        Err(_) => abs.to_path_buf(),
    }
}

impl Guard {
    pub fn new(data: &Path, folder: &str, lang: &str) -> Guard {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty()).map(PathBuf::from);
        let mut list: Vec<PathBuf> = vec![env("SystemRoot").unwrap_or_else(|| PathBuf::from("C:\\Windows"))];
        list.extend(["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "ProgramData"].iter().filter_map(|k| env(k)));
        list.push(home().join("AppData"));
        list.push(data.to_path_buf());
        if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
            list.push(d);
        }
        let only = (!folder.trim().is_empty()).then(|| low(&resolved(&lexical(Path::new(folder.trim())))));
        let mut denied: Vec<String> = list.iter().map(|d| low(&lexical(d))).collect();
        denied.extend(list.iter().map(|d| low(&resolved(&lexical(d)))));
        denied.sort();
        denied.dedup();
        Guard { denied, only, lang: if lang == "en" { "en".into() } else { "ar".into() } }
    }

    fn check_one(&self, abs: &Path, write: bool, real: bool) -> Result<(), String> {
        let l = low(abs);
        let shown = abs.to_string_lossy();
        if self.denied.iter().any(|d| under(&l, d)) || l.split('\\').any(|c| c == "$recycle.bin" || c == "system volume information") {
            return Err(err("agent-denied", shown));
        }
        if let Some(o) = self.only.as_ref().filter(|_| real) {
            if !under(&l, o) || (write && &l == o) {
                return Err(err("agent-denied", shown));
            }
        }
        if write {
            let parent = abs.parent().map(low);
            // A drive root, the home folder itself, or straight in the Windows drive's root.
            if parent.is_none() || l == low(&home()) {
                return Err(err("agent-denied", shown));
            }
            let sys_root = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()).to_lowercase();
            if parent.as_deref() == Some(sys_root.as_str()) {
                return Err(err("agent-denied", shown));
            }
        }
        Ok(())
    }

    /// The full path, checked; a junction or link that leads into a protected place is refused too.
    pub fn safe(&self, p: &str, write: bool) -> Result<PathBuf, String> {
        let abs = expand(p)?;
        self.check_one(&abs, write, false)?;
        self.check_one(&resolved(&abs), write, true)?;
        Ok(abs)
    }
}

// ---------- file types and dates ----------

pub fn type_of(name: &str) -> &'static str {
    let e = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let has = |list: &str| list.split(' ').any(|x| x == e);
    if has("jpg jpeg png gif webp bmp heic heif tif tiff svg ico raw cr2 nef arw") {
        "images"
    } else if has("mp4 mkv avi mov wmv webm m4v flv 3gp mpg mpeg") {
        "videos"
    } else if has("mp3 wav m4a aac ogg opus flac wma") {
        "audio"
    } else if has("pdf doc docx odt rtf txt md xls xlsx ods csv ppt pptx odp epub") {
        "documents"
    } else if has("zip rar 7z tar gz bz2 xz iso") {
        "archives"
    } else if has("exe msi msix appx bat cmd ps1 apk") {
        "programs"
    } else if has("js ts py java c cpp cs go rs php html htm css json xml yml yaml sql sh") {
        "code"
    } else {
        "other"
    }
}

fn type_folder(t: &str, lang: &str) -> &'static str {
    let ar = [("images", "صور"), ("videos", "فيديو"), ("audio", "صوتيات"), ("documents", "مستندات"), ("archives", "ملفات مضغوطة"), ("programs", "برامج"), ("code", "أكواد"), ("other", "أخرى")];
    let en = [("images", "Images"), ("videos", "Videos"), ("audio", "Audio"), ("documents", "Documents"), ("archives", "Archives"), ("programs", "Programs"), ("code", "Code"), ("other", "Other")];
    let list = if lang == "en" { en } else { ar };
    list.iter().find(|(k, _)| *k == t).map(|(_, v)| *v).unwrap_or("Other")
}

pub fn executable(name: &str) -> bool {
    let e = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    "exe msi msix appx bat cmd com ps1 vbs vbe js jse wsf wsh scr pif lnk reg hta cpl jar".split(' ').any(|x| x == e)
}

/// Days since 1970-01-01 → (year, month, day) (H. Hinnant's civil calendar).
pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// "YYYY-MM-DD" → ms since 1970 (UTC midnight), like JavaScript's Date.parse.
pub fn parse_day(s: &str) -> Option<i64> {
    let p: Vec<&str> = s.trim().get(..10)?.split('-').collect();
    if p.len() != 3 {
        return None;
    }
    let (y, m, d) = (p[0].parse().ok()?, p[1].parse().ok()?, p[2].parse().ok()?);
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then(|| days_from_civil(y, m, d) * 86_400_000)
}

fn mtime_ms(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn stamp(ms: i64) -> String {
    let (y, mo, d) = civil(ms.div_euclid(86_400_000));
    let s = ms.rem_euclid(86_400_000) / 1000;
    format!("{y:04}-{mo:02}-{d:02} {:02}:{:02}", s / 3600, s / 60 % 60)
}

// ---------- reading ----------

fn info(p: &Path, m: Option<&std::fs::Metadata>) -> Value {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let dir = m.is_some_and(|m| m.is_dir());
    let mut v = json!({"name": name, "path": p, "type": if dir { "folder" } else { type_of(&name) }});
    if let Some(m) = m {
        if m.is_file() {
            v["size"] = json!(m.len());
        }
        v["modified"] = json!(stamp(mtime_ms(m)));
    }
    v
}

pub fn walk(root: &Path, depth: u32, limit: usize, files_only: bool) -> Vec<PathBuf> {
    fn go(d: &Path, n: u32, depth: u32, limit: usize, files_only: bool, out: &mut Vec<PathBuf>) {
        if n > depth || out.len() >= limit {
            return;
        }
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            if out.len() >= limit {
                return;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" || name.eq_ignore_ascii_case("$RECYCLE.BIN") {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_dir() {
                if !files_only {
                    out.push(p.clone());
                }
                go(&p, n + 1, depth, limit, files_only, out);
            } else if ft.is_file() {
                out.push(p);
            }
        }
    }
    let mut out = vec![];
    go(root, 0, depth, limit, files_only, &mut out);
    out
}

fn s<'a>(a: &'a Value, k: &str) -> &'a str {
    a[k].as_str().unwrap_or("")
}

fn list_folder(g: &Guard, a: &Value) -> Result<Value, String> {
    let dir = g.safe(s(a, "path"), false)?;
    if !dir.is_dir() {
        return Err(err("agent-not-found", dir.display()));
    }
    let mut entries: Vec<_> = std::fs::read_dir(&dir).map_err(|e| err("agent-failed", e))?.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).collect();
    entries.sort_by_key(|e| e.file_name());
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut folders = 0;
    for e in &entries {
        match e.file_type() {
            Ok(t) if t.is_dir() => folders += 1,
            Ok(t) if t.is_file() => *counts.entry(type_of(&e.file_name().to_string_lossy())).or_default() += 1,
            _ => {}
        }
    }
    let items: Vec<Value> = entries.iter().take(MAX_LIST).map(|e| info(&e.path(), e.metadata().ok().as_ref())).collect();
    Ok(json!({"folder": dir, "total": entries.len(), "folders": folders, "files_by_type": counts, "items": items, "truncated": entries.len() > MAX_LIST}))
}

/// Files by name / type / date, in one folder (default: the usual user folders, or the agent's folder).
fn find_files(g: &Guard, a: &Value) -> Result<Value, String> {
    let roots: Vec<PathBuf> = if !s(a, "folder").is_empty() {
        vec![g.safe(s(a, "folder"), false)?]
    } else if let Some(o) = &g.only {
        vec![PathBuf::from(o)]
    } else {
        places().into_iter().filter(|(k, _)| *k != "home").map(|(_, p)| p).collect()
    };
    let words: Vec<String> = s(a, "query").to_lowercase().split_whitespace().map(String::from).collect();
    let ext = s(a, "extension").trim_start_matches('.').to_lowercase();
    let typ = s(a, "type");
    let after = parse_day(s(a, "modified_after"));
    let before = parse_day(s(a, "modified_before"));
    let mut hits: Vec<(PathBuf, std::fs::Metadata)> = vec![];
    // "عقل جهازك" keeps a list of the names in its folders: no walk of the disk then.
    let pool = crate::brain::names_under(&roots).map(|v| vec![v]).unwrap_or_else(|| roots.iter().map(|r| walk(r, 8, MAX_WALK, true)).collect());
    for list in pool {
        for p in list {
            let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            let full = p.to_string_lossy().to_lowercase();
            if !words.iter().all(|w| name.contains(w) || full.contains(w)) || (!ext.is_empty() && !name.ends_with(&format!(".{ext}"))) || (!typ.is_empty() && type_of(&name) != typ) {
                continue;
            }
            let Ok(m) = std::fs::metadata(&p) else { continue };
            let t = mtime_ms(&m);
            if after.is_some_and(|x| t < x) || before.is_some_and(|x| t > x) {
                continue;
            }
            hits.push((p, m));
        }
    }
    hits.sort_by_key(|(_, m)| std::cmp::Reverse(mtime_ms(m)));
    let n = a["limit"].as_u64().unwrap_or(50).clamp(1, 200) as usize;
    Ok(json!({"searched": roots, "found": hits.len(), "items": hits.iter().take(n).map(|(p, m)| info(p, Some(m))).collect::<Vec<_>>()}))
}

const TEXT_EXT: &str = "txt text md markdown csv tsv json jsonl xml yml yaml ini toml log html htm css js mjs cjs jsx ts tsx py java c h cc cpp hpp cs go rs rb php sql sh ps1 bat kt swift dart lua r tex srt vtt";

pub fn decode_text(b: &[u8]) -> String {
    if b.starts_with(&[0xff, 0xfe]) || b.starts_with(&[0xfe, 0xff]) {
        let le = b[0] == 0xff;
        let u: Vec<u16> = b[2..].chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        return String::from_utf16_lossy(&u);
    }
    String::from_utf8_lossy(b.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(b)).into_owned()
}

/// Text files are read here; PDF and Word go to the page's document reader (`needs_reader`).
fn read_file(g: &Guard, a: &Value) -> Result<Value, String> {
    let file = g.safe(s(a, "path"), false)?;
    let m = std::fs::metadata(&file).ok().filter(|m| m.is_file()).ok_or_else(|| err("agent-not-found", file.display()))?;
    let name = file.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();
    if ext == "pdf" || ext == "docx" {
        return Ok(json!({"file": file, "size": m.len(), "needs_reader": true}));
    }
    if !TEXT_EXT.split(' ').any(|x| x == ext) {
        return Ok(json!({"file": file, "type": type_of(&name), "size": m.len(), "text": null, "note": "This kind of file has no text to read."}));
    }
    if m.len() > 25 * 1024 * 1024 {
        return Err(err("file-too-big", file.display()));
    }
    let text = decode_text(&std::fs::read(&file).map_err(|e| err("agent-failed", e))?);
    let chars = text.chars().count();
    Ok(json!({"file": file, "chars": chars, "text": text.chars().take(MAX_READ).collect::<String>(), "truncated": chars > MAX_READ}))
}

fn hash_of(p: &Path) -> Option<String> {
    let mut f = std::fs::File::open(p).ok()?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h).ok()?;
    Some(format!("{:x}", h.finalize()))
}

fn find_duplicates(g: &Guard, a: &Value) -> Result<Value, String> {
    let root = g.safe(s(a, "folder"), false)?;
    let mut by_size: HashMap<u64, Vec<(PathBuf, i64)>> = HashMap::new();
    for p in walk(&root, 8, MAX_WALK, true) {
        if let Ok(m) = std::fs::metadata(&p) {
            if m.len() >= 1024 {
                by_size.entry(m.len()).or_default().push((p, mtime_ms(&m)));
            }
        }
    }
    let mut groups: Vec<(u64, Vec<(PathBuf, i64)>)> = vec![];
    for (size, list) in by_size.into_iter().filter(|(_, l)| l.len() > 1) {
        let mut by_hash: HashMap<String, Vec<(PathBuf, i64)>> = HashMap::new();
        for (p, t) in list {
            if let Some(h) = hash_of(&p) {
                by_hash.entry(h).or_default().push((p, t));
            }
        }
        for mut g in by_hash.into_values().filter(|g| g.len() > 1) {
            g.sort_by_key(|x| x.1);
            groups.push((size, g));
        }
    }
    groups.sort_by_key(|(size, g)| std::cmp::Reverse(size * (g.len() as u64 - 1)));
    let wasted: u64 = groups.iter().map(|(s, g)| s * (g.len() as u64 - 1)).sum();
    let items: Vec<Value> = groups.iter().take(100).map(|(size, g)| json!({"size": size, "keep": g[0].0, "copies": g[1..].iter().map(|x| &x.0).collect::<Vec<_>>()})).collect();
    Ok(json!({"folder": root, "groups": groups.len(), "wasted_bytes": wasted, "items": items}))
}

// ---------- opening things ----------

fn offscreen() -> bool {
    std::env::var_os("NAKHLA_AI_OFFSCREEN").is_some()
}

/// Opens with the usual program (Explorer decides). Off-screen test runs never open anything.
fn shell_open(target: &str) -> Result<(), String> {
    if offscreen() {
        return Ok(());
    }
    std::process::Command::new("explorer.exe").arg(target).spawn().map(|_| ()).map_err(|e| err("agent-failed", e))
}

fn open_path(g: &Guard, a: &Value) -> Result<Value, String> {
    let target = g.safe(s(a, "path"), false)?;
    let m = std::fs::metadata(&target).map_err(|_| err("agent-not-found", target.display()))?;
    if m.is_file() && executable(&target.to_string_lossy()) {
        return Err(err("agent-denied", "executable"));
    }
    shell_open(&target.to_string_lossy())?;
    Ok(json!({"opened": true, "path": target}))
}

const BUILTIN_APPS: [(&[&str], &str); 8] = [
    (&["calculator", "calc", "الحاسبة", "آلة حاسبة", "حاسبة"], "calculator:"),
    (&["settings", "الإعدادات", "اعدادات", "إعدادات ويندوز"], "ms-settings:"),
    (&["file explorer", "explorer", "مستكشف الملفات", "المستكشف", "ملفاتي"], "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"),
    (&["notepad", "المفكرة", "نوت باد", "مفكرة"], "notepad.exe"),
    (&["paint", "الرسام", "رسام"], "mspaint.exe"),
    (&["task manager", "مدير المهام"], "taskmgr.exe"),
    (&["camera", "الكاميرا"], "microsoft.windows.camera:"),
    (&["store", "microsoft store", "المتجر"], "ms-windows-store:"),
];

const APP_ALIASES: [(&str, &str); 44] = [
    ("بريف", "brave"), ("براف", "brave"), ("برايف", "brave"), ("بريف براوزر", "brave"), ("اوبرا", "opera"), ("أوبرا", "opera"), ("يوتيوب", "youtube"),
    ("ابيك", "epic games"), ("إيبك", "epic games"), ("فالورانت", "valorant"), ("ماين كرافت", "minecraft"), ("روبلوكس", "roblox"), ("فورتنايت", "fortnite"),
    ("نخلة", "nakhla"), ("كاونتر سترايك", "counter-strike"), ("نفيديا", "nvidia"), ("انفيديا", "nvidia"), ("كروم", "chrome"), ("جوجل كروم", "chrome"),
    ("فايرفوكس", "firefox"), ("ايدج", "edge"), ("إيدج", "edge"), ("وورد", "word"), ("اكسل", "excel"), ("إكسل", "excel"), ("بوربوينت", "powerpoint"),
    ("ستيم", "steam"), ("ديسكورد", "discord"), ("سبوتيفاي", "spotify"), ("واتساب", "whatsapp"), ("تيليجرام", "telegram"), ("تلقرام", "telegram"),
    ("في اس كود", "visual studio code"), ("فوتوشوب", "photoshop"), ("أو بي إس", "obs"), ("زووم", "zoom"), ("تيمز", "teams"), ("بلازما", "blazma"),
    ("جيت", "git"), ("فيرفوكس", "firefox"), ("كاب كات", "capcut"), ("فيس بوك", "facebook"), ("انستقرام", "instagram"), ("تيك توك", "tiktok"),
];

/// Arabic or Latin name → a rough consonant skeleton, so "بريف" finds Brave and "ديسكورد" Discord.
pub fn skeleton(s: &str) -> String {
    const DIGITS: [&str; 10] = ["صفر", "واحد", "اثنين", "ثلاث", "اربع", "خمس", "ست", "سبع", "ثمان", "تسع"];
    let mut t = String::new();
    for c in s.to_lowercase().chars() {
        match c.to_digit(10) {
            Some(d) => t.push_str(DIGITS[d as usize]),
            None => t.push(c),
        }
    }
    let mut out = String::new();
    for ch in t.chars() {
        let m = match ch {
            'ب' | 'پ' | 'b' | 'p' => "b",
            'ت' | 'ث' | 'د' | 'ذ' | 'ض' | 'ط' | 'ظ' | 't' | 'd' => "t",
            'ج' | 'غ' | 'ق' | 'ك' | 'گ' | 'k' | 'c' | 'q' | 'g' | 'j' => "k",
            'ح' | 'خ' | 'ه' | 'h' => "h",
            'ر' | 'r' => "r",
            'ز' | 'س' | 'ش' | 'ص' | 's' | 'z' | 'x' => "s",
            'ف' | 'ڤ' | 'f' | 'v' => "f",
            'ل' | 'l' => "l",
            'م' | 'm' => "m",
            'ن' | 'n' => "n",
            _ => "",
        };
        if out.chars().last().map(String::from).as_deref() != Some(m) {
            out.push_str(m);
        }
    }
    out
}

fn start_menu() -> Vec<PathBuf> {
    let mut dirs_: Vec<PathBuf> = vec![];
    if let Ok(pd) = std::env::var("ProgramData") {
        dirs_.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        dirs_.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(d) = dirs::desktop_dir() {
        dirs_.push(d);
    }
    let skip = ["uninstall", "إزالة", "readme", "help"];
    dirs_
        .iter()
        .flat_map(|d| walk(d, 4, 3000, true))
        .filter(|f| {
            let n = f.to_string_lossy().to_lowercase();
            (n.ends_with(".lnk") || n.ends_with(".url")) && !skip.iter().any(|w| n.contains(w))
        })
        .collect()
}

fn stem(f: &Path) -> String {
    f.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The best shortcut for a spoken or written program name (by name, then by sound).
pub fn pick_app(list: &[PathBuf], raw_name: &str) -> Option<PathBuf> {
    let mut raw = raw_name.trim().to_lowercase().trim_end_matches(['.', '؟', '?', '!', '،', ',']).to_string();
    for _ in 0..2 {
        for f in ["ال", ""] {
            for w in ["متصفح", "متصفخ", "برنامج", "تطبيق", "لعبة", "لعبه", "موقع", "app", "browser", "program", "the"] {
                if let Some(r) = raw.strip_prefix(&format!("{f}{w} ")) {
                    raw = r.trim().to_string();
                }
            }
        }
    }
    let want = APP_ALIASES.iter().find(|(a, _)| *a == raw).map(|(_, e)| e.to_string()).unwrap_or(raw);
    let mut items: Vec<(String, &PathBuf)> = list.iter().map(|f| (stem(f).to_lowercase(), f)).collect();
    items.sort_by_key(|(n, _)| n.chars().count());
    let first = |n: &str| n.split_whitespace().next().unwrap_or("").to_string();
    let sk = skeleton(&want);
    let found = items.iter().find(|(n, _)| *n == want).or_else(|| items.iter().find(|(n, _)| n.starts_with(&want))).or_else(|| items.iter().find(|(n, _)| n.contains(&want))).or_else(|| items.iter().find(|(n, _)| want.split_whitespace().all(|w| n.contains(w))));
    let found = found.or_else(|| {
        if sk.chars().count() < 3 {
            return None;
        }
        items.iter().find(|(n, _)| skeleton(n) == sk).or_else(|| items.iter().find(|(n, _)| skeleton(&first(n)) == sk)).or_else(|| {
            items.iter().find(|(n, _)| {
                let a = skeleton(&first(n));
                a.chars().count() >= 3 && a.chars().count().abs_diff(sk.chars().count()) == 1 && (sk.starts_with(&a) || a.starts_with(&sk))
            })
        })
    });
    found.map(|(_, f)| (*f).clone())
}

fn open_app(a: &Value) -> Result<Value, String> {
    let raw = s(a, "name").trim().to_lowercase();
    if raw.is_empty() {
        return Err(err("agent-bad-path", "name"));
    }
    if let Some((names, target)) = BUILTIN_APPS.iter().find(|(n, _)| n.contains(&raw.as_str())) {
        shell_open(target)?;
        return Ok(json!({"opened": true, "app": names[0]}));
    }
    let list = start_menu();
    match pick_app(&list, &raw) {
        Some(f) => {
            shell_open(&f.to_string_lossy())?;
            Ok(json!({"opened": true, "app": stem(&f)}))
        }
        None => {
            let mut names: Vec<String> = list.iter().map(|f| stem(f)).collect();
            names.sort();
            names.dedup();
            names.truncate(120);
            Ok(json!({"opened": false, "error": "not found", "installed": names}))
        }
    }
}

pub fn read(g: &Guard, name: &str, a: &Value) -> Result<Value, String> {
    match name {
        "list_folder" => list_folder(g, a),
        "find_files" => find_files(g, a),
        "read_file" => read_file(g, a),
        "find_duplicates" => find_duplicates(g, a),
        "open" => open_path(g, a),
        "open_app" => open_app(a),
        _ => Err(err("agent-unknown", name)),
    }
}

// ---------- changes: plan, then run ----------

/// A free name next to the target: "a.pdf" → "a (2).pdf".
fn free_name(target: PathBuf, taken: &HashSet<String>) -> Result<PathBuf, String> {
    if !target.exists() && !taken.contains(&low(&target)) {
        return Ok(target);
    }
    let dir = target.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem_ = stem(&target);
    let ext = target.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..10000).map(|i| dir.join(format!("{stem_} ({i}){ext}"))).find(|t| !t.exists() && !taken.contains(&low(t))).ok_or_else(|| err("agent-failed", "no free name"))
}

fn moves(g: &Guard, pairs: Vec<(String, PathBuf)>) -> Result<Vec<Value>, String> {
    if pairs.len() > MAX_ITEMS {
        return Err(err("agent-too-many", pairs.len()));
    }
    let mut taken = HashSet::new();
    pairs
        .into_iter()
        .map(|(from, to)| {
            let src = g.safe(&from, true)?;
            if !src.exists() {
                return Err(err("agent-not-found", src.display()));
            }
            let dest = free_name(g.safe(&to.to_string_lossy(), true)?, &taken)?;
            taken.insert(low(&dest));
            Ok(json!({"op": "move", "from": src, "to": dest}))
        })
        .collect()
}

/// "to" a folder (exists or ends with a slash) or a full new path.
fn target_for(g: &Guard, src: &Path, to: &str) -> Result<PathBuf, String> {
    let dest = g.safe(to, true)?;
    if dest.is_dir() || to.ends_with(['\\', '/']) {
        return Ok(dest.join(src.file_name().unwrap_or_default()));
    }
    Ok(dest)
}

/// [{from, to}] (from may be a list), or one from/to pair.
fn pairs_of(a: &Value) -> Vec<(String, String)> {
    let items: Vec<Value> = match a["items"].as_array() {
        Some(l) if !l.is_empty() => l.clone(),
        _ => vec![json!({"from": a["from"], "to": a["to"]})],
    };
    items
        .iter()
        .flat_map(|it| {
            let to = s(it, "to").to_string();
            match it["from"].as_array() {
                Some(l) => l.iter().map(|f| (f.as_str().unwrap_or("").to_string(), to.clone())).collect::<Vec<_>>(),
                None => vec![(s(it, "from").to_string(), to)],
            }
        })
        .collect()
}

pub fn plan_steps(g: &Guard, name: &str, a: &Value) -> Result<Vec<Value>, String> {
    match name {
        "create_folder" => {
            let dir = g.safe(s(a, "path"), true)?;
            Ok(if dir.exists() { vec![] } else { vec![json!({"op": "mkdir", "path": dir})] })
        }
        "move" => {
            let list = pairs_of(a).into_iter().map(|(f, t)| Ok((f.clone(), target_for(g, &g.safe(&f, true)?, &t)?))).collect::<Result<Vec<_>, String>>()?;
            moves(g, list)
        }
        "rename" => {
            let src = g.safe(s(a, "path"), true)?;
            let clean: String = s(a, "new_name").chars().filter(|c| !"<>:\"/\\|?*".contains(*c) && !c.is_control()).collect::<String>().trim().to_string();
            if clean.is_empty() {
                return Err(err("agent-bad-path", "name"));
            }
            let to = src.parent().unwrap_or(Path::new("")).join(clean);
            moves(g, vec![(src.to_string_lossy().into_owned(), to)])
        }
        "copy" => {
            let mut taken = HashSet::new();
            pairs_of(a)
                .into_iter()
                .map(|(f, t)| {
                    let src = g.safe(&f, false)?;
                    if !src.is_file() {
                        return Err(err("agent-not-found", src.display()));
                    }
                    let dest = free_name(target_for(g, &src, &t)?, &taken)?;
                    taken.insert(low(&dest));
                    Ok(json!({"op": "copy", "from": src, "to": dest}))
                })
                .collect()
        }
        "delete" => {
            let all: Vec<String> = match a["paths"].as_array() {
                Some(l) if !l.is_empty() => l.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
                _ => vec![s(a, "path").to_string()],
            };
            let all: Vec<String> = all.into_iter().filter(|x| !x.is_empty()).collect();
            if all.len() > MAX_ITEMS {
                return Err(err("agent-too-many", all.len()));
            }
            all.iter()
                .map(|p| {
                    let t = g.safe(p, true)?;
                    if !t.exists() {
                        return Err(err("agent-not-found", t.display()));
                    }
                    Ok(json!({"op": "trash", "path": t}))
                })
                .collect()
        }
        "write_text_file" => {
            let file = g.safe(s(a, "path"), true)?;
            if executable(&file.to_string_lossy()) {
                return Err(err("agent-denied", file.display()));
            }
            Ok(vec![json!({"op": "write", "path": file, "content": s(a, "content").chars().take(MAX_WRITE).collect::<String>(), "overwrite": file.exists()})])
        }
        "organize_folder" => {
            let root = g.safe(s(a, "folder"), false)?;
            if !root.is_dir() {
                return Err(err("agent-not-found", root.display()));
            }
            let by_date = s(a, "by") == "date";
            let mut files: Vec<_> = std::fs::read_dir(&root).map_err(|e| err("agent-failed", e))?.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.path()).collect();
            files.retain(|p| {
                let n = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
                !n.starts_with('.') && n != "desktop.ini"
            });
            files.sort();
            let pairs: Vec<(String, PathBuf)> = files
                .iter()
                .map(|p| {
                    let n = p.file_name().unwrap_or_default();
                    let sub = if by_date { stamp(std::fs::metadata(p).map(|m| mtime_ms(&m)).unwrap_or(0))[..7].to_string() } else { type_folder(type_of(&n.to_string_lossy()), &g.lang).to_string() };
                    (p.to_string_lossy().into_owned(), root.join(sub).join(n))
                })
                .collect();
            let mut dirs_: Vec<PathBuf> = pairs.iter().filter_map(|(_, t)| t.parent().map(Path::to_path_buf)).collect();
            dirs_.sort();
            dirs_.dedup();
            let mut out: Vec<Value> = dirs_.into_iter().filter(|d| !d.exists()).map(|d| json!({"op": "mkdir", "path": d})).collect();
            out.extend(moves(g, pairs)?);
            Ok(out)
        }
        "images_to_pdf" => {
            let list: Vec<PathBuf> = a["images"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).map(|p| g.safe(p, false)).collect::<Result<_, _>>()?;
            if list.is_empty() || list.len() > 300 {
                return Err(err("agent-too-many", list.len()));
            }
            for p in &list {
                if !p.is_file() || type_of(&p.to_string_lossy()) != "images" {
                    return Err(err("agent-not-found", p.display()));
                }
            }
            let mut out = if s(a, "output").is_empty() { list[0].parent().unwrap_or(Path::new("")).join(if g.lang == "ar" { "صور.pdf" } else { "images.pdf" }) } else { g.safe(s(a, "output"), true)? };
            if !out.to_string_lossy().to_lowercase().ends_with(".pdf") {
                out = PathBuf::from(format!("{}.pdf", out.display()));
            }
            Ok(vec![json!({"op": "pdf", "images": list, "path": free_name(out, &HashSet::new())?})])
        }
        _ => Err(err("agent-unknown", name)),
    }
}

/// What a plan does, for the confirmation and the model.
pub fn describe(plan: &[Value]) -> Value {
    let count = |op: &str| plan.iter().filter(|s| s["op"] == op).count();
    let steps: Vec<Value> = plan.iter().take(40).map(|s| json!({"op": s["op"], "from": s["from"], "to": s["to"], "path": s["path"], "overwrite": s["overwrite"] == true})).collect();
    json!({"moves": count("move"), "copies": count("copy"), "new_folders": count("mkdir"), "deletes": count("trash"), "writes": count("write"), "pdfs": count("pdf"), "steps": steps})
}

type Plans = Mutex<HashMap<String, (String, Vec<Value>, Instant)>>;
fn plans() -> &'static Plans {
    static P: OnceLock<Plans> = OnceLock::new();
    P.get_or_init(Default::default)
}

pub fn plan(g: &Guard, name: &str, a: &Value) -> Result<Value, String> {
    let steps = plan_steps(g, name, a)?;
    let id = crate::util::random_hex(12);
    let mut d = describe(&steps);
    let mut p = plans().lock().unwrap();
    p.retain(|_, v| v.2.elapsed() < Duration::from_secs(1800));
    p.insert(id.clone(), (name.to_string(), steps, Instant::now()));
    d["planId"] = json!(id);
    Ok(d)
}

// ---------- the journal (undo) ----------

fn journal_dir(data: &Path) -> PathBuf {
    data.join("agent")
}

fn journal_file(data: &Path, id: &str) -> PathBuf {
    let clean: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect();
    journal_dir(data).join(format!("{clean}.json"))
}

fn journal_read(data: &Path, id: &str) -> Value {
    let j: Value = crate::util::read_json(&journal_file(data, id));
    if j["done"].is_array() {
        j
    } else {
        json!({"id": id, "done": []})
    }
}

fn move_path(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Another drive: copy, then remove the original.
    fn copy_all(a: &Path, b: &Path) -> std::io::Result<()> {
        if a.is_dir() {
            std::fs::create_dir_all(b)?;
            for e in std::fs::read_dir(a)?.flatten() {
                copy_all(&e.path(), &b.join(e.file_name()))?;
            }
            Ok(())
        } else {
            std::fs::copy(a, b).map(|_| ())
        }
    }
    copy_all(from, to)?;
    if from.is_dir() {
        std::fs::remove_dir_all(from)
    } else {
        std::fs::remove_file(from)
    }
}

/// To the Recycle Bin (tests: `NAKHLA_AI_TEST_TRASH`, a plain folder, so the real bin stays clean).
pub fn trash(p: &Path) -> Result<(), String> {
    if let Some(t) = std::env::var_os("NAKHLA_AI_TEST_TRASH") {
        let dest = free_name(PathBuf::from(t).join(p.file_name().unwrap_or_default()), &HashSet::new())?;
        return move_path(p, &dest).map_err(|e| e.to_string());
    }
    #[cfg(windows)]
    unsafe {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW};
        let mut from: Vec<u16> = p.as_os_str().encode_wide().collect();
        from.extend([0, 0]);
        let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
        op.wFunc = FO_DELETE;
        op.pFrom = from.as_ptr();
        op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as _;
        let r = SHFileOperationW(&mut op);
        if r != 0 || op.fAnyOperationsAborted != 0 {
            return Err(format!("recycle bin: {r}"));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    Err("recycle bin: not on this system".into())
}

/// Runs an approved plan; `journal` groups the changes of one request.
pub fn run(data: &Path, plan_id: &str, journal: &str) -> Result<Value, String> {
    let (_, steps, _) = plans().lock().unwrap().remove(plan_id).ok_or_else(|| err("agent-expired", plan_id))?;
    let mut j = journal_read(data, journal);
    let mut ok = 0;
    let mut failed = vec![];
    let p = |v: &Value| PathBuf::from(v.as_str().unwrap_or(""));
    for st in &steps {
        let r: Result<Value, String> = (|| match st["op"].as_str().unwrap_or("") {
            "mkdir" => {
                std::fs::create_dir_all(p(&st["path"])).map_err(|e| e.to_string())?;
                Ok(json!({"op": "mkdir", "path": st["path"]}))
            }
            "move" => {
                if p(&st["to"]).exists() {
                    return Err("target exists".into());
                }
                move_path(&p(&st["from"]), &p(&st["to"])).map_err(|e| e.to_string())?;
                Ok(json!({"op": "move", "from": st["from"], "to": st["to"]}))
            }
            "copy" => {
                let to = p(&st["to"]);
                if to.exists() {
                    return Err("target exists".into());
                }
                if let Some(d) = to.parent() {
                    std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                }
                std::fs::copy(p(&st["from"]), &to).map_err(|e| e.to_string())?;
                Ok(json!({"op": "copy", "path": st["to"]}))
            }
            "trash" => {
                trash(&p(&st["path"]))?;
                Ok(json!({"op": "trash", "path": st["path"]}))
            }
            "write" => {
                let f = p(&st["path"]);
                let mut backup = Value::Null;
                if f.exists() {
                    let b = journal_dir(data).join(format!("{}-{}.bak", s(&j, "id"), crate::util::random_hex(8)));
                    std::fs::create_dir_all(journal_dir(data)).map_err(|e| e.to_string())?;
                    std::fs::copy(&f, &b).map_err(|e| e.to_string())?;
                    backup = json!(b);
                }
                if let Some(d) = f.parent() {
                    std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                }
                std::fs::write(&f, s(st, "content")).map_err(|e| e.to_string())?;
                Ok(json!({"op": "write", "path": st["path"], "backup": backup}))
            }
            "pdf" => {
                let imgs: Vec<PathBuf> = st["images"].as_array().into_iter().flatten().map(p).collect();
                let out = p(&st["path"]);
                let bytes = images_pdf(&imgs)?;
                if let Some(d) = out.parent() {
                    std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                }
                std::fs::write(&out, bytes).map_err(|e| e.to_string())?;
                Ok(json!({"op": "copy", "path": st["path"]}))
            }
            other => Err(format!("unknown step {other}")),
        })();
        match r {
            Ok(done) => {
                j["done"].as_array_mut().unwrap().push(done);
                ok += 1;
            }
            Err(e) => failed.push(json!({"step": st["op"], "path": if st["path"].is_null() { &st["from"] } else { &st["path"] }, "error": e})),
        }
    }
    j["id"] = json!(journal);
    let _ = crate::util::write_json(&journal_file(data, journal), &j);
    let created: Vec<&Value> = steps.iter().filter(|s| s["op"] == "pdf" || s["op"] == "write").map(|s| &s["path"]).collect();
    Ok(json!({"done": ok, "failed": failed, "created": created}))
}

/// Undoes a request's changes, newest first. Deleted files stay in the Recycle Bin.
pub fn undo(data: &Path, journal: &str) -> Value {
    let mut j = journal_read(data, journal);
    let done: Vec<Value> = j["done"].as_array().cloned().unwrap_or_default();
    let (mut undone, mut trashed, mut failed) = (0, 0, vec![]);
    let p = |v: &Value| PathBuf::from(v.as_str().unwrap_or(""));
    for st in done.iter().rev() {
        let r: Result<(), String> = (|| match st["op"].as_str().unwrap_or("") {
            "move" => {
                if p(&st["from"]).exists() {
                    return Err("place taken".into());
                }
                move_path(&p(&st["to"]), &p(&st["from"])).map_err(|e| e.to_string())
            }
            "copy" => {
                if p(&st["path"]).exists() {
                    trash(&p(&st["path"]))?;
                }
                Ok(())
            }
            "mkdir" => {
                let d = p(&st["path"]);
                if d.is_dir() && std::fs::read_dir(&d).map(|mut r| r.next().is_none()).unwrap_or(false) {
                    std::fs::remove_dir(&d).map_err(|e| e.to_string())?;
                }
                Ok(())
            }
            "write" => {
                let b = p(&st["backup"]);
                if st["backup"].is_string() && b.exists() {
                    std::fs::copy(&b, p(&st["path"])).map_err(|e| e.to_string())?;
                    let _ = std::fs::remove_file(&b);
                } else if p(&st["path"]).exists() {
                    trash(&p(&st["path"]))?;
                }
                Ok(())
            }
            _ => Err("trash".into()),
        })();
        match r {
            Ok(()) => undone += 1,
            Err(e) if e == "trash" => trashed += 1,
            Err(e) => failed.push(json!({"path": if st["from"].is_null() { &st["path"] } else { &st["from"] }, "error": e})),
        }
    }
    j["done"] = json!(done.into_iter().filter(|s| s["op"] == "trash").collect::<Vec<_>>());
    j["undone"] = json!(true);
    let _ = crate::util::write_json(&journal_file(data, journal), &j);
    json!({"undone": undone, "failed": failed, "inRecycleBin": trashed})
}

// ---------- pictures to PDF (A4, one picture per page) ----------

struct Img {
    w: u32,
    h: u32,
    color: &'static str,
    filter: &'static str,
    data: Vec<u8>,
}

fn jpeg_info(b: &[u8]) -> Option<(u32, u32, u8)> {
    if !b.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xff {
            i += 1;
            continue;
        }
        let m = b[i + 1];
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if (0xc0..=0xcf).contains(&m) && ![0xc4, 0xc8, 0xcc].contains(&m) {
            let h = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
            let w = u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32;
            return Some((w, h, b[i + 9]));
        }
        i += 2 + len;
    }
    None
}

fn load_image(p: &Path) -> Result<Img, String> {
    let b = std::fs::read(p).map_err(|e| e.to_string())?;
    if let Some((w, h, comps)) = jpeg_info(&b) {
        let color = match comps {
            1 => "/DeviceGray",
            4 => "/DeviceCMYK",
            _ => "/DeviceRGB",
        };
        return Ok(Img { w, h, color, filter: "/DCTDecode", data: b });
    }
    if b.starts_with(b"\x89PNG") {
        let mut dec = png::Decoder::new(std::io::Cursor::new(&b));
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut r = dec.read_info().map_err(|e| e.to_string())?;
        let mut buf = vec![0; r.output_buffer_size().ok_or("png too big")?];
        let fi = r.next_frame(&mut buf).map_err(|e| e.to_string())?;
        let px = &buf[..fi.buffer_size()];
        // Transparent parts become white.
        let over = |c: u8, a: u8| ((c as u16 * a as u16 + 255 * (255 - a as u16)) / 255) as u8;
        let rgb: Vec<u8> = match fi.color_type {
            png::ColorType::Rgb => px.to_vec(),
            png::ColorType::Rgba => px.chunks_exact(4).flat_map(|c| [over(c[0], c[3]), over(c[1], c[3]), over(c[2], c[3])]).collect(),
            png::ColorType::Grayscale => px.iter().flat_map(|&g| [g, g, g]).collect(),
            png::ColorType::GrayscaleAlpha => px.chunks_exact(2).flat_map(|c| [over(c[0], c[1]); 3]).collect(),
            png::ColorType::Indexed => return Err("png palette".into()),
        };
        let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
        std::io::Write::write_all(&mut z, &rgb).map_err(|e| e.to_string())?;
        return Ok(Img { w: fi.width, h: fi.height, color: "/DeviceRGB", filter: "/FlateDecode", data: z.finish().map_err(|e| e.to_string())? });
    }
    Err(err("agent-image-type", p.display()))
}

pub fn images_pdf(list: &[PathBuf]) -> Result<Vec<u8>, String> {
    let imgs: Vec<Img> = list.iter().map(|p| load_image(p)).collect::<Result<_, _>>()?;
    let (pw, ph, margin) = (595.0f64, 842.0f64, 14.0f64);
    let mut out: Vec<u8> = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets: Vec<usize> = vec![];
    let n = imgs.len();
    // Objects: 1 catalog, 2 pages, then per picture: page, content, image.
    let obj = |out: &mut Vec<u8>, offsets: &mut Vec<usize>, head: String, stream: Option<&[u8]>| {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{head}", offsets.len()).as_bytes());
        if let Some(s) = stream {
            out.extend(b"\nstream\n");
            out.extend(s);
            out.extend(b"\nendstream");
        }
        out.extend(b"\nendobj\n");
    };
    obj(&mut out, &mut offsets, "<< /Type /Catalog /Pages 2 0 R >>".into(), None);
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + i * 3)).collect();
    obj(&mut out, &mut offsets, format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")), None);
    for (i, im) in imgs.iter().enumerate() {
        let (page, content, image) = (3 + i * 3, 4 + i * 3, 5 + i * 3);
        let scale = ((pw - 2.0 * margin) / im.w as f64).min((ph - 2.0 * margin) / im.h as f64);
        let (w, h) = (im.w as f64 * scale, im.h as f64 * scale);
        let draw = format!("q {w:.2} 0 0 {h:.2} {:.2} {:.2} cm /Im0 Do Q", (pw - w) / 2.0, (ph - h) / 2.0);
        obj(&mut out, &mut offsets, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw} {ph}] /Resources << /XObject << /Im0 {image} 0 R >> >> /Contents {content} 0 R >>"), None);
        obj(&mut out, &mut offsets, format!("<< /Length {} >>", draw.len()), Some(draw.as_bytes()));
        let decode = if im.color == "/DeviceCMYK" { " /Decode [1 0 1 0 1 0 1 0]" } else { "" };
        obj(&mut out, &mut offsets, format!("<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {} /BitsPerComponent 8 /Filter {}{decode} /Length {} >>", im.w, im.h, im.color, im.filter, im.data.len()), Some(&im.data));
        let _ = page;
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
    for o in &offsets {
        out.extend(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1).as_bytes());
    Ok(out)
}

// ---------- commands ----------

type S<'a> = State<'a, Arc<App>>;

fn guard(st: &App) -> Guard {
    let s = st.settings();
    Guard::new(&st.dir, &s.agent_folder, &s.lang)
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

/// The user's folders (or only the agent's folder), for the instructions.
#[tauri::command(async)]
pub fn agent_places(st: S) -> Value {
    let s = st.settings();
    if !s.agent_folder.trim().is_empty() {
        return json!({"folder": s.agent_folder});
    }
    places().into_iter().map(|(k, p)| (k.to_string(), json!(p))).collect::<serde_json::Map<_, _>>().into()
}

#[tauri::command]
pub async fn agent_read(st: S<'_>, name: String, args: Value) -> Result<Value, String> {
    let g = guard(&st);
    blocking(move || read(&g, &name, &args)).await
}

#[tauri::command]
pub async fn agent_plan(st: S<'_>, name: String, args: Value) -> Result<Value, String> {
    let g = guard(&st);
    blocking(move || plan(&g, &name, &args)).await
}

#[tauri::command]
pub async fn agent_run(st: S<'_>, plan_id: String, journal: String) -> Result<Value, String> {
    let data = st.dir.clone();
    blocking(move || run(&data, &plan_id, &journal)).await
}

#[tauri::command]
pub async fn agent_undo(st: S<'_>, journal: String) -> Result<Value, String> {
    let data = st.dir.clone();
    blocking(move || Ok(undo(&data, &journal))).await
}

/// The bytes of a PDF or Word file the agent may read, for the page's document reader.
#[tauri::command(async)]
pub fn agent_bytes(st: S, path: String) -> Result<tauri::ipc::Response, String> {
    let f = guard(&st).safe(&path, false)?;
    let m = std::fs::metadata(&f).map_err(|_| err("agent-not-found", f.display()))?;
    if m.len() > 25 * 1024 * 1024 {
        return Err("file-too-big".into());
    }
    Ok(tauri::ipc::Response::new(std::fs::read(&f).map_err(|e| e.to_string())?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nakhla-agent-{name}-{}", crate::util::random_hex(6)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The temp folder sits in AppData, which the agent never touches: tests may use it.
    fn tg(data: &Path, folder: &str, lang: &str) -> Guard {
        let mut g = Guard::new(data, folder, lang);
        let t = low(&resolved(&std::env::temp_dir()));
        g.denied.retain(|d| !under(&t, d));
        g
    }

    #[test]
    fn appdata_is_protected() {
        let g = Guard::new(Path::new(r"D:\nowhere"), "", "ar");
        assert!(g.safe(&std::env::temp_dir().join("x.txt").to_string_lossy(), false).unwrap_err().starts_with("agent-denied"));
    }

    #[test]
    fn paths_expand_and_protect() {
        let docs = places().into_iter().find(|(k, _)| *k == "documents").map(|(_, p)| p);
        if let Some(d) = docs {
            assert_eq!(expand("المستندات\\x").unwrap(), d.join("x"));
        }
        assert_eq!(lexical(Path::new(r"C:\a\b\..\c\.\d")), PathBuf::from(r"C:\a\c\d"));
        let data = tmp("data");
        let g = tg(&data, "", "ar");
        assert!(g.safe(r"C:\Windows\System32\drivers\etc\hosts", false).unwrap_err().starts_with("agent-denied"));
        assert!(g.safe(r"C:\Users\x\..\..\Windows\notepad.exe", false).unwrap_err().starts_with("agent-denied"));
        assert!(g.safe(&data.join("settings.json").to_string_lossy(), false).is_err(), "the app's own data");
        assert!(g.safe(r"C:\new-folder", true).is_err(), "straight in C:\\");
        assert!(g.safe(r"D:\", true).is_err(), "a drive root");
        assert!(g.safe(r"D:\$Recycle.Bin\x", false).is_err());
        let only = tmp("only");
        let g2 = tg(&data, &only.to_string_lossy(), "ar");
        assert!(g2.safe(&only.join("a.txt").to_string_lossy(), true).is_ok());
        assert!(g2.safe(&only.join(r"..\outside.txt").to_string_lossy(), false).is_err(), "outside the agent's folder");
        assert!(g2.safe(&only.to_string_lossy(), true).is_err(), "the folder itself is not removed");
        let _ = std::fs::remove_dir_all(only);
        let _ = std::fs::remove_dir_all(data);
    }

    #[test]
    fn organize_runs_and_undoes() {
        let data = tmp("data");
        let work = tmp("work");
        std::fs::write(work.join("a.jpg"), b"x").unwrap();
        std::fs::write(work.join("b.pdf"), b"y").unwrap();
        std::fs::write(work.join("c.txt"), b"z").unwrap();
        std::fs::create_dir_all(work.join("مستندات")).unwrap();
        std::fs::write(work.join("مستندات").join("b.pdf"), b"old").unwrap();
        let g = tg(&data, &work.to_string_lossy(), "ar");
        let p = plan(&g, "organize_folder", &json!({"folder": work})).unwrap();
        assert_eq!(p["moves"], 3);
        assert_eq!(p["new_folders"], 1, "صور is new, مستندات exists");
        assert!(work.join("a.jpg").exists(), "a plan touches nothing");
        let r = run(&data, p["planId"].as_str().unwrap(), "j1").unwrap();
        assert_eq!(r["done"], 4);
        assert!(work.join("صور").join("a.jpg").exists());
        assert!(work.join("مستندات").join("b (2).pdf").exists(), "a taken name gets a number");
        assert!(run(&data, p["planId"].as_str().unwrap(), "j1").unwrap_err().starts_with("agent-expired"));
        let u = undo(&data, "j1");
        assert_eq!(u["undone"], 4);
        assert!(work.join("a.jpg").exists() && work.join("b.pdf").exists() && !work.join("صور").exists());
        assert_eq!(std::fs::read(work.join("مستندات").join("b.pdf")).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(work);
        let _ = std::fs::remove_dir_all(data);
    }

    #[test]
    fn write_and_delete_are_undone() {
        let data = tmp("data");
        let work = tmp("work");
        let bin = tmp("bin");
        std::env::set_var("NAKHLA_AI_TEST_TRASH", &bin);
        std::fs::write(work.join("note.txt"), "قديم").unwrap();
        let g = tg(&data, &work.to_string_lossy(), "en");
        let p = plan(&g, "write_text_file", &json!({"path": work.join("note.txt"), "content": "جديد"})).unwrap();
        assert_eq!(p["steps"][0]["overwrite"], true);
        run(&data, p["planId"].as_str().unwrap(), "j2").unwrap();
        assert_eq!(std::fs::read_to_string(work.join("note.txt")).unwrap(), "جديد");
        let d = plan(&g, "delete", &json!({"paths": [work.join("note.txt")]})).unwrap();
        run(&data, d["planId"].as_str().unwrap(), "j2").unwrap();
        assert!(!work.join("note.txt").exists() && bin.join("note.txt").exists());
        assert!(plan(&g, "write_text_file", &json!({"path": work.join("x.bat"), "content": "x"})).unwrap_err().starts_with("agent-denied"));
        let u = undo(&data, "j2");
        assert_eq!((u["undone"].as_u64(), u["inRecycleBin"].as_u64()), (Some(1), Some(1)));
        for d in [work, bin, data] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn reads_lists_finds_and_dedupes() {
        let data = tmp("data");
        let work = tmp("work");
        let big = vec![7u8; 4096];
        std::fs::write(work.join("one.bin"), &big).unwrap();
        std::fs::create_dir_all(work.join("sub")).unwrap();
        std::fs::write(work.join("sub").join("two.bin"), &big).unwrap();
        std::fs::write(work.join("تقرير.md"), "\u{feff}# عنوان").unwrap();
        let g = tg(&data, &work.to_string_lossy(), "ar");
        let l = read(&g, "list_folder", &json!({"path": work})).unwrap();
        assert_eq!((l["total"].as_u64(), l["folders"].as_u64()), (Some(3), Some(1)));
        let f = read(&g, "find_files", &json!({"query": "تقرير"})).unwrap();
        assert_eq!(f["found"], 1);
        let r = read(&g, "read_file", &json!({"path": work.join("تقرير.md")})).unwrap();
        assert_eq!(r["text"], "# عنوان");
        let d = read(&g, "find_duplicates", &json!({"folder": work})).unwrap();
        assert_eq!((d["groups"].as_u64(), d["wasted_bytes"].as_u64()), (Some(1), Some(4096)));
        assert!(read(&g, "open", &json!({"path": work.join("x.exe")})).is_err(), "nothing to open, never run");
        let _ = std::fs::remove_dir_all(work);
        let _ = std::fs::remove_dir_all(data);
    }

    #[test]
    fn apps_by_name_and_sound() {
        let list: Vec<PathBuf> = ["Brave.lnk", "Brave Uninstall.lnk", "Discord.lnk", "Steam.lnk", "Google Chrome.lnk"].iter().map(|n| PathBuf::from(format!(r"C:\sm\{n}"))).collect();
        assert_eq!(stem(&pick_app(&list, "متصفح بريف").unwrap()), "Brave");
        assert_eq!(stem(&pick_app(&list, "ديسكورد").unwrap()), "Discord");
        assert_eq!(stem(&pick_app(&list, "كروم").unwrap()), "Google Chrome");
        assert_eq!(stem(&pick_app(&list, "steam").unwrap()), "Steam");
        assert!(pick_app(&list, "photoshop").is_none());
        assert_eq!(skeleton("Discord"), skeleton("ديسكورد"));
    }

    #[test]
    fn dates_and_pdf() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(days_from_civil(2026, 12, 20)), (2026, 12, 20));
        assert_eq!(parse_day("2026-02-01"), Some(days_from_civil(2026, 2, 1) * 86_400_000));
        assert_eq!(stamp(86_400_000 + 3_660_000), "1970-01-02 01:01");
        let work = tmp("pdf");
        // A 2×1 PNG (red, half-transparent blue).
        let mut png_bytes = vec![];
        {
            let mut e = png::Encoder::new(&mut png_bytes, 2, 1);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            e.write_header().unwrap().write_image_data(&[255, 0, 0, 255, 0, 0, 255, 128]).unwrap();
        }
        std::fs::write(work.join("a.png"), &png_bytes).unwrap();
        let pdf = images_pdf(&[work.join("a.png"), work.join("a.png")]).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.starts_with("%PDF-1.4") && text.contains("/Count 2") && text.trim_end().ends_with("%%EOF"));
        assert!(images_pdf(&[work.join("missing.png")]).is_err());
        let _ = std::fs::remove_dir_all(work);
    }
}
