//! "مكتبتي" (knowledge library), ported from the Electron app's knowledge.js with the same
//! index format (<data>/knowledge/index.json: folders, files → passages with base64 f32 vectors),
//! so the old index is reused as is. Passages are embedded by a second, short-lived llama-server
//! running Qwen3-Embedding-0.6B (Apache-2.0) with `--embedding --pooling last`; queries are written
//! as "Instruct: <task>\nQuery:<question>". Text comes from the page (docs.js reads PDF/Word/text),
//! so the app has one document reader.

use base64::Engine as _;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

pub const EMBED_REPO: &str = "Qwen/Qwen3-Embedding-0.6B-GGUF";
pub const EMBED_QUANT: &str = "Q8_0";
const QUERY_TASK: &str = "Given a question, retrieve passages from the user's documents that answer it";
pub const CHUNK_CHARS: usize = 1200;
const CHUNK_OVERLAP: usize = 200;
const BATCH: usize = 16;
const MAX_FILES: usize = 8000;
pub const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
const MAX_DEPTH: u32 = 8;
const MIN_SCORE: f32 = 0.35;
const SCORE_GAP: f32 = 0.12;
const EXT: [&str; 46] = ["pdf", "docx", "txt", "text", "md", "markdown", "csv", "tsv", "json", "jsonl", "xml", "yml", "yaml", "ini", "toml", "log", "html", "htm", "css", "js", "mjs", "cjs", "jsx", "ts", "tsx", "py", "java", "c", "h", "cc", "cpp", "hpp", "cs", "go", "rs", "rb", "php", "sql", "sh", "ps1", "bat", "kt", "swift", "dart", "lua", "tex"];

pub fn index_file(data: &Path) -> PathBuf {
    data.join("knowledge").join("index.json")
}

pub fn load(data: &Path) -> Value {
    let v: Value = crate::util::read_json(&index_file(data));
    if v["folders"].is_array() && v["files"].is_object() {
        v
    } else {
        json!({"version": 1, "folders": [], "files": {}})
    }
}

pub fn save(data: &Path, idx: &Value) {
    let _ = crate::util::write_json(&index_file(data), idx);
}

/// Paragraph-aware pieces of about CHUNK_CHARS characters, overlapping a little (same as Electron).
pub fn chunk(text: &str) -> Vec<String> {
    let clean: Vec<char> = text.replace('\r', "").trim().chars().collect();
    let s: String = clean.iter().collect();
    let chars: Vec<char> = s.chars().collect();
    let n = chars.len();
    let mut out = vec![];
    let mut start = 0usize;
    let rfind = |pat: &[char], end: usize, start: usize| -> Option<usize> {
        if end < pat.len() {
            return None;
        }
        (start..=end - pat.len()).rev().find(|&i| chars[i..i + pat.len()] == *pat)
    };
    while start < n {
        let mut end = (start + CHUNK_CHARS).min(n);
        if end < n {
            let lo = start + CHUNK_CHARS / 2;
            let cut = [rfind(&['\n', '\n'], end, start), rfind(&['\n'], end, start), rfind(&['.', ' '], end, start)].into_iter().flatten().find(|&p| p > lo);
            if let Some(c) = cut {
                end = c + 1;
            }
        }
        let piece: String = chars[start..end].iter().collect::<String>().trim().to_string();
        if !piece.is_empty() {
            out.push(piece);
        }
        if end >= n {
            break;
        }
        start = end.saturating_sub(CHUNK_OVERLAP).max(start + 1);
    }
    out
}

pub fn wanted(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| EXT.contains(&e.to_ascii_lowercase().as_str()))
}

pub fn list_files(folder: &Path) -> Vec<PathBuf> {
    fn walk(d: &Path, depth: u32, out: &mut Vec<PathBuf>) {
        if depth > MAX_DEPTH || out.len() >= MAX_FILES {
            return;
        }
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            let p = e.path();
            if p.is_dir() {
                walk(&p, depth + 1, out);
            } else if wanted(&name) {
                out.push(p);
            }
            if out.len() >= MAX_FILES {
                return;
            }
        }
    }
    let mut out = vec![];
    walk(folder, 0, &mut out);
    out
}

fn mtime_ms(p: &Path) -> Option<f64> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(m.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64() * 1000.0)
}

pub fn status(data: &Path) -> Value {
    let idx = load(data);
    let files = idx["files"].as_object().cloned().unwrap_or_default();
    json!({
        "folders": idx["folders"], "files": files.len(),
        "chunks": files.values().map(|f| f["chunks"].as_array().map(|c| c.len()).unwrap_or(0)).sum::<usize>(),
        "failed": files.values().filter(|f| f["error"].is_string()).count(), "updatedAt": idx["updatedAt"],
        "list": files.iter().map(|(k, f)| json!({"file": k, "name": Path::new(k).file_name().map(|n| n.to_string_lossy().into_owned()), "chunks": f["chunks"].as_array().map(|c| c.len()).unwrap_or(0), "error": f["error"]})).collect::<Vec<_>>(),
    })
}

/// Files to read: new or changed (size / modification time) in the folders; forgets deleted ones.
pub fn plan(data: &Path) -> Vec<Value> {
    let mut idx = load(data);
    let folders: Vec<PathBuf> = idx["folders"].as_array().into_iter().flatten().filter_map(|f| f.as_str()).map(PathBuf::from).collect();
    let all: Vec<PathBuf> = folders.iter().flat_map(|f| list_files(f)).collect();
    let keep: std::collections::HashSet<String> = all.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    if let Some(files) = idx["files"].as_object_mut() {
        files.retain(|k, _| keep.contains(k));
    }
    save(data, &idx);
    all.into_iter()
        .filter_map(|p| {
            let size = std::fs::metadata(&p).ok()?.len();
            let mt = mtime_ms(&p)?;
            let known = &idx["files"][p.to_string_lossy().as_ref()];
            let same = known["size"].as_u64() == Some(size) && known["mtime"].as_f64().is_some_and(|k| (k - mt).abs() < 1.0);
            (size <= MAX_FILE_BYTES && !same).then(|| json!({"path": p, "size": size, "mtime": mt}))
        })
        .collect()
}

/// A file inside one of the library folders (the only files the page may ask to read).
pub fn inside_folders(data: &Path, file: &Path) -> bool {
    let idx = load(data);
    let f = file.to_string_lossy().to_lowercase();
    idx["folders"].as_array().into_iter().flatten().filter_map(|d| d.as_str()).any(|d| f.starts_with(&format!("{}{}", d.trim_end_matches(['\\', '/']).to_lowercase(), std::path::MAIN_SEPARATOR)))
}

pub fn to_b64(v: &[f32]) -> String {
    let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub fn from_b64(s: &str) -> Vec<f32> {
    base64::engine::general_purpose::STANDARD.decode(s).map(|b| b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()).unwrap_or_default()
}

pub fn normalize(v: &[f64]) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-12);
    v.iter().map(|x| (x / n) as f32).collect()
}

/// The embedding server: started when needed, stopped after a question or an indexing run.
pub struct Embedder {
    inner: Mutex<Option<(std::process::Child, u16, String)>>,
}

impl Default for Embedder {
    fn default() -> Self {
        Embedder { inner: Mutex::new(None) }
    }
}

impl Embedder {
    pub fn embed(&self, exe: &Path, model: &Path, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        let mut g = self.inner.lock().unwrap();
        let alive = g.as_mut().is_some_and(|(c, _, _)| matches!(c.try_wait(), Ok(None)));
        if !alive {
            let port = crate::util::free_port();
            let key = crate::util::random_hex(48);
            let mut cmd = crate::util::hidden(exe);
            cmd.args(["-m"]).arg(model).args(["--embedding", "--pooling", "last", "-c", "8192", "-ub", "8192", "--host", "127.0.0.1", "--port", &port.to_string(), "--no-webui"]);
            cmd.env("LLAMA_API_KEY", &key).current_dir(exe.parent().unwrap_or(Path::new("."))).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            let mut child = cmd.spawn().map_err(|e| format!("kb-engine-failed: {e}"))?;
            let t0 = std::time::Instant::now();
            loop {
                if !matches!(child.try_wait(), Ok(None)) {
                    return Err("kb-engine-failed: exited".into());
                }
                if crate::util::probe(&format!("http://127.0.0.1:{port}/health"), None).0 == 200 {
                    break;
                }
                if t0.elapsed() > Duration::from_secs(180) {
                    crate::util::kill_child(&mut child);
                    return Err("kb-engine-failed: timeout".into());
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            *g = Some((child, port, key));
        }
        let (_, port, key) = g.as_ref().unwrap();
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(600)).build();
        let r: Value = agent.post(&format!("http://127.0.0.1:{port}/v1/embeddings")).set("Authorization", &format!("Bearer {key}")).send_json(json!({"input": texts})).map_err(|e| format!("kb-engine-failed: {e}"))?.into_json().map_err(|e| e.to_string())?;
        let mut data: Vec<&Value> = r["data"].as_array().ok_or("kb-engine-failed: no data")?.iter().collect();
        data.sort_by_key(|d| d["index"].as_u64().unwrap_or(0));
        Ok(data.iter().map(|d| normalize(&d["embedding"].as_array().map(|a| a.iter().filter_map(|x| x.as_f64()).collect::<Vec<_>>()).unwrap_or_default())).collect())
    }

    pub fn stop(&self) {
        if let Some((mut c, _, _)) = self.inner.lock().unwrap().take() {
            crate::util::kill_child(&mut c);
        }
    }
}

/// Splits, embeds and stores one file's text.
pub fn add_text(data: &Path, emb: &Embedder, exe: &Path, model: &Path, file: &str, size: u64, mtime: f64, text: &str) -> Result<usize, String> {
    let pieces = chunk(text);
    let mut vecs = vec![];
    for b in pieces.chunks(BATCH) {
        vecs.extend(emb.embed(exe, model, b)?);
    }
    let mut idx = load(data);
    idx["files"][file] = json!({"mtime": mtime, "size": size, "chunks": pieces.iter().zip(vecs.iter()).map(|(t, v)| json!({"text": t, "vec": to_b64(v)})).collect::<Vec<_>>()});
    idx["updatedAt"] = json!(crate::util::now_ms());
    save(data, &idx);
    Ok(pieces.len())
}

pub fn mark_error(data: &Path, file: &str, size: u64, mtime: f64, code: &str) {
    let mut idx = load(data);
    idx["files"][file] = json!({"mtime": mtime, "size": size, "chunks": [], "error": code});
    save(data, &idx);
}

/// Passages closest to the question, best first; far-below-best matches are dropped (Electron's thresholds).
pub fn rank(idx: &Value, q: &[f32], limit: usize) -> Vec<Value> {
    let mut scored: Vec<(f32, String, String)> = vec![];
    for (file, f) in idx["files"].as_object().into_iter().flatten() {
        for c in f["chunks"].as_array().into_iter().flatten() {
            let v = from_b64(c["vec"].as_str().unwrap_or(""));
            let s: f32 = v.iter().zip(q).map(|(a, b)| a * b).sum();
            scored.push((s, file.clone(), c["text"].as_str().unwrap_or("").to_string()));
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let Some(best) = scored.first().map(|s| s.0) else { return vec![] };
    scored.into_iter().filter(|s| s.0 >= MIN_SCORE && s.0 >= best - SCORE_GAP).take(limit).map(|(score, file, text)| {
        json!({"file": file, "name": Path::new(&file).file_name().map(|n| n.to_string_lossy().into_owned()), "text": text, "score": score})
    }).collect()
}

pub fn query_text(q: &str) -> String {
    format!("Instruct: {QUERY_TASK}\nQuery:{}", q.chars().take(4000).collect::<String>())
}

/// The embedding model file: in any models folder (ours, or the Electron app's HF cache).
pub fn find_model(dirs: &[PathBuf]) -> Option<PathBuf> {
    fn walk(d: &Path, depth: u32) -> Option<PathBuf> {
        if depth > 6 {
            return None;
        }
        for e in std::fs::read_dir(d).ok()?.flatten() {
            let p = e.path();
            let n = e.file_name().to_string_lossy().to_lowercase();
            if p.is_dir() {
                if n != "blobs" {
                    if let Some(f) = walk(&p, depth + 1) {
                        return Some(f);
                    }
                }
            } else if n.starts_with("qwen3-embedding-0.6b") && n.ends_with("q8_0.gguf") {
                return Some(p);
            }
        }
        None
    }
    dirs.iter().find_map(|d| walk(d, 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chunks_overlap_and_cover() {
        let para = "جملة عربية قصيرة للاختبار. ".repeat(120);
        let c = chunk(&para);
        assert!(c.len() >= 2);
        assert!(c.iter().all(|p| p.chars().count() <= CHUNK_CHARS + 1));
        assert!(chunk("").is_empty());
        assert_eq!(chunk("short"), vec!["short".to_string()]);
    }
    #[test]
    fn vectors_roundtrip_and_rank() {
        let v = normalize(&[3.0, 4.0]);
        assert!((v[0] - 0.6).abs() < 1e-6);
        assert_eq!(from_b64(&to_b64(&v)), v);
        let idx = json!({"folders": [], "files": {
            "C:\\d\\a.txt": {"chunks": [{"text": "match", "vec": to_b64(&normalize(&[1.0, 0.0]))}]},
            "C:\\d\\b.txt": {"chunks": [{"text": "other", "vec": to_b64(&normalize(&[0.0, 1.0]))}]}
        }});
        let r = rank(&idx, &normalize(&[0.9, 0.1]), 5);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0]["text"], "match");
        assert_eq!(r[0]["name"], "a.txt");
    }
    #[test]
    fn plan_reads_new_files_only_in_folders() {
        let d = std::env::temp_dir().join(format!("nakhla-kb-{}", crate::util::now_ms()));
        let docs = d.join("docs");
        std::fs::create_dir_all(docs.join("sub")).unwrap();
        std::fs::write(docs.join("a.txt"), "x").unwrap();
        std::fs::write(docs.join("sub/b.pdf"), "x").unwrap();
        std::fs::write(docs.join("c.exe"), "x").unwrap();
        let mut idx = load(&d);
        idx["folders"] = json!([docs]);
        save(&d, &idx);
        assert_eq!(plan(&d).len(), 2);
        assert!(inside_folders(&d, &docs.join("sub/b.pdf")));
        assert!(!inside_folders(&d, &d.join("secret.txt")));
        let p = plan(&d);
        mark_error(&d, p[0]["path"].as_str().unwrap(), p[0]["size"].as_u64().unwrap(), p[0]["mtime"].as_f64().unwrap(), "file-no-text");
        assert_eq!(plan(&d).len(), 1, "an unchanged file is not read again");
        let _ = std::fs::remove_dir_all(d);
    }
}
