//! The programming page's editor (port of the Electron app's vscode.js): the full VS Code as
//! VSCodium (MIT, github.com/VSCodium/vscodium), run on this computer as a local web server
//! ("vscodium-reh-web") and shown in a second webview inside the app window (studio.rs).
//! - Downloaded on first use after the user agrees, from VSCodium's GitHub releases, checked by its
//!   sha256 (GitHub digest or the .sha256 file). A copy the Electron app already installed is used
//!   in place (read only: its own data and extensions stay in our folder).
//! - Started with fixed arguments: 127.0.0.1 only, a random connection token kept in a file (not on
//!   the command line), telemetry off, its own data and extension folders inside the app's data.
//! - It is a real editor: its terminal and extensions run with the user's rights. The page says so
//!   before the download.
//! - The AI: the Continue extension (Apache-2.0, Open VSX "Continue.continue") talks to the model
//!   through the app's local OpenAI-compatible API. Its settings live in our folder
//!   (CONTINUE_GLOBAL_DIR), not in ~/.continue.

use serde_json::{json, Map, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const RELEASES_API: &str = "https://api.github.com/repos/VSCodium/vscodium/releases?per_page=5";
const NODE_EXE: &str = if cfg!(windows) { "node.exe" } else { "node" };
pub const AI_EXTENSION: &str = "Continue.continue";

pub fn root(data: &Path) -> PathBuf {
    data.join("vscode")
}
fn data_dir(data: &Path) -> PathBuf {
    root(data).join("data")
}
fn ext_dir(data: &Path) -> PathBuf {
    root(data).join("extensions")
}
pub fn continue_dir(data: &Path) -> PathBuf {
    root(data).join("continue")
}

/// Documents\Nakhla Projects ("Blazma Projects" from before the rename is kept when it is there).
/// `NAKHLA_AI_PROJECTS` replaces it in tests.
pub fn projects_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("NAKHLA_AI_PROJECTS") {
        return PathBuf::from(p);
    }
    let docs = dirs::document_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Documents"));
    let old = docs.join("Blazma Projects");
    if old.is_dir() {
        old
    } else {
        docs.join("Nakhla Projects")
    }
}

/// The folder that has out/server-main.js and node.exe (archives may or may not wrap it).
pub fn find_server_root(dir: &Path, depth: u32) -> Option<PathBuf> {
    if dir.join("out").join("server-main.js").is_file() && dir.join(NODE_EXE).is_file() {
        return Some(dir.to_path_buf());
    }
    if depth == 0 {
        return None;
    }
    let mut subs: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    subs.sort();
    subs.iter().find_map(|d| find_server_root(d, depth - 1))
}

/// Version folders, newest first ("1.135.06055" > "1.99.1"), skipping unfinished ones.
fn newest_in(bin: &Path) -> Option<PathBuf> {
    let mut v: Vec<String> = std::fs::read_dir(bin).ok()?.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| !n.ends_with(".partial")).collect();
    let key = |s: &String| s.split(|c: char| !c.is_ascii_digit()).filter(|x| !x.is_empty()).map(|x| x.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    v.sort_by_key(|s| std::cmp::Reverse(key(s)));
    v.iter().find_map(|n| find_server_root(&bin.join(n), 2))
}

pub fn installed_root(data: &Path) -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("NAKHLA_AI_VSCODE_DIR") {
        return find_server_root(Path::new(&d), 2);
    }
    newest_in(&root(data).join("bin")).or_else(|| crate::voice::old_roots().iter().find_map(|r| newest_in(&r.join("vscode").join("bin"))))
}

fn version(dir: &Path) -> Option<String> {
    let p: Value = crate::util::read_json(&dir.join("product.json"));
    let k: Value = crate::util::read_json(&dir.join("package.json"));
    p["release"].as_str().or(k["version"].as_str()).map(String::from)
}

pub fn ai_installed(data: &Path) -> bool {
    std::fs::read_dir(ext_dir(data)).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().to_lowercase().starts_with("continue.continue-"))
}

pub fn status(data: &Path) -> Value {
    let dir = installed_root(data);
    json!({
        "installed": dir.is_some(),
        "version": dir.as_deref().and_then(version),
        "reused": dir.as_ref().is_some_and(|d| !d.starts_with(data)),
        "running": server().running(),
        "projects": projects_dir(),
        "ai": ai_installed(data),
    })
}

// ---------- install ----------

pub struct Release {
    pub tag: String,
    pub name: String,
    pub url: String,
    pub size: Option<u64>,
    pub sha256: Option<String>,
    pub sum_url: Option<String>,
}

fn asset_ok(name: &str) -> bool {
    let Some(v) = name.strip_prefix("vscodium-reh-web-win32-x64-").and_then(|r| r.strip_suffix(".tar.gz")) else { return false };
    !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.')
}

/// The newest release (not draft/prerelease) that has the Windows web server build.
pub fn pick_release(releases: &Value) -> Option<Release> {
    releases.as_array()?.iter().filter(|r| r["draft"] != json!(true) && r["prerelease"] != json!(true)).find_map(|r| {
        let assets = r["assets"].as_array()?;
        let a = assets.iter().find(|a| a["name"].as_str().is_some_and(asset_ok))?;
        let name = a["name"].as_str()?.to_string();
        let sum_url = assets.iter().find(|x| x["name"].as_str() == Some(&format!("{name}.sha256"))).and_then(|x| x["browser_download_url"].as_str()).map(String::from);
        Some(Release { tag: r["tag_name"].as_str().unwrap_or("vscodium").into(), url: a["browser_download_url"].as_str()?.into(), size: a["size"].as_u64(), sha256: crate::engines::digest_sha(a), sum_url, name })
    })
}

fn find_release() -> Result<Release, String> {
    let rels = crate::util::get_json(RELEASES_API).map_err(|e| format!("vscode-install: {e}"))?;
    let mut rel = pick_release(&rels).ok_or("vscode-install: no server build in recent releases")?;
    if rel.sha256.is_none() {
        if let Some(u) = &rel.sum_url {
            let text = crate::util::agent().get(u).call().ok().and_then(|r| r.into_string().ok()).unwrap_or_default();
            rel.sha256 = text.split_whitespace().next().filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit())).map(|h| h.to_lowercase());
        }
    }
    if rel.sha256.is_none() {
        return Err("vscode-install: no checksum published".into());
    }
    Ok(rel)
}

pub fn plan() -> Result<Value, String> {
    let r = find_release()?;
    Ok(json!({"version": r.tag, "bytes": r.size}))
}

/// Unpacks a .tar.gz into `dest`; entries that would leave it are refused.
pub fn untar_gz(archive: &Path, dest: &Path) -> Result<(), String> {
    let f = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut a = tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(f)));
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    for e in a.entries().map_err(|e| e.to_string())? {
        let mut e = e.map_err(|e| e.to_string())?;
        // unpack_in refuses ".." and absolute paths (returns false).
        if !e.unpack_in(dest).map_err(|e| e.to_string())? {
            return Err("unsafe path in archive".into());
        }
    }
    Ok(())
}

/// `progress(stage, done, total)`, stage "download" | "extract".
pub fn install(data: &Path, cancel: &AtomicBool, mut progress: impl FnMut(&str, u64, u64)) -> Result<Value, String> {
    let rel = find_release()?;
    let file = root(data).join("downloads").join(&rel.name);
    crate::download::download(&rel.url, &file, rel.size, rel.sha256.as_deref(), cancel, |d, t| progress("download", d, t)).map_err(|e| format!("vscode-install: {e}"))?;
    progress("extract", 0, 0);
    // Unpacked next to its final place and renamed when complete, so an interrupted extraction is
    // never taken for an installed copy.
    let tag: String = rel.tag.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' }).collect();
    let target = root(data).join("bin").join(&tag);
    let temp = root(data).join("bin").join(format!("{tag}.partial"));
    let _ = std::fs::remove_dir_all(&temp);
    if let Err(e) = untar_gz(&file, &temp) {
        let _ = std::fs::remove_dir_all(&temp);
        return Err(format!("vscode-install: {e}"));
    }
    if find_server_root(&temp, 2).is_none() {
        let _ = std::fs::remove_dir_all(&temp);
        return Err("vscode-install: server not found in the archive".into());
    }
    let _ = std::fs::remove_dir_all(&target);
    std::fs::rename(&temp, &target).map_err(|e| format!("vscode-install: {e}"))?;
    let _ = std::fs::remove_file(&file);
    Ok(status(data))
}

// ---------- the server ----------

struct Running {
    child: Child,
    port: u16,
    token: String,
}

pub struct Server {
    cur: Mutex<Option<Running>>,
    start: Mutex<()>,
}

pub fn server() -> &'static Server {
    static S: OnceLock<Server> = OnceLock::new();
    S.get_or_init(|| Server { cur: Mutex::new(None), start: Mutex::new(()) })
}

/// The page address for a folder ("folder" tells the web workbench what to open; the token is
/// exchanged for a cookie on the first load).
pub fn url_for(port: u16, token: &str, folder: Option<&Path>) -> String {
    let mut u = format!("http://127.0.0.1:{port}/?tkn={token}");
    if let Some(f) = folder {
        let f = f.to_string_lossy().replace('\\', "/");
        let f = if f.starts_with('/') { f } else { format!("/{f}") };
        u.push_str("&folder=");
        u.push_str(&enc(&f));
    }
    u
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~/:".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The folder open in the editor (from its address): "/C:/x/y" → "C:\x\y".
pub fn folder_of(url: &str) -> Option<String> {
    let q = url.split_once('?')?.1;
    let f = q.split('&').find_map(|p| p.strip_prefix("folder="))?;
    let f = dec(f);
    let f = f.strip_prefix('/').filter(|r| r.as_bytes().get(1) == Some(&b':')).map(String::from).unwrap_or(f);
    Some(if cfg!(windows) { f.replace('/', "\\") } else { f })
}

impl Server {
    pub fn running(&self) -> bool {
        self.cur.lock().unwrap().as_mut().is_some_and(|r| matches!(r.child.try_wait(), Ok(None)))
    }

    pub fn base(&self) -> Option<String> {
        self.cur.lock().unwrap().as_ref().map(|r| format!("http://127.0.0.1:{}", r.port))
    }

    /// The running server's (port, token), started when needed (one start at a time).
    pub fn ensure(&self, data: &Path, dark: bool) -> Result<(u16, String), String> {
        let _one = self.start.lock().unwrap();
        if self.running() {
            let g = self.cur.lock().unwrap();
            let r = g.as_ref().unwrap();
            return Ok((r.port, r.token.clone()));
        }
        self.stop();
        let dir = installed_root(data).ok_or("vscode-missing")?;
        for d in [data_dir(data), ext_dir(data), continue_dir(data)] {
            std::fs::create_dir_all(&d).map_err(|e| format!("vscode-failed: {e}"))?;
        }
        sync_machine_settings(data, dark);
        // Same port as last time when free: the editor's origin, and with it its webviews' origins
        // (Continue keeps its "onboarding done" there), stay the same.
        let port = crate::util::sticky_port(&root(data).join("port"));
        let token = crate::util::random_hex(48);
        let token_file = root(data).join("connection-token");
        std::fs::write(&token_file, &token).map_err(|e| format!("vscode-failed: {e}"))?;
        // The editor's page may frame the webview host pages from the app's own server (webhost.rs).
        let preload = root(data).join("nakhla-preload.cjs");
        std::fs::write(&preload, crate::webhost::SERVER_PRELOAD).map_err(|e| format!("vscode-failed: {e}"))?;
        let mut cmd = crate::util::hidden(dir.join(NODE_EXE));
        cmd.arg("--require").arg(&preload)
            .arg(dir.join("out").join("server-main.js"))
            .args(["--host", "127.0.0.1", "--port", &port.to_string(), "--connection-token-file"])
            .arg(&token_file)
            .args(["--accept-server-license-terms", "--telemetry-level", "off"])
            // No "Restricted Mode": it turned off Continue and most of the editor until "Trust" was
            // clicked. The folders are the user's own projects; the terminal runs their commands anyway.
            .arg("--disable-workspace-trust")
            .arg("--server-data-dir").arg(data_dir(data))
            .arg("--extensions-dir").arg(ext_dir(data))
            .env("CONTINUE_GLOBAL_DIR", continue_dir(data))
            .current_dir(&dir)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("vscode-failed: {e}"))?;
        let log = Arc::new(Mutex::new(String::new()));
        if let Some(mut err) = child.stderr.take() {
            let log = log.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = err.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let mut l = log.lock().unwrap();
                    l.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if l.len() > 8000 {
                        let cut = (l.len() - 4000..l.len()).find(|i| l.is_char_boundary(*i)).unwrap_or(l.len());
                        *l = l[cut..].to_string();
                    }
                }
            });
        }
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(120) {
            if !matches!(child.try_wait(), Ok(None)) {
                let l = log.lock().unwrap();
                let tail: String = l.chars().rev().take(800).collect::<Vec<_>>().into_iter().rev().collect();
                return Err(format!("vscode-failed: {tail}"));
            }
            if crate::util::probe(&format!("http://127.0.0.1:{port}/version"), None).0 != 0 {
                *self.cur.lock().unwrap() = Some(Running { child, port, token: token.clone() });
                return Ok((port, token));
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        crate::util::kill_child(&mut child);
        Err("vscode-failed: timeout".into())
    }

    /// The whole process tree: its terminals and helpers too.
    pub fn stop(&self) {
        if let Some(mut r) = self.cur.lock().unwrap().take() {
            crate::util::kill_child(&mut r.child);
        }
    }
}

// ---------- folders ----------

/// Code from the chat ("open in VS Code"): saved as a file in its own folder.
pub fn save_snippet(code: &str, lang: &str, ui_lang: &str, title: Option<&str>) -> Result<PathBuf, String> {
    let ext = match lang.to_lowercase().as_str() {
        "html" | "htm" => "html",
        "css" => "css",
        "js" | "javascript" => "js",
        "ts" | "typescript" => "ts",
        "python" | "py" => "py",
        "json" => "json",
        "md" | "markdown" => "md",
        "rust" | "rs" => "rs",
        "c" => "c",
        "cpp" | "c++" => "cpp",
        "cs" | "csharp" => "cs",
        "java" => "java",
        "go" => "go",
        "sh" | "bash" => "sh",
        "ps1" | "powershell" => "ps1",
        "sql" => "sql",
        _ => "txt",
    };
    let from_chat = if ui_lang == "en" { "From chat" } else { "من المحادثة" };
    // Named after the chat ("حاسبة الفواتير"), a number added when taken; the time when untitled.
    let base = title.map(folder_name).filter(|t| !t.is_empty()).unwrap_or_else(chrono_stamp);
    let parent = projects_dir().join(from_chat);
    let mut dir = parent.join(&base);
    for n in 2..1000 {
        if !dir.exists() {
            break;
        }
        dir = parent.join(format!("{base} ({n})"));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("file-write: {e}"))?;
    let name = if ext == "html" { "index.html".to_string() } else { format!("main.{ext}") };
    std::fs::write(dir.join(name), code).map_err(|e| format!("file-write: {e}"))?;
    Ok(dir)
}

/// A chat title as a Windows folder name: no reserved characters, no trailing dots/spaces, short.
pub fn folder_name(t: &str) -> String {
    let s: String = t.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { ' ' } else { c }).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s: String = s.chars().take(60).collect();
    let s = s.trim_end_matches(['.', ' ']).to_string();
    let upper = s.to_ascii_uppercase();
    let stem = upper.split('.').next().unwrap_or("");
    if ["CON", "PRN", "AUX", "NUL"].contains(&stem) || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4) {
        return format!("_{s}");
    }
    s
}

/// yyyyMMddHHmmss in UTC (folder names only need to sort and not collide).
fn chrono_stamp() -> String {
    let s = crate::util::now_ms() / 1000;
    let (days, rem) = (s / 86400, s % 86400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}{:02}{:02}{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

// ---------- VS Code settings ----------

const DARK: [(&str, &str); 29] = [
    ("editor.background", "#0b0b0c"), ("editorGutter.background", "#0b0b0c"), ("sideBar.background", "#141416"),
    ("sideBarSectionHeader.background", "#141416"), ("activityBar.background", "#141416"), ("activityBar.activeBorder", "#f5c518"),
    ("activityBarBadge.background", "#f5c518"), ("activityBarBadge.foreground", "#0b0b0c"), ("titleBar.activeBackground", "#0b0b0c"),
    ("titleBar.inactiveBackground", "#0b0b0c"), ("statusBar.background", "#141416"), ("statusBar.border", "#2b2b2f"),
    ("statusBarItem.remoteBackground", "#f5c518"), ("statusBarItem.remoteForeground", "#0b0b0c"), ("panel.background", "#0b0b0c"),
    ("panel.border", "#2b2b2f"), ("terminal.background", "#0b0b0c"), ("tab.activeBackground", "#0b0b0c"),
    ("tab.inactiveBackground", "#141416"), ("tab.activeBorderTop", "#f5c518"), ("editorGroupHeader.tabsBackground", "#141416"),
    ("focusBorder", "#f5c51899"), ("button.background", "#f5c518"), ("button.foreground", "#0b0b0c"),
    ("button.hoverBackground", "#ffd43b"), ("progressBar.background", "#f5c518"), ("textLink.foreground", "#f5c518"),
    ("list.activeSelectionBackground", "#f5c51833"), ("list.inactiveSelectionBackground", "#f5c51822"),
];
const LIGHT: [(&str, &str); 8] = [
    ("activityBar.activeBorder", "#f5c518"), ("activityBarBadge.background", "#f5c518"), ("tab.activeBorderTop", "#f5c518"),
    ("focusBorder", "#f5c51899"), ("button.background", "#f5c518"), ("button.foreground", "#0b0b0c"),
    ("progressBar.background", "#f5c518"), ("statusBarItem.remoteBackground", "#f5c518"),
];

pub fn wanted_settings(dark: bool) -> Map<String, Value> {
    let colors: Map<String, Value> = if dark { DARK.iter() } else { LIGHT.iter() }.map(|(k, v)| (k.to_string(), json!(v))).collect();
    let mut m = Map::new();
    m.insert("workbench.colorTheme".into(), json!(if dark { "Dark Modern" } else { "Light Modern" }));
    m.insert("workbench.colorCustomizations".into(), Value::Object(colors));
    m.insert("workbench.startupEditor".into(), json!("none"));
    m.insert("continue.telemetryEnabled".into(), json!(false));
    m
}

/// Merges our wanted values into the file's: a value the user changed since we last wrote it is
/// kept. Returns the new content, or None when nothing changes.
pub fn merge_settings(current: &mut Map<String, Value>, last: &Map<String, Value>, want: &Map<String, Value>) -> bool {
    // VS Code renames its old theme names in the file; the old name we wrote still counts as ours.
    let norm = |v: Option<&Value>| match v.and_then(|v| v.as_str()) {
        Some("Default Dark Modern") => Some(json!("Dark Modern")),
        Some("Default Light Modern") => Some(json!("Light Modern")),
        _ => v.cloned(),
    };
    let mut changed = false;
    for (k, v) in want {
        let cur = norm(current.get(k));
        if (cur.is_none() || cur == norm(last.get(k))) && cur.as_ref() != Some(v) {
            current.insert(k.clone(), v.clone());
            changed = true;
        }
    }
    changed
}

/// The server's "Machine" settings (on top of the user's): colors that follow the app's theme in
/// its yellow, no welcome page, Continue's usage reports off. A file with comments is left alone.
pub fn sync_machine_settings(data: &Path, dark: bool) {
    let file = data_dir(data).join("data").join("Machine").join("settings.json");
    let meta = root(data).join("settings-blazma.json");
    let mut current = match std::fs::read_to_string(&file) {
        Ok(t) if t.trim().is_empty() => Map::new(),
        Ok(t) => match serde_json::from_str::<Value>(&t) {
            Ok(Value::Object(m)) => m,
            _ => return, // edited by hand with comments: not ours to rewrite
        },
        Err(_) => Map::new(),
    };
    let last: Map<String, Value> = match crate::util::read_json::<Value>(&meta) {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    let want = wanted_settings(dark);
    if merge_settings(&mut current, &last, &want) || !file.exists() {
        let _ = crate::util::write_json(&file, &Value::Object(current));
    }
    let _ = crate::util::write_json(&meta, &Value::Object(want));
}

// ---------- the AI in VS Code (Continue) ----------

fn q(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default() // YAML accepts JSON strings
}

fn rule_lines(lang: &str) -> String {
    let rule = if lang == "en" {
        "Answer in the user's language. Keep code, file names and identifiers as they are."
    } else {
        "أجب باللغة العربية دائماً، واترك الكود وأسماء الملفات والمتغيرات كما هي."
    };
    format!("rules:\n  - {}\n", q(rule))
}

pub fn continue_yaml(port: u16, api_key: &str, model_name: &str, lang: &str) -> String {
    let name = format!("Nakhla AI ({})", if model_name.is_empty() { "local" } else { model_name });
    format!(
        "name: Nakhla AI\nversion: 1.0.0\nschema: v1\nmodels:\n  - name: {}\n    provider: openai\n    model: local\n    apiBase: {}\n    apiKey: {}\n    roles:\n      - chat\n      - edit\n      - apply\n{}",
        q(&name), q(&format!("http://127.0.0.1:{port}/v1")), q(api_key), rule_lines(lang)
    )
}

/// Continue's config (packages/config-yaml schema v1): the running model through the app's local
/// API. Written once; later only the port and key are updated in place, so the user's own
/// additions are kept. The meta file name stays "blazma.json" so files written by 1.x are found.
pub fn sync_continue_config(data: &Path, port: u16, api_key: &str, model_name: &str, lang: &str) -> Result<(), String> {
    let dir = continue_dir(data);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("config.yaml");
    let meta_file = dir.join("blazma.json");
    let meta: Value = crate::util::read_json(&meta_file);
    if file.exists() && meta.is_object() {
        let mut text = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
        let add_rule = meta["arabic"] != json!(true) && !text.lines().any(|l| l.starts_with("rules:"));
        let (old_port, old_key) = (meta["port"].as_u64().unwrap_or(0), meta["apiKey"].as_str().unwrap_or(""));
        if old_port == port as u64 && old_key == api_key && !add_rule {
            return Ok(());
        }
        if add_rule {
            text = format!("{}\n{}", text.trim_end(), rule_lines(lang));
        }
        text = text.replace(&format!("http://127.0.0.1:{old_port}/v1"), &format!("http://127.0.0.1:{port}/v1"));
        if !old_key.is_empty() {
            text = text.replace(old_key, api_key);
        }
        std::fs::write(&file, text).map_err(|e| e.to_string())?;
    } else {
        std::fs::write(&file, continue_yaml(port, api_key, model_name, lang)).map_err(|e| e.to_string())?;
    }
    crate::util::write_json(&meta_file, &json!({"port": port, "apiKey": api_key, "arabic": true})).map_err(|e| e.to_string())
}

// Continue's code completion model (coder.rs), kept between two marker comments so it can be
// replaced or removed without touching the rest of the file. The marker id stays
// "blazma-autocomplete" so blocks written by 1.x are found.
const AC_MARK: &str = "  # blazma-autocomplete";
const AC_END: &str = "  # end blazma-autocomplete";

pub fn with_autocomplete(text: &str, server: Option<(u16, &str)>, model: &str, lang: &str) -> String {
    let mut text = text.to_string();
    if let (Some(a), Some(b)) = (text.find(AC_MARK), text.find(AC_END)) {
        if b > a {
            let rest = text[b + AC_END.len()..].trim_start_matches('\r').trim_start_matches('\n').to_string();
            text = format!("{}{}", &text[..a], rest);
        }
    }
    if let Some((port, key)) = server {
        let name = if lang == "en" { "Code completion (Nakhla AI)" } else { "إكمال الكود (Nakhla AI)" };
        let block = format!(
            "{AC_MARK} (managed by Nakhla AI)\n  - name: {}\n    provider: llama.cpp\n    model: {model}\n    apiBase: {}\n    apiKey: {}\n    roles:\n      - autocomplete\n{AC_END}",
            q(name), q(&format!("http://127.0.0.1:{port}/")), q(key)
        );
        if !text.lines().any(|l| l.trim_end() == "models:") {
            text = format!("{}\nmodels:\n", text.trim_end());
        }
        let at = text.lines().scan(0usize, |pos, l| { let start = *pos; *pos += l.len() + 1; Some((start, l)) }).find(|(_, l)| l.trim_end() == "models:").map(|(s, l)| s + l.len()).unwrap_or(text.len());
        text = format!("{}\n{block}{}", &text[..at], &text[at..]);
    }
    text
}

pub fn sync_autocomplete(data: &Path, server: Option<(u16, &str)>, model: &str, lang: &str) -> bool {
    let file = continue_dir(data).join("config.yaml");
    let Ok(text) = std::fs::read_to_string(&file) else { return false };
    std::fs::write(&file, with_autocomplete(&text, server, model, lang)).is_ok()
}

/// Installs Continue from Open VSX with the server's own command line.
pub fn install_ai(data: &Path) -> Result<(), String> {
    let dir = installed_root(data).ok_or("vscode-missing")?;
    if ai_installed(data) {
        return Ok(());
    }
    std::fs::create_dir_all(ext_dir(data)).map_err(|e| e.to_string())?;
    let mut cmd = crate::util::hidden(dir.join(NODE_EXE));
    cmd.arg(dir.join("out").join("server-main.js")).args(["--install-extension", AI_EXTENSION, "--extensions-dir"]).arg(ext_dir(data)).arg("--server-data-dir").arg(data_dir(data)).arg("--accept-server-license-terms").current_dir(&dir);
    let (_, out) = crate::util::run_capture(cmd, Duration::from_secs(600));
    if !ai_installed(data) {
        let tail: String = out.chars().rev().take(800).collect::<Vec<_>>().into_iter().rev().collect();
        return Err(format!("vscode-ai-install: {tail}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_server_build() {
        let rels = json!([
            {"tag_name": "1.200.0", "prerelease": true, "assets": [{"name": "vscodium-reh-web-win32-x64-1.200.0.tar.gz", "browser_download_url": "p"}]},
            {"tag_name": "1.135.06055", "assets": [
                {"name": "VSCodium-x64-1.135.06055.msi", "browser_download_url": "m"},
                {"name": "vscodium-reh-web-win32-x64-1.135.06055.tar.gz", "browser_download_url": "u", "size": 9},
                {"name": "vscodium-reh-web-win32-x64-1.135.06055.tar.gz.sha256", "browser_download_url": "s"}
            ]}
        ]);
        let r = pick_release(&rels).unwrap();
        assert_eq!((r.tag.as_str(), r.url.as_str(), r.size, r.sum_url.as_deref()), ("1.135.06055", "u", Some(9), Some("s")));
        assert!(r.sha256.is_none());
        assert!(!asset_ok("vscodium-reh-web-linux-x64-1.0.tar.gz"));
    }

    #[test]
    fn folder_travels_in_the_address() {
        let u = url_for(5000, "abc", Some(Path::new(r"C:\Users\x\Nakhla Projects")));
        assert_eq!(u, "http://127.0.0.1:5000/?tkn=abc&folder=/C:/Users/x/Nakhla%20Projects");
        let back = folder_of(&u).unwrap();
        assert_eq!(back, if cfg!(windows) { r"C:\Users\x\Nakhla Projects" } else { "C:/Users/x/Nakhla Projects" });
        assert!(folder_of("http://127.0.0.1:5000/?tkn=abc").is_none());
        let ar = url_for(1, "t", Some(Path::new("D:/مشاريع")));
        assert!(folder_of(&ar).unwrap().ends_with("مشاريع"));
    }

    #[test]
    fn user_changes_to_settings_are_kept() {
        let want = wanted_settings(true);
        let mut cur = Map::new();
        assert!(merge_settings(&mut cur, &Map::new(), &want));
        assert_eq!(cur["workbench.colorTheme"], "Dark Modern");
        // The user picked another theme: kept, even when the app turns light.
        cur.insert("workbench.colorTheme".into(), json!("Monokai"));
        let light = wanted_settings(false);
        assert!(merge_settings(&mut cur, &want, &light));
        assert_eq!(cur["workbench.colorTheme"], "Monokai");
        assert!(cur["workbench.colorCustomizations"].get("editor.background").is_none());
        // VS Code's rename of our old value still counts as ours.
        let mut c2 = Map::new();
        c2.insert("workbench.colorTheme".into(), json!("Default Dark Modern"));
        let mut last = Map::new();
        last.insert("workbench.colorTheme".into(), json!("Dark Modern"));
        merge_settings(&mut c2, &last, &light);
        assert_eq!(c2["workbench.colorTheme"], "Light Modern");
    }

    #[test]
    fn continue_config_follows_port_and_key() {
        let d = std::env::temp_dir().join(format!("nakhla-vsc-{}", crate::util::random_hex(6)));
        sync_continue_config(&d, 18080, "bz-aaa", "Qwen", "ar").unwrap();
        let f = continue_dir(&d).join("config.yaml");
        let t = std::fs::read_to_string(&f).unwrap();
        assert!(t.contains("apiBase: \"http://127.0.0.1:18080/v1\"") && t.contains("apiKey: \"bz-aaa\"") && t.contains("rules:"));
        // The user adds something; a new port and key keep it.
        std::fs::write(&f, format!("{t}# mine\n")).unwrap();
        sync_continue_config(&d, 18081, "bz-bbb", "Qwen", "ar").unwrap();
        let t2 = std::fs::read_to_string(&f).unwrap();
        assert!(t2.contains("127.0.0.1:18081/v1") && t2.contains("bz-bbb") && !t2.contains("bz-aaa") && t2.contains("# mine"));
        // Completion block in and out, the rest unchanged.
        assert!(sync_autocomplete(&d, Some((18090, "k1")), "qwen2.5-coder-1.5b", "ar"));
        let t3 = std::fs::read_to_string(&f).unwrap();
        assert!(t3.contains("provider: llama.cpp") && t3.contains("http://127.0.0.1:18090/") && t3.contains("- autocomplete"));
        assert!(serde_yaml_like_ok(&t3));
        sync_autocomplete(&d, None, "", "ar");
        assert_eq!(std::fs::read_to_string(&f).unwrap(), t2);
        let _ = std::fs::remove_dir_all(d);
    }

    // The block sits right under "models:" with the same indentation as the other entries.
    fn serde_yaml_like_ok(t: &str) -> bool {
        let i = t.find("models:\n").unwrap();
        t[i..].starts_with("models:\n  # blazma-autocomplete")
    }

    #[test]
    fn snippet_lands_in_projects() {
        let d = std::env::temp_dir().join(format!("nakhla-proj-{}", crate::util::random_hex(6)));
        std::env::set_var("NAKHLA_AI_PROJECTS", &d);
        let dir = save_snippet("<p>hi</p>", "html", "ar", None).unwrap();
        assert!(dir.join("index.html").is_file() && dir.starts_with(d.join("من المحادثة")));
        let dir2 = save_snippet("print(1)", "python", "en", None).unwrap();
        assert!(dir2.join("main.py").is_file());
        let named = save_snippet("print(1)", "python", "ar", Some("حاسبة الفواتير")).unwrap();
        assert_eq!(named, d.join("من المحادثة").join("حاسبة الفواتير"));
        let again = save_snippet("print(2)", "python", "ar", Some("حاسبة الفواتير")).unwrap();
        assert_eq!(again, d.join("من المحادثة").join("حاسبة الفواتير (2)"));
        assert_eq!(folder_name("a/b: c?. "), "a b c");
        assert_eq!(folder_name("CON"), "_CON");
        std::env::remove_var("NAKHLA_AI_PROJECTS");
        assert_eq!(chrono_stamp().len(), 14);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn finds_the_newest_install() {
        let d = std::env::temp_dir().join(format!("nakhla-vbin-{}", crate::util::random_hex(6)));
        for v in ["1.99.1", "1.135.06055", "1.140.0.partial"] {
            let r = d.join(v).join("inner");
            std::fs::create_dir_all(r.join("out")).unwrap();
            std::fs::write(r.join("out/server-main.js"), "").unwrap();
            std::fs::write(r.join(NODE_EXE), "").unwrap();
        }
        assert!(newest_in(&d).unwrap().to_string_lossy().contains("1.135.06055"));
        let _ = std::fs::remove_dir_all(d);
    }
}
