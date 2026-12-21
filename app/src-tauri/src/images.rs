//! Pictures drawn on this computer (port of the Electron app's images.js) with stable-diffusion.cpp
//! (MIT) and Z-Image Turbo (Tongyi-MAI, Apache-2.0), as in stable-diffusion.cpp's docs/z_image.md:
//! a diffusion model, a VAE and a Qwen3 4B text encoder, run by sd-server with
//! "--diffusion-fa --offload-to-cpu --cfg-scale 1.0" and 8 steps.
//! - Program: sd-master-*-bin-win-vulkan-x64.zip (NVIDIA, AMD, Intel) or ...-win-cpu-x64.zip from
//!   github.com/leejet/stable-diffusion.cpp releases, checked by GitHub's sha256 digest.
//!   NVIDIA cards whose Vulkan driver is not registered in Windows (it happens: the driver works,
//!   CUDA works, `vulkaninfo` finds no driver) would draw on the processor, 50 times slower. The
//!   program's own `--list-devices` tells; then the CUDA 12 build and its runtime are used instead.
//! - Models (Hugging Face, checked by sha256): leejet/Z-Image-Turbo-GGUF, Comfy-Org/z_image_turbo
//!   (VAE), unsloth/Qwen3-4B-Instruct-2507-GGUF. Kept in `images/models`, not in `models/`, so
//!   they never show up as chat models.
//! - The prompt goes in the JSON body of POST /v1/images/generations, never on a command line.
//! - The server runs for one picture and stops, so its memory is free again for the chat model.
//! - What the Electron app already downloaded (`%APPDATA%\...\models\images`) is used in place.

use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const RELEASES_API: &str = "https://api.github.com/repos/leejet/stable-diffusion.cpp/releases?per_page=10";
const EXE: &str = if cfg!(windows) { "sd-server.exe" } else { "sd-server" };
/// (key, Hugging Face repo, file in the repo)
pub const FILES: [(&str, &str, &str); 3] = [
    ("diffusion", "leejet/Z-Image-Turbo-GGUF", "z_image_turbo-Q4_K.gguf"),
    ("vae", "Comfy-Org/z_image_turbo", "split_files/vae/ae.safetensors"),
    ("llm", "unsloth/Qwen3-4B-Instruct-2507-GGUF", "Qwen3-4B-Instruct-2507-Q4_K_M.gguf"),
];
pub const STEPS: u32 = 8;
pub const SIZES: [&str; 3] = ["512x512", "768x768", "1024x1024"];
const MAX_PROMPT: usize = 2000;

fn hf() -> String {
    std::env::var("NAKHLA_AI_HF_ENDPOINT").unwrap_or_else(|_| "https://huggingface.co".into()).trim_end_matches('/').to_string()
}

fn root(data: &Path) -> PathBuf {
    data.join("images")
}

pub fn gallery_dir(data: &Path) -> PathBuf {
    root(data).join("gallery")
}

fn base_name(file: &str) -> &str {
    file.rsplit('/').next().unwrap_or(file)
}

fn own_model(data: &Path, key: &str) -> Option<PathBuf> {
    FILES.iter().find(|f| f.0 == key).map(|f| root(data).join("models").join(base_name(f.2)))
}

/// A model file: test override, our own copy, or the Electron app's (read only).
pub fn model_file(data: &Path, key: &str) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(format!("NAKHLA_AI_IMAGE_{}", key.to_uppercase())) {
        return Some(PathBuf::from(p));
    }
    let own = own_model(data, key)?;
    if own.is_file() {
        return Some(own);
    }
    let name = own.file_name()?.to_os_string();
    crate::voice::old_roots().iter().map(|r| r.join("models").join("images").join(&name)).find(|p| p.is_file())
}

pub fn installed_exe(data: &Path) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("NAKHLA_AI_SD_SERVER") {
        return Some(PathBuf::from(p));
    }
    if let Some(p) = cuda_exe(data) {
        return Some(p);
    }
    crate::voice::find_file(&root(data).join("bin"), EXE, 3).or_else(|| crate::voice::old_roots().iter().find_map(|r| crate::voice::find_file(&r.join("models").join("images").join("bin"), EXE, 3)))
}

/// The CUDA build, downloaded only when the Vulkan one finds no card.
fn cuda_exe(data: &Path) -> Option<PathBuf> {
    crate::voice::find_file(&root(data).join("bin-cuda"), EXE, 3)
}

/// Written when the CUDA build did not find the card either, so 1 GB is not downloaded again and again.
fn cuda_failed(data: &Path) -> PathBuf {
    root(data).join("cuda-failed")
}

/// `--list-devices` prints one "name<TAB>description" line per device. Some(true): a graphics
/// card is there; Some(false): only the processor; None: no such list (older program).
pub fn sees_gpu(list: &str) -> Option<bool> {
    let names: Vec<&str> = list.lines().filter_map(|l| l.split_once('\t')).map(|(n, _)| n.trim()).collect();
    (!names.is_empty()).then(|| names.iter().any(|n| !n.eq_ignore_ascii_case("cpu")))
}

/// Asks the installed program once per run of the app (a graphics driver does not come and go).
fn gpu_state(exe: &Path) -> Option<bool> {
    if let Ok(v) = std::env::var("NAKHLA_AI_SD_GPU") {
        return Some(v == "1");
    }
    static SEEN: OnceLock<Mutex<std::collections::HashMap<PathBuf, Option<bool>>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    if let Some(v) = seen.lock().unwrap().get(exe) {
        return *v;
    }
    let mut cmd = crate::util::hidden(exe);
    cmd.arg("--list-devices").current_dir(exe.parent().unwrap_or(Path::new(".")));
    let v = sees_gpu(&crate::util::run_capture(cmd, Duration::from_secs(20)).1);
    seen.lock().unwrap().insert(exe.to_path_buf(), v);
    v
}

/// The installed program draws on the processor although there is an NVIDIA card with CUDA 12+.
fn needs_cuda(data: &Path, cuda: u32) -> bool {
    cuda >= 12 && !cuda_failed(data).is_file() && cuda_exe(data).is_none() && installed_exe(data).is_some_and(|e| gpu_state(&e) == Some(false))
}

/// Tests: an already running server that answers like sd-server (no program, no models).
fn fake_url() -> Option<String> {
    std::env::var("NAKHLA_AI_SD_URL").ok().filter(|u| !u.is_empty()).map(|u| u.trim_end_matches('/').to_string())
}

/// `slow`: this computer has a graphics card but the program would draw on the processor;
/// `cuda`: the CUDA build would fix that.
pub fn status(data: &Path, gpu: bool, cuda: u32) -> Value {
    if fake_url().is_some() {
        let slow = gpu && std::env::var("NAKHLA_AI_SD_GPU").as_deref() == Ok("0");
        return json!({"program": true, "models": true, "reused": false, "slow": slow, "cuda": slow && cuda >= 12});
    }
    let exe = installed_exe(data);
    let slow = gpu && exe.as_ref().is_some_and(|e| gpu_state(e) == Some(false));
    let files: Vec<Option<PathBuf>> = FILES.iter().map(|f| model_file(data, f.0)).collect();
    let own = |p: &PathBuf| p.starts_with(data);
    let reused = exe.as_ref().is_some_and(|p| !own(p)) || files.iter().flatten().any(|p| !own(p));
    json!({"program": exe.is_some(), "models": files.iter().all(Option::is_some), "reused": reused, "running": running(), "slow": slow, "cuda": slow && needs_cuda(data, cuda)})
}

fn hf_entry(repo: &str, file: &str) -> Result<Value, String> {
    let tree = crate::util::get_json(&format!("{}/api/models/{repo}/tree/main?recursive=true", hf())).map_err(|e| format!("image-install: {e}"))?;
    tree.as_array().into_iter().flatten().find(|t| t["path"] == file).cloned().ok_or(format!("image-install: {repo}/{file} not found"))
}

/// What still has to be downloaded: total bytes and whether the program is missing.
pub fn plan(data: &Path, cuda: u32) -> Result<Value, String> {
    let mut bytes = 0u64;
    for (key, repo, file) in FILES {
        if model_file(data, key).is_none() {
            bytes += hf_entry(repo, file)?["lfs"]["size"].as_u64().unwrap_or(0);
        }
    }
    let program = installed_exe(data).is_none();
    if program {
        bytes += 60 * 1024 * 1024; // the Vulkan build, about 60 MB
    } else if needs_cuda(data, cuda) {
        let rels = crate::util::get_json(RELEASES_API).map_err(|e| format!("image-install: {e}"))?;
        bytes += pick_cuda(&rels).ok_or("image-install: no CUDA build")?.iter().filter_map(|a| a.size).sum::<u64>();
    }
    Ok(json!({"bytes": bytes, "program": program}))
}

/// The newest release with the wanted Windows build: (asset name, url, size, sha256, tag).
pub fn pick_asset(releases: &Value, gpu: bool) -> Option<(String, String, Option<u64>, Option<String>, String)> {
    let kind = if gpu { "vulkan" } else { "cpu" };
    let ok = |n: &str| n.starts_with("sd-master-") && n.ends_with(&format!("-bin-win-{kind}-x64.zip"));
    releases.as_array()?.iter().filter(|r| r["draft"] != json!(true)).find_map(|r| {
        let a = r["assets"].as_array()?.iter().find(|a| a["name"].as_str().is_some_and(ok))?;
        Some((a["name"].as_str()?.to_string(), a["browser_download_url"].as_str()?.to_string(), a["size"].as_u64(), crate::engines::digest_sha(a), r["tag_name"].as_str().unwrap_or("sd").to_string()))
    })
}

pub struct Asset {
    name: String,
    url: String,
    size: Option<u64>,
    sha: Option<String>,
    tag: String,
}

/// The newest release that has both the CUDA 12 build and its runtime (cublas, cudart, cufft).
pub fn pick_cuda(releases: &Value) -> Option<[Asset; 2]> {
    releases.as_array()?.iter().filter(|r| r["draft"] != json!(true)).find_map(|r| {
        let get = |ok: &dyn Fn(&str) -> bool| {
            let a = r["assets"].as_array()?.iter().find(|a| a["name"].as_str().is_some_and(ok))?;
            Some(Asset { name: a["name"].as_str()?.into(), url: a["browser_download_url"].as_str()?.into(), size: a["size"].as_u64(), sha: crate::engines::digest_sha(a), tag: r["tag_name"].as_str().unwrap_or("sd").into() })
        };
        Some([get(&|n| n.starts_with("sd-master-") && n.ends_with("-bin-win-cuda12-x64.zip"))?, get(&|n| n.starts_with("cudart-") && n.contains("win-cu12") && n.ends_with(".zip"))?])
    })
}

/// Downloads the CUDA build into `bin-cuda`; kept only when it really finds the card.
fn install_cuda(data: &Path, cancel: &AtomicBool, progress: &mut impl FnMut(&str, u64, u64)) -> Result<(), String> {
    let dir = root(data);
    let rels = crate::util::get_json(RELEASES_API).map_err(|e| format!("image-install: {e}"))?;
    let parts = pick_cuda(&rels).ok_or("image-install: no CUDA build in recent releases")?;
    let total: u64 = parts.iter().filter_map(|a| a.size).sum();
    let work = dir.join("downloads").join("cuda");
    let _ = std::fs::remove_dir_all(&work);
    let mut before = 0;
    for a in &parts {
        let zip = dir.join("downloads").join(&a.name);
        crate::download::download(&a.url, &zip, a.size, a.sha.as_deref(), cancel, |d, _| progress("cuda", before + d, total)).map_err(|e| format!("image-install: {e}"))?;
        before += a.size.unwrap_or(0);
        crate::engines::unzip(&zip, &work).map_err(|e| format!("image-install: {e}"))?;
        let _ = std::fs::remove_file(&zip);
    }
    let exe = crate::voice::find_file(&work, EXE, 3).ok_or(format!("image-install: {EXE} not in the CUDA build"))?;
    if gpu_state(&exe) != Some(true) {
        let _ = std::fs::remove_dir_all(&work);
        let _ = std::fs::write(cuda_failed(data), &parts[0].tag);
        return Err("image-cuda".into());
    }
    let target = dir.join("bin-cuda");
    let _ = std::fs::remove_dir_all(&target);
    std::fs::create_dir_all(&target).map_err(|e| format!("image-install: {e}"))?;
    std::fs::rename(&work, target.join(safe_name(&parts[0].tag))).map_err(|e| format!("image-install: {e}"))
}

fn safe_name(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// Downloads what is missing. `progress(stage, done, total)`, stage "program" | "cuda" | "diffusion" | "vae" | "llm".
/// `cuda`: the driver's CUDA major version, 0 without an NVIDIA card.
pub fn install(data: &Path, gpu: bool, cuda: u32, cancel: &AtomicBool, mut progress: impl FnMut(&str, u64, u64)) -> Result<Value, String> {
    let dir = root(data);
    if installed_exe(data).is_none() {
        let rels = crate::util::get_json(RELEASES_API).map_err(|e| format!("image-install: {e}"))?;
        let (name, url, size, sha, tag) = pick_asset(&rels, gpu).ok_or("image-install: no Windows build in recent releases")?;
        let zip = dir.join("downloads").join(&name);
        crate::download::download(&url, &zip, size, sha.as_deref(), cancel, |d, t| progress("program", d, t)).map_err(|e| format!("image-install: {e}"))?;
        let target = dir.join("bin").join(safe_name(&tag));
        let _ = std::fs::remove_dir_all(&target);
        crate::engines::unzip(&zip, &target).map_err(|e| format!("image-install: {e}"))?;
        let _ = std::fs::remove_file(&zip);
        if crate::voice::find_file(&target, EXE, 3).is_none() {
            return Err(format!("image-install: {EXE} not in {name}"));
        }
    }
    if needs_cuda(data, cuda) {
        match install_cuda(data, cancel, &mut progress) {
            // Drawing still works on the processor: go on with the models of a first install.
            Err(e) if e == "image-cuda" && FILES.iter().any(|f| model_file(data, f.0).is_none()) => {}
            r => r?,
        }
    }
    for (key, repo, file) in FILES {
        if model_file(data, key).is_some() {
            continue;
        }
        let entry = hf_entry(repo, file)?;
        let size = entry["lfs"]["size"].as_u64().ok_or("image-install: no size")?;
        let sha = entry["lfs"]["oid"].as_str().map(String::from);
        let dest = own_model(data, key).ok_or("image-install")?;
        crate::download::download(&format!("{}/{repo}/resolve/main/{file}", hf()), &dest, Some(size), sha.as_deref(), cancel, |d, t| progress(key, d, t)).map_err(|e| format!("image-install: {e}"))?;
    }
    Ok(status(data, gpu, cuda))
}

/// The prompt as sent: no smuggled server options, trimmed, at most 2000 characters.
pub fn clean_prompt(p: &str) -> String {
    let re = regex::Regex::new(r"(?i)</?sd_cpp_extra_args>").unwrap();
    re.replace_all(p, " ").trim().chars().take(MAX_PROMPT).collect()
}

/// Picture size by graphics memory (like the Electron app), or the user's choice when valid.
pub fn pick_size(wanted: Option<&str>, vram_mb: u64) -> &'static str {
    if let Some(s) = wanted.and_then(|w| SIZES.iter().find(|s| **s == w)) {
        return s;
    }
    if vram_mb >= 8000 {
        "1024x1024"
    } else if vram_mb >= 4000 {
        "768x768"
    } else {
        "512x512"
    }
}

pub fn request_body(prompt: &str, size: &str) -> Value {
    let extra = json!({"sample_params": {"sample_steps": STEPS}});
    json!({"prompt": format!("{prompt} <sd_cpp_extra_args>{extra}</sd_cpp_extra_args>"), "n": 1, "size": size, "output_format": "png"})
}

pub fn server_args(data: &Path, port: u16) -> Result<Vec<String>, String> {
    let m = |k: &str| model_file(data, k).map(|p| p.to_string_lossy().to_string()).ok_or("image-missing".to_string());
    Ok(vec![
        "--diffusion-model".into(), m("diffusion")?, "--vae".into(), m("vae")?, "--llm".into(), m("llm")?,
        "--diffusion-fa".into(), "--offload-to-cpu".into(), "--cfg-scale".into(), "1.0".into(), "--steps".into(), STEPS.to_string(),
        "--listen-ip".into(), "127.0.0.1".into(), "--listen-port".into(), port.to_string(),
    ])
}

struct Job {
    child: Option<Child>,
    cancel: Arc<AtomicBool>,
}

fn job() -> &'static Mutex<Option<Job>> {
    static J: OnceLock<Mutex<Option<Job>>> = OnceLock::new();
    J.get_or_init(|| Mutex::new(None))
}

pub fn running() -> bool {
    job().lock().unwrap().is_some()
}

/// Stops a picture being drawn (and its server).
pub fn cancel() {
    if let Some(j) = job().lock().unwrap().as_mut() {
        j.cancel.store(true, Ordering::Relaxed);
        if let Some(c) = j.child.as_mut() {
            crate::util::kill_child(c);
        }
    }
}

fn post(base: &str, body: &Value) -> Result<Value, String> {
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout_read(Duration::from_secs(60 * 60)).build();
    match agent.post(&format!("{base}/v1/images/generations")).send_json(body.clone()) {
        Ok(r) => r.into_json::<Value>().map_err(|e| format!("image-failed: {e}")),
        Err(ureq::Error::Status(c, r)) => Err(format!("image-failed: http {c} {}", r.into_string().unwrap_or_default().chars().take(400).collect::<String>())),
        Err(e) => Err(format!("image-failed: {e}")),
    }
}

/// Starts sd-server and waits until it answers (up to 10 minutes: the models load first).
fn start_server(data: &Path, cancel: &AtomicBool) -> Result<String, String> {
    let exe = installed_exe(data).ok_or("image-missing")?;
    let port = crate::util::free_port();
    let args = server_args(data, port)?;
    let mut cmd = crate::util::hidden(&exe);
    cmd.args(&args).current_dir(exe.parent().unwrap_or(Path::new("."))).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("image-failed: {e}"))?;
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
    let base = format!("http://127.0.0.1:{port}");
    if let Some(j) = job().lock().unwrap().as_mut() {
        j.child = Some(child);
    }
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("image-cancelled".into());
        }
        let exited = job().lock().unwrap().as_mut().and_then(|j| j.child.as_mut()).is_none_or(|c| !matches!(c.try_wait(), Ok(None)));
        if exited {
            let l = log.lock().unwrap();
            let tail: String = l.chars().rev().take(800).collect::<Vec<_>>().into_iter().rev().collect();
            return Err(format!("image-failed: {tail}"));
        }
        if crate::util::probe(&format!("{base}/v1/models"), None).0 == 200 {
            return Ok(base);
        }
        if t0.elapsed() > Duration::from_secs(600) {
            return Err("image-failed: server did not start".into());
        }
        std::thread::sleep(Duration::from_millis(1000));
    }
}

/// One picture. Saves the PNG (and its prompt) in the gallery; returns the gallery entry.
pub fn generate(data: &Path, prompt: &str, size: &str) -> Result<Value, String> {
    let text = clean_prompt(prompt);
    if text.is_empty() {
        return Err("image-failed: empty prompt".into());
    }
    if fake_url().is_none() && (installed_exe(data).is_none() || FILES.iter().any(|f| model_file(data, f.0).is_none())) {
        return Err("image-missing".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut j = job().lock().unwrap();
        if j.is_some() {
            return Err("image-busy".into());
        }
        *j = Some(Job { child: None, cancel: cancel.clone() });
    }
    let started = Instant::now();
    let r = (|| {
        let base = match fake_url() {
            Some(u) => u,
            None => start_server(data, &cancel)?,
        };
        let res = post(&base, &request_body(&text, size)).map_err(|e| if cancel.load(Ordering::Relaxed) { "image-cancelled".into() } else { e })?;
        if cancel.load(Ordering::Relaxed) {
            return Err("image-cancelled".to_string());
        }
        let b64 = res["data"][0]["b64_json"].as_str().ok_or_else(|| format!("image-failed: {}", res.to_string().chars().take(400).collect::<String>()))?;
        use base64::Engine;
        let png = base64::engine::general_purpose::STANDARD.decode(b64.trim()).map_err(|e| format!("image-failed: {e}"))?;
        if png.len() < 8 || &png[1..4] != b"PNG" {
            return Err("image-failed: not a PNG".into());
        }
        save(data, &png, &text, size, started.elapsed().as_secs())
    })();
    if let Some(mut j) = job().lock().unwrap().take() {
        if let Some(c) = j.child.as_mut() {
            crate::util::kill_child(c);
        }
    }
    r
}

fn stamp() -> String {
    format!("{}-{}", crate::util::now_ms(), crate::util::random_hex(4))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

pub fn save(data: &Path, png: &[u8], prompt: &str, size: &str, seconds: u64) -> Result<Value, String> {
    let dir = gallery_dir(data);
    std::fs::create_dir_all(&dir).map_err(|e| format!("file-write: {e}"))?;
    let id = stamp();
    std::fs::write(dir.join(format!("{id}.png")), png).map_err(|e| format!("file-write: {e}"))?;
    let meta = json!({"id": id, "prompt": prompt, "size": size, "created": crate::util::now_ms(), "seconds": seconds});
    crate::util::write_json(&dir.join(format!("{id}.json")), &meta).map_err(|e| format!("file-write: {e}"))?;
    Ok(meta)
}

/// Newest first.
pub fn list(data: &Path) -> Vec<Value> {
    let dir = gallery_dir(data);
    let mut v: Vec<Value> = std::fs::read_dir(&dir).into_iter().flatten().flatten().filter_map(|e| {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") {
            return None;
        }
        let m: Value = crate::util::read_json(&p);
        let id = m["id"].as_str()?.to_string();
        (valid_id(&id) && dir.join(format!("{id}.png")).is_file()).then_some(m)
    }).collect();
    v.sort_by_key(|m| std::cmp::Reverse(m["created"].as_u64().unwrap_or(0)));
    v
}

pub fn png_path(data: &Path, id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err("bad-request".into());
    }
    let p = gallery_dir(data).join(format!("{id}.png"));
    p.is_file().then_some(p).ok_or("not-found".into())
}

pub fn data_url(data: &Path, id: &str) -> Result<String, String> {
    use base64::Engine;
    let b = std::fs::read(png_path(data, id)?).map_err(|e| e.to_string())?;
    Ok(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(b)))
}

pub fn remove(data: &Path, id: &str) -> Result<(), String> {
    let p = png_path(data, id)?;
    std::fs::remove_file(&p).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(p.with_extension("json"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_is_cleaned() {
        assert_eq!(clean_prompt("  a cat <sd_cpp_extra_args>{\"x\":1}</SD_CPP_EXTRA_ARGS> "), "a cat  {\"x\":1}");
        assert_eq!(clean_prompt(&"ن".repeat(3000)).chars().count(), 2000);
    }

    #[test]
    fn size_follows_card() {
        assert_eq!(pick_size(None, 12000), "1024x1024");
        assert_eq!(pick_size(None, 6000), "768x768");
        assert_eq!(pick_size(None, 0), "512x512");
        assert_eq!(pick_size(Some("512x512"), 12000), "512x512");
        assert_eq!(pick_size(Some("4096x4096"), 0), "512x512");
    }

    #[test]
    fn body_carries_steps() {
        let b = request_body("a palm tree", "768x768");
        let p = b["prompt"].as_str().unwrap();
        assert!(p.starts_with("a palm tree <sd_cpp_extra_args>"));
        assert!(p.contains("\"sample_steps\":8"));
        assert_eq!(b["size"], "768x768");
    }

    #[test]
    fn picks_the_build() {
        let rels = json!([
            {"draft": true, "tag_name": "d", "assets": [{"name": "sd-master-1-bin-win-vulkan-x64.zip", "browser_download_url": "u0"}]},
            {"tag_name": "master-2", "assets": [
                {"name": "sd-master-2-bin-win-cpu-x64.zip", "browser_download_url": "c", "size": 5},
                {"name": "sd-master-2-bin-win-vulkan-x64.zip", "browser_download_url": "v", "size": 7, "digest": format!("sha256:{}", "a".repeat(64))}
            ]}
        ]);
        let (n, u, s, sha, tag) = pick_asset(&rels, true).unwrap();
        assert_eq!((n.as_str(), u.as_str(), s, tag.as_str()), ("sd-master-2-bin-win-vulkan-x64.zip", "v", Some(7), "master-2"));
        assert_eq!(sha.unwrap().len(), 64);
        assert_eq!(pick_asset(&rels, false).unwrap().1, "c");
    }

    #[test]
    fn devices_and_the_cuda_build() {
        assert_eq!(sees_gpu("load_backend: loaded CPU backend\r\nCPU\t12th Gen Intel(R) Core(TM) i5-12400F\r\n"), Some(false));
        assert_eq!(sees_gpu("CUDA0\tNVIDIA GeForce RTX 5070\nCPU\tIntel"), Some(true));
        assert_eq!(sees_gpu("Vulkan0\tAMD Radeon"), Some(true));
        assert_eq!(sees_gpu("error: unknown argument: --list-devices"), None);
        let a = |n: &str, s: u64| json!({"name": n, "browser_download_url": n, "size": s});
        let rels = json!([
            {"tag_name": "new", "assets": [a("sd-master-3-bin-win-cuda12-x64.zip", 1)]},
            {"tag_name": "master-2", "assets": [a("cudart-sd-bin-win-cu12-x64.zip", 5), a("sd-master-2-bin-win-cuda12-x64.zip", 4)]}
        ]);
        let p = pick_cuda(&rels).unwrap();
        assert_eq!((p[0].name.as_str(), p[1].name.as_str(), p[0].tag.as_str()), ("sd-master-2-bin-win-cuda12-x64.zip", "cudart-sd-bin-win-cu12-x64.zip", "master-2"));
    }

    #[test]
    fn gallery_roundtrip() {
        let d = std::env::temp_dir().join(format!("nakhla-img-{}", crate::util::random_hex(6)));
        let png = b"\x89PNG\r\n\x1a\nrest";
        let m = save(&d, png, "نخلة", "512x512", 3).unwrap();
        let id = m["id"].as_str().unwrap().to_string();
        assert_eq!(list(&d).len(), 1);
        assert!(data_url(&d, &id).unwrap().starts_with("data:image/png;base64,"));
        assert!(png_path(&d, "../x").is_err());
        remove(&d, &id).unwrap();
        assert!(list(&d).is_empty());
        let _ = std::fs::remove_dir_all(d);
    }
}
