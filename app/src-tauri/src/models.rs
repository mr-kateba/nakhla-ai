//! Model catalog (the same catalog.json as the Electron app), hardware fit and the
//! recommended model, GGUF files on disk, and downloads from Hugging Face with
//! progress, cancel and resume.

use crate::download::{self, DlError};
use crate::hardware::Hardware;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub const CATALOG_JSON: &str = include_str!("../../../catalog.json");

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModel {
    pub id: String,
    pub name: String,
    pub hf: String,
    pub size_bytes: u64,
    #[serde(default, rename = "minVramMB")]
    pub min_vram_mb: u64,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub note_en: String,
    #[serde(default)]
    pub thinking: bool,
    #[serde(default)]
    pub vision: bool,
    #[serde(default)]
    pub maker: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub featured: Option<bool>,
    #[serde(default)]
    pub sampling: Value,
}

impl CatalogModel {
    /// "unsloth/Qwen3.5-0.8B-GGUF:Q4_K_M" -> ("unsloth/Qwen3.5-0.8B-GGUF", "Q4_K_M")
    pub fn repo_quant(&self) -> (String, String) {
        match self.hf.split_once(':') {
            Some((r, q)) => (r.into(), q.into()),
            None => (self.hf.clone(), "Q4_K_M".into()),
        }
    }
    pub fn folder(&self) -> String {
        self.repo_quant().0.replace('/', "--")
    }
}

pub fn catalog() -> Vec<CatalogModel> {
    let v: Value = serde_json::from_str(CATALOG_JSON).unwrap_or_default();
    serde_json::from_value(v["models"].clone()).unwrap_or_default()
}

/// How a model would run here: "gpu" (all on the card), "mixed" (card + RAM, slower),
/// "no" (too big for this computer).
pub fn fit(m: &CatalogModel, hw: &Hardware) -> &'static str {
    let vram = hw.gpu.as_ref().map(|g| g.vram_mb).unwrap_or(0);
    let size_mb = m.size_bytes / 1_048_576;
    if hw.gpu.is_some() && m.min_vram_mb <= vram {
        return "gpu";
    }
    if hw.gpu.is_none() && m.min_vram_mb == 0 {
        return "gpu"; // the small CPU models: fine without a card
    }
    if size_mb + 1024 < vram + hw.ram_mb / 3 {
        return "mixed";
    }
    "no"
}

/// The model Simple mode suggests: the biggest featured model that fits fully on the card
/// and on the disk; without an NVIDIA card a small one that runs well on the processor.
pub fn recommend<'a>(cat: &'a [CatalogModel], hw: &Hardware) -> Option<&'a CatalogModel> {
    let disk = hw.disk_free_mb.saturating_mul(1_048_576);
    let room = |m: &CatalogModel| disk == 0 || m.size_bytes + 2 * (1 << 30) < disk;
    if let Some(g) = &hw.gpu {
        let best = cat.iter().filter(|m| m.featured == Some(true) && m.min_vram_mb > 0 && m.min_vram_mb <= g.vram_mb && room(m)).max_by_key(|m| m.min_vram_mb);
        if best.is_some() {
            return best;
        }
    }
    let want = if hw.ram_mb >= 12_000 { "qwen3.5-2b" } else { "qwen3.5-0.8b" };
    cat.iter().find(|m| m.id == want && room(m)).or_else(|| cat.iter().filter(|m| room(m)).min_by_key(|m| m.size_bytes))
}

/// A GGUF on disk (mmproj and imatrix files are not models).
#[derive(Serialize, Clone, Debug)]
pub struct LocalFile {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub catalog_id: Option<String>,
    /// The vision projector next to it (mmproj*.gguf), when there is one: the model can read images.
    pub mmproj: Option<String>,
}

/// The real files of each catalog model (scripts/model-files.js): main GGUF part(s) + vision projector.
pub const MODEL_FILES: &str = include_str!("../model-files.json");

pub type FileRef = (String, u64, Option<String>); // path in the repo, size, sha256

pub fn files_of(id: &str) -> Option<(Vec<FileRef>, Option<FileRef>)> {
    let v: Value = serde_json::from_str(MODEL_FILES).ok()?;
    let e = v.get(id)?;
    let f = |x: &Value| -> Option<FileRef> { Some((x["path"].as_str()?.to_string(), x["size"].as_u64()?, x["sha256"].as_str().map(String::from))) };
    let files: Vec<FileRef> = e["files"].as_array()?.iter().filter_map(f).collect();
    if files.is_empty() {
        return None;
    }
    Some((files, f(&e["mmproj"])))
}

/// What the models page shows as the size: the main file(s), the download itself.
pub fn main_size(m: &CatalogModel) -> u64 {
    files_of(&m.id).map(|(f, _)| f.iter().map(|x| x.1).sum()).unwrap_or(m.size_bytes)
}

fn is_model_file(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".gguf") && !n.starts_with("mmproj") && !n.contains("imatrix")
}

/// Walks the models folders (ours, and the Electron app's Hugging Face cache) for GGUF files
/// and matches each to a catalog model by repository folder and quantization.
pub fn scan(dirs: &[PathBuf], cat: &[CatalogModel]) -> Vec<LocalFile> {
    let mut out = vec![];
    for d in dirs {
        walk(d, 0, &mut out);
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out.dedup_by(|a, b| a.path == b.path);
    for f in &mut out {
        f.catalog_id = match_catalog(&f.path, cat);
    }
    out
}

fn walk(d: &Path, depth: u32, out: &mut Vec<LocalFile>) {
    if depth > 6 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(d) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        if ft.is_dir() {
            if name != "blobs" && !name.starts_with('.') {
                walk(&p, depth + 1, out);
            }
        } else if is_model_file(&name) {
            // A split model counts once, by its first part.
            if name.contains("-of-") && !name.contains("-00001-of-") {
                continue;
            }
            // The Hugging Face cache uses links: the file behind the link counts. A link to a deleted
            // file, or a file that is not a GGUF, is not a model on this computer.
            let Some(size) = gguf_size(&p) else { continue };
            let mmproj = std::fs::read_dir(d).ok().and_then(|rd| {
                rd.flatten().map(|x| x.path()).find(|x| {
                    let n = x.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                    n.starts_with("mmproj") && n.ends_with(".gguf")
                })
            });
            out.push(LocalFile { path: p.to_string_lossy().into_owned(), name, size, catalog_id: None, mmproj: mmproj.map(|m| m.to_string_lossy().into_owned()) });
        }
    }
}

fn gguf_size(p: &Path) -> Option<u64> {
    let mut f = std::fs::File::open(p).ok()?;
    let mut magic = [0u8; 4];
    std::io::Read::read_exact(&mut f, &mut magic).ok()?;
    (&magic == b"GGUF").then(|| f.metadata().map(|m| m.len()).unwrap_or(0))
}

pub fn match_catalog(path: &str, cat: &[CatalogModel]) -> Option<String> {
    let p = path.replace('\\', "/").to_ascii_lowercase();
    let file = p.rsplit('/').next().unwrap_or("").to_string();
    cat.iter()
        .find(|m| {
            let (repo, quant) = m.repo_quant();
            let folder = repo.replace('/', "--").to_ascii_lowercase();
            let q = quant.to_ascii_lowercase();
            let in_folder = p.contains(&format!("/{folder}/")) || p.contains(&format!("/models--{folder}/"));
            in_folder && (file.ends_with(&format!("{q}.gguf")) || file.contains(&format!("{q}-00001-of-")))
        })
        .map(|m| m.id.clone())
}

/// The files of `repo` for `quant` from the Hugging Face API: [(path, size, sha256)].
pub fn resolve_files(repo: &str, quant: &str) -> Result<Vec<(String, u64, Option<String>)>, String> {
    let base = std::env::var("NAKHLA_AI_HF").unwrap_or_else(|_| "https://huggingface.co".into());
    let tree = crate::util::get_json(&format!("{base}/api/models/{repo}/tree/main?recursive=true"))?;
    pick_files(&tree, quant)
}

pub fn pick_files(tree: &Value, quant: &str) -> Result<Vec<(String, u64, Option<String>)>, String> {
    let q = quant.to_ascii_lowercase();
    let mut files: Vec<(String, u64, Option<String>)> = tree
        .as_array()
        .ok_or("bad tree")?
        .iter()
        .filter_map(|f| {
            let path = f["path"].as_str()?;
            let name = path.rsplit('/').next()?.to_ascii_lowercase();
            if !is_model_file(&name) {
                return None;
            }
            let one = name.ends_with(&format!("-{q}.gguf")) || name.ends_with(&format!(".{q}.gguf")) || name == format!("{q}.gguf");
            let split = path.to_ascii_lowercase().contains(&format!("{q}/")) || name.contains(&format!("-{q}-0000"));
            if !(one || split) {
                return None;
            }
            Some((path.to_string(), f["size"].as_u64().unwrap_or(0), f["lfs"]["oid"].as_str().map(String::from)))
        })
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(format!("no {quant} file"));
    }
    Ok(files)
}

#[derive(Serialize, serde::Deserialize, Clone, Debug, Default)]
pub struct DlState {
    pub id: String,
    pub state: String, // downloading | paused | done | error
    pub done: u64,
    pub total: u64,
    pub error: Option<String>,
    pub path: Option<String>,
}

#[derive(Default)]
pub struct Downloads {
    pub states: Mutex<HashMap<String, DlState>>,
    cancels: Mutex<HashMap<String, Arc<AtomicBool>>>,
    file: Mutex<Option<PathBuf>>,
}

/// Where a repo file of a catalog model lands: <models>/<org--repo>/<file name>.
pub fn dir_of(models_dir: &Path, m: &CatalogModel, repo_path: &str) -> PathBuf {
    models_dir.join(m.folder()).join(repo_path.rsplit('/').next().unwrap_or(repo_path))
}

/// Bytes already on disk for a model's files (finished files + .part files).
pub fn bytes_on_disk(m: &CatalogModel, models_dir: &Path) -> u64 {
    let (files, mm) = files_of(&m.id).unwrap_or_default();
    files.iter().chain(mm.iter().filter(|_| m.vision)).map(|f| {
        let dest = dir_of(models_dir, m, &f.0);
        std::fs::metadata(&dest).or_else(|_| std::fs::metadata(download::part_path(&dest))).map(|x| x.len()).unwrap_or(0)
    }).sum()
}

impl Downloads {
    /// Downloads survive a restart: unfinished ones come back as "paused" with the bytes on disk.
    pub fn load(file: PathBuf, models_dir: &Path) -> Downloads {
        let saved: HashMap<String, DlState> = crate::util::read_json(&file);
        let cat = catalog();
        let mut states = HashMap::new();
        for (id, mut s) in saved {
            let Some(m) = cat.iter().find(|m| m.id == id) else { continue };
            if s.state == "downloading" || s.state == "paused" {
                s.state = "paused".into();
                s.done = bytes_on_disk(m, models_dir);
                if s.done == 0 {
                    continue;
                }
                states.insert(id, s);
            }
        }
        Downloads { states: Mutex::new(states), cancels: Mutex::new(HashMap::new()), file: Mutex::new(Some(file)) }
    }
    fn persist(&self) {
        if let Some(f) = self.file.lock().unwrap().as_ref() {
            let s: HashMap<String, DlState> = self.states.lock().unwrap().iter().filter(|(_, s)| s.state == "downloading" || s.state == "paused").map(|(k, v)| (k.clone(), v.clone())).collect();
            let _ = crate::util::write_json(f, &s);
        }
    }
    pub fn get(&self, id: &str) -> Option<DlState> {
        self.states.lock().unwrap().get(id).cloned()
    }
    pub fn all(&self) -> Vec<DlState> {
        self.states.lock().unwrap().values().cloned().collect()
    }
    pub fn cancel(&self, id: &str) {
        if let Some(c) = self.cancels.lock().unwrap().get(id) {
            c.store(true, Ordering::Relaxed);
        }
    }
    fn set(&self, s: DlState) {
        self.states.lock().unwrap().insert(s.id.clone(), s);
    }

    /// Starts (or resumes) the download of a catalog model in a thread. `emit` gets every change.
    pub fn start(self: &Arc<Self>, m: CatalogModel, models_dir: PathBuf, emit: Arc<dyn Fn(&DlState) + Send + Sync>) -> Result<(), String> {
        {
            let mut c = self.cancels.lock().unwrap();
            if self.get(&m.id).is_some_and(|s| s.state == "downloading") {
                return Ok(());
            }
            c.insert(m.id.clone(), Arc::new(AtomicBool::new(false)));
        }
        let cancel = self.cancels.lock().unwrap()[&m.id].clone();
        let me = self.clone();
        std::thread::spawn(move || {
            let mut st = DlState { id: m.id.clone(), state: "downloading".into(), total: main_size(&m), ..Default::default() };
            me.set(st.clone());
            me.persist();
            emit(&st);
            let (repo, quant) = m.repo_quant();
            let result = (|| -> Result<PathBuf, (String, bool)> {
                // The known files (model-files.json), else ask Hugging Face. Vision models also get
                // their projector so the chat can take pictures.
                let (mut files, mm) = match files_of(&m.id) {
                    Some(x) => x,
                    None => (resolve_files(&repo, &quant).map_err(|e| (e, false))?, None),
                };
                let main_dest = dir_of(&models_dir, &m, &files[0].0);
                // The projector first (small), so a finished main file means a complete model.
                if let Some(mm) = mm.filter(|_| m.vision) {
                    files.insert(0, mm);
                }
                let total: u64 = files.iter().map(|f| f.1).sum();
                let dir = models_dir.join(m.folder());
                let free = crate::util::free_bytes(&models_dir);
                let have: u64 = files.iter().map(|f| std::fs::metadata(download::part_path(&dir_of(&models_dir, &m, &f.0))).map(|x| x.len()).unwrap_or(0)).sum();
                if free > 0 && free + have < total + 512 * 1_048_576 {
                    return Err(("disk-full".into(), false));
                }
                let mut before = 0u64;
                let mut last_emit = std::time::Instant::now();
                for (path, size, sha) in &files {
                    let dest = dir.join(path.rsplit('/').next().unwrap_or(path));
                    if !dest.exists() {
                        let url = format!("{}/{repo}/resolve/main/{path}", std::env::var("NAKHLA_AI_HF").unwrap_or_else(|_| "https://huggingface.co".into()));
                        download::download(&url, &dest, Some(*size).filter(|s| *s > 0), sha.as_deref(), &cancel, |d, _| {
                            if last_emit.elapsed().as_millis() >= 250 {
                                last_emit = std::time::Instant::now();
                                let s = DlState { id: m.id.clone(), state: "downloading".into(), done: before + d, total, ..Default::default() };
                                me.set(s.clone());
                                emit(&s);
                            }
                        })
                        .map_err(|e| (e.to_string(), e == DlError::Cancelled))?;
                    }
                    before += size;
                }
                Ok(main_dest)
            })();
            match result {
                Ok(p) => {
                    st.state = "done".into();
                    st.done = st.total;
                    st.path = Some(p.to_string_lossy().into_owned());
                }
                Err((_, true)) => {
                    st.state = "paused".into();
                    st.done = me.get(&m.id).map(|s| s.done).unwrap_or(0);
                }
                Err((e, false)) => {
                    st.state = "error".into();
                    st.error = Some(e);
                }
            }
            me.set(st.clone());
            me.persist();
            emit(&st);
        });
        Ok(())
    }
}

/// The models page: every catalog model with its fit here and whether it is on disk.
pub fn overview(cat: &[CatalogModel], hw: &Hardware, local: &[LocalFile], lang: &str) -> Value {
    let rec = recommend(cat, hw).map(|m| m.id.clone());
    let models: Vec<Value> = cat
        .iter()
        .filter(|m| fit(m, hw) != "no" || local.iter().any(|f| f.catalog_id.as_deref() == Some(&m.id)))
        .map(|m| {
            let file = local.iter().find(|f| f.catalog_id.as_deref() == Some(&m.id));
            let vision_size = files_of(&m.id).and_then(|(_, mm)| mm).filter(|_| m.vision).map(|x| x.1).unwrap_or(0);
            json!({
                "id": m.id, "name": m.name, "size": main_size(m), "vision_size": vision_size, "license": m.license, "maker": m.maker,
                "note": if lang == "en" { &m.note_en } else { &m.note }, "vision": m.vision, "thinking": m.thinking,
                "tags": m.tags, "fit": fit(m, hw), "recommended": rec.as_deref() == Some(&m.id),
                "installed": file.is_some(), "path": file.map(|f| f.path.clone()), "can_see": file.is_some_and(|f| f.mmproj.is_some()),
            })
        })
        .collect();
    let extra: Vec<&LocalFile> = local.iter().filter(|f| f.catalog_id.is_none()).collect();
    json!({ "recommended": rec, "models": models, "files": extra })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::Gpu;

    fn hw(vram: Option<u64>, ram: u64) -> Hardware {
        Hardware { gpu: vram.map(|v| Gpu { name: "x".into(), vram_mb: v, ..Default::default() }), ram_mb: ram, disk_free_mb: 500_000, ..Default::default() }
    }

    #[test]
    fn catalog_loads() {
        let c = catalog();
        assert!(c.len() > 10);
        assert!(c.iter().any(|m| m.id == "qwen3.5-0.8b"));
    }

    #[test]
    fn recommends_by_card() {
        let c = catalog();
        assert_eq!(recommend(&c, &hw(Some(12227), 16000)).unwrap().id, "gemma-4-12b-qat");
        assert_eq!(recommend(&c, &hw(Some(8192), 16000)).unwrap().id, "qwen3.5-9b");
        assert_eq!(recommend(&c, &hw(Some(4096), 16000)).unwrap().id, "qwen3.5-4b");
        assert_eq!(recommend(&c, &hw(None, 16000)).unwrap().id, "qwen3.5-2b");
        assert_eq!(recommend(&c, &hw(None, 8000)).unwrap().id, "qwen3.5-0.8b");
        let mut full = hw(Some(12227), 16000);
        full.disk_free_mb = 3000; // 3 GB free: only small models fit on the disk
        assert!(recommend(&c, &full).unwrap().size_bytes < 2 << 30);
    }

    #[test]
    fn fit_levels() {
        let c = catalog();
        let g = c.iter().find(|m| m.id == "gemma-4-31b").unwrap();
        assert_eq!(fit(g, &hw(Some(12227), 16000)), "no");
        assert_eq!(fit(g, &hw(Some(12227), 64000)), "mixed");
        assert_eq!(fit(g, &hw(Some(24576), 16000)), "gpu");
    }

    #[test]
    fn picks_the_quant_file() {
        let tree = json!([
            {"path": "Qwen3.5-0.8B-Q4_K_M.gguf", "size": 532517120, "lfs": {"oid": "bd25"}},
            {"path": "Qwen3.5-0.8B-UD-Q4_K_XL.gguf", "size": 1},
            {"path": "mmproj-F16.gguf", "size": 2},
            {"path": "README.md", "size": 3}
        ]);
        let f = pick_files(&tree, "Q4_K_M").unwrap();
        assert_eq!(f, vec![("Qwen3.5-0.8B-Q4_K_M.gguf".to_string(), 532517120, Some("bd25".into()))]);
        assert_eq!(pick_files(&tree, "UD-Q4_K_XL").unwrap()[0].0, "Qwen3.5-0.8B-UD-Q4_K_XL.gguf");
        let split = json!([{"path": "Q2/m-UD-Q2_K_XL-00002-of-00002.gguf", "size": 5}, {"path": "Q2/m-UD-Q2_K_XL-00001-of-00002.gguf", "size": 5}]);
        assert_eq!(pick_files(&split, "UD-Q2_K_XL").unwrap().len(), 2);
        assert!(pick_files(&tree, "Q8_0").is_err());
    }

    #[test]
    fn real_sizes_and_paused_downloads_survive_restart() {
        let c = catalog();
        let q = c.iter().find(|m| m.id == "qwen3.5-0.8b").unwrap();
        assert_eq!(main_size(q), 532_517_120, "the main file, not file + vision projector");
        assert!(files_of("qwen3.5-0.8b").unwrap().1.is_some());
        let d = std::env::temp_dir().join(format!("nakhla-dlp-{}", crate::util::now_ms()));
        let models = d.join("models");
        let part = download::part_path(&dir_of(&models, q, "Qwen3.5-0.8B-Q4_K_M.gguf"));
        std::fs::create_dir_all(part.parent().unwrap()).unwrap();
        std::fs::write(&part, vec![0u8; 12345]).unwrap();
        crate::util::write_json(&d.join("downloads.json"), &json!({"qwen3.5-0.8b": {"id": "qwen3.5-0.8b", "state": "downloading", "done": 1, "total": 532517120}, "gone": {"id": "gone", "state": "paused", "done": 1, "total": 2}})).unwrap();
        let dl = Downloads::load(d.join("downloads.json"), &models);
        let s = dl.get("qwen3.5-0.8b").unwrap();
        assert_eq!((s.state.as_str(), s.done), ("paused", 12345));
        assert!(dl.get("gone").is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn scans_hf_cache_and_own_layout() {
        let c = catalog();
        let d = std::env::temp_dir().join(format!("nakhla-scan-{}", crate::util::now_ms()));
        let snap = d.join("old/models--unsloth--Qwen3.5-0.8B-GGUF/snapshots/abc");
        std::fs::create_dir_all(&snap).unwrap();
        std::fs::write(snap.join("Qwen3.5-0.8B-Q4_K_M.gguf"), b"GGUFx").unwrap();
        std::fs::write(snap.join("mmproj-BF16.gguf"), b"x").unwrap();
        let own = d.join("new/unsloth--Qwen3.5-4B-GGUF");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("Qwen3.5-4B-Q4_K_M.gguf"), b"GGUFx").unwrap();
        std::fs::write(d.join("new/my-own.gguf"), b"GGUFx").unwrap();
        std::fs::write(d.join("new/broken.gguf"), b"").unwrap(); // not a model: must not be offered
        let found = scan(&[d.join("old"), d.join("new")], &c);
        let ids: Vec<Option<&str>> = found.iter().map(|f| f.catalog_id.as_deref()).collect();
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(ids.contains(&Some("qwen3.5-0.8b")) && ids.contains(&Some("qwen3.5-4b")) && ids.contains(&None));
        let _ = std::fs::remove_dir_all(d);
    }
}
