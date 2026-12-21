//! llama.cpp: the official Windows builds from ggml-org/llama.cpp releases. The newest CUDA
//! build the driver runs (plus its cudart runtime), else Vulkan, else CPU. Each build is
//! tested with `--list-devices` before it becomes current (engines/llamacpp/current.json).

use super::{digest_sha, dl_err, unzip, Launch, Progress, StartOptions};
use crate::engines::Connection;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

const API: &str = "https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=15";
const EXE: &str = "llama-server.exe";

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub id: String,
    pub kind: String,           // cuda | vulkan | cpu
    pub files: Vec<(String, String, u64, Option<String>)>, // name, url, size, sha256
}

fn asset(a: &Value) -> (String, String, u64, Option<String>) {
    (a["name"].as_str().unwrap_or("").into(), a["browser_download_url"].as_str().unwrap_or("").into(), a["size"].as_u64().unwrap_or(0), digest_sha(a))
}

/// The builds to try, best first. `cuda_major`: the newest CUDA the driver supports
/// (None = no NVIDIA card).
pub fn plan(assets: &[Value], cuda_major: Option<u32>) -> Vec<Variant> {
    let name = |a: &Value| a["name"].as_str().unwrap_or("").to_string();
    let mut out = vec![];
    if let Some(drv) = cuda_major {
        let mut cuda: Vec<(u32, u32, Variant)> = vec![];
        for a in assets {
            let n = name(a);
            let Some(rest) = n.strip_prefix("llama-").and_then(|r| r.split_once("-bin-win-cuda-")).map(|x| x.1) else { continue };
            let Some(ver) = rest.strip_suffix("-x64.zip") else { continue };
            let Some((ma, mi)) = ver.split_once('.') else { continue };
            let (Ok(ma), Ok(mi)) = (ma.parse::<u32>(), mi.parse::<u32>()) else { continue };
            // A driver for CUDA X.y runs any X.z build, never a newer major.
            if ma > drv {
                continue;
            }
            let rt = format!("cudart-llama-bin-win-cuda-{ver}-x64.zip");
            let Some(rt) = assets.iter().find(|r| name(r) == rt) else { continue };
            cuda.push((ma, mi, Variant { id: format!("cuda-{ver}"), kind: "cuda".into(), files: vec![asset(a), asset(rt)] }));
        }
        cuda.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)));
        out.extend(cuda.into_iter().map(|c| c.2));
        if let Some(v) = assets.iter().find(|a| name(a).starts_with("llama-") && name(a).ends_with("-bin-win-vulkan-x64.zip")) {
            out.push(Variant { id: "vulkan".into(), kind: "vulkan".into(), files: vec![asset(v)] });
        }
    }
    if let Some(c) = assets.iter().find(|a| name(a).starts_with("llama-") && name(a).ends_with("-bin-win-cpu-x64.zip")) {
        out.push(Variant { id: "cpu".into(), kind: "cpu".into(), files: vec![asset(c)] });
    }
    out
}

fn find_exe(root: &Path, depth: u32) -> Option<PathBuf> {
    if root.join(EXE).exists() {
        return Some(root.to_path_buf());
    }
    if depth == 0 {
        return None;
    }
    std::fs::read_dir(root).ok()?.flatten().filter(|e| e.path().is_dir()).find_map(|e| find_exe(&e.path(), depth - 1))
}

pub fn installed(dir: &Path) -> Option<PathBuf> {
    if let Ok(dev) = std::env::var("NAKHLA_AI_LLAMA_SERVER") {
        return Some(PathBuf::from(dev)); // development: a local build
    }
    let cur: Value = crate::util::read_json(&dir.join("current.json"));
    let d = crate::util::rebase(dir, Path::new(cur["dir"].as_str()?));
    let exe = d.join(EXE);
    exe.exists().then_some(exe)
}

/// Does this build see the device it was made for?
pub fn device_ok(kind: &str, list_devices: &str) -> bool {
    let has = |p: &str| list_devices.lines().any(|l| l.trim_start().starts_with(p) && l.contains(':'));
    match kind {
        "cuda" => has("CUDA0"),
        "vulkan" => has("Vulkan0"),
        _ => true,
    }
}

pub fn install(dir: &Path, cuda_major: Option<u32>, cancel: &AtomicBool, progress: Progress) -> Result<PathBuf, String> {
    if let Some(e) = installed(dir) {
        return Ok(e);
    }
    let rels = crate::util::get_json(&std::env::var("NAKHLA_AI_LLAMA_RELEASES").unwrap_or_else(|_| API.into()))?;
    let (tag, variants) = rels
        .as_array()
        .ok_or("engine-release")?
        .iter()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false))
        .find_map(|r| {
            let v = plan(r["assets"].as_array().map(|a| a.as_slice()).unwrap_or(&[]), cuda_major);
            (!v.is_empty()).then(|| (r["tag_name"].as_str().unwrap_or("b0").to_string(), v))
        })
        .ok_or("engine-no-asset")?;
    let dl = dir.join("downloads");
    let mut failures = vec![];
    for v in variants {
        let target = dir.join(format!("{tag}-{}", v.id));
        let total: u64 = v.files.iter().map(|f| f.2).sum();
        let free = crate::util::free_bytes(dir);
        if free > 0 && free < total * 3 {
            return Err("disk-full".into());
        }
        let mut before = 0;
        for (name, url, size, sha) in &v.files {
            let dest = dl.join(name);
            if !dest.exists() {
                crate::download::download(url, &dest, Some(*size).filter(|s| *s > 0), sha.as_deref(), cancel, |d, _| progress("download", before + d, total)).map_err(dl_err)?;
            }
            before += size;
        }
        progress("extract", total, total);
        let tmp = dir.join(format!("{tag}-{}.tmp", v.id));
        let _ = std::fs::remove_dir_all(&tmp);
        unzip(&dl.join(&v.files[0].0), &tmp)?;
        let exe_dir = find_exe(&tmp, 2).ok_or("engine-extract")?;
        // The CUDA runtime DLLs sit next to llama-server.exe.
        for f in &v.files[1..] {
            unzip(&dl.join(&f.0), &exe_dir)?;
        }
        progress("test", total, total);
        let mut c = crate::util::hidden(exe_dir.join(EXE));
        c.arg("--list-devices").current_dir(&exe_dir);
        let (ok, out) = crate::util::run_capture(c, Duration::from_secs(60));
        if !(ok && device_ok(&v.kind, &out)) {
            failures.push(format!("{}: {}", v.id, out.lines().last().unwrap_or("")));
            let _ = std::fs::remove_dir_all(&tmp);
            continue;
        }
        let _ = std::fs::remove_dir_all(&target);
        std::fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
        let exe_dir = find_exe(&target, 2).ok_or("engine-extract")?;
        crate::util::write_json(&dir.join("current.json"), &json!({"tag": tag, "variant": v.id, "kind": v.kind, "dir": exe_dir, "failed": failures})).map_err(|e| e.to_string())?;
        for f in &v.files {
            let _ = std::fs::remove_file(dl.join(&f.0));
        }
        return Ok(exe_dir.join(EXE));
    }
    Err(format!("engine-test-failed\n{}", failures.join("\n")))
}

pub fn launch(exe: &Path, model: &Path, o: &StartOptions) -> (Launch, Connection) {
    // A fixed port and key when other programs may use the engine (Settings → Local API).
    let port = o.port.filter(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok()).unwrap_or_else(crate::util::free_port);
    let key = o.api_key.clone().unwrap_or_else(|| crate::util::random_hex(48));
    let mut args: Vec<String> = vec!["-m".into(), model.to_string_lossy().into(), "--jinja".into(), "-c".into(), o.context_size.to_string(), "--host".into(), "127.0.0.1".into(), "--port".into(), port.to_string(), "--no-webui".into()];
    if o.gpu_layers >= 0 {
        args.extend(["-ngl".into(), o.gpu_layers.to_string()]);
    }
    if !o.kv_cache.is_empty() && o.kv_cache != "f16" {
        args.extend(["-ctk".into(), o.kv_cache.clone(), "-ctv".into(), o.kv_cache.clone()]);
    }
    // Pictures: the projector, a batch big enough for one image (~1100 tokens), and the vision
    // part on the processor to keep ~300 MB of the card free (same as the Electron app).
    if let Some(mm) = &o.mmproj {
        args.extend(["--mmproj".into(), mm.to_string_lossy().into(), "-b".into(), "2048".into(), "-ub".into(), "1536".into(), "--no-mmproj-offload".into()]);
    }
    // Speculative decoding from text already in the chat (ngram): same answer, faster on repeats.
    if o.speculative == "ngram" {
        args.push("--spec-default".into());
    }
    // Sleep on idle: the model leaves the card after this many seconds without a request.
    if o.idle_unload_min > 0 {
        let secs = std::env::var("NAKHLA_AI_IDLE_SECONDS").ok().and_then(|v| v.parse::<u32>().ok()).unwrap_or(o.idle_unload_min * 60);
        args.extend(["--sleep-idle-seconds".into(), secs.to_string()]);
    }
    let launch = Launch {
        program: exe.to_path_buf(),
        args,
        // By environment, so the key never shows in the process list.
        env: vec![("LLAMA_API_KEY".into(), key.clone())],
        cwd: exe.parent().unwrap_or(Path::new(".")).to_path_buf(),
        health: format!("http://127.0.0.1:{port}/health"),
        start_timeout: Duration::from_secs(300),
    };
    let name = model.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    (launch, Connection { engine: "llamacpp".into(), base: format!("http://127.0.0.1:{port}/v1"), key: Some(key), model: name, model_id: String::new(), port, vision: false })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn a(n: &str) -> Value {
        json!({"name": n, "browser_download_url": format!("https://x/{n}"), "size": 10, "digest": format!("sha256:{}", "a".repeat(64))})
    }
    fn assets() -> Vec<Value> {
        ["cudart-llama-bin-win-cuda-12.4-x64.zip", "cudart-llama-bin-win-cuda-13.5-x64.zip", "llama-b1-bin-win-cpu-x64.zip", "llama-b1-bin-win-cuda-12.4-x64.zip", "llama-b1-bin-win-cuda-13.5-x64.zip", "llama-b1-bin-win-cuda-13.5-arm64.zip", "llama-b1-bin-win-vulkan-x64.zip"]
            .iter()
            .map(|n| a(n))
            .collect()
    }
    #[test]
    fn newest_cuda_the_driver_runs_first() {
        let ids: Vec<String> = plan(&assets(), Some(13)).into_iter().map(|v| v.id).collect();
        assert_eq!(ids, ["cuda-13.5", "cuda-12.4", "vulkan", "cpu"]);
        let ids: Vec<String> = plan(&assets(), Some(12)).into_iter().map(|v| v.id).collect();
        assert_eq!(ids, ["cuda-12.4", "vulkan", "cpu"]);
        let ids: Vec<String> = plan(&assets(), None).into_iter().map(|v| v.id).collect();
        assert_eq!(ids, ["cpu"]);
        let v = &plan(&assets(), Some(13))[0];
        assert_eq!(v.files.len(), 2);
        assert_eq!(v.files[1].0, "cudart-llama-bin-win-cuda-13.5-x64.zip");
        assert_eq!(v.files[0].3.as_deref().map(|s| s.len()), Some(64));
    }
    #[test]
    fn device_check() {
        assert!(device_ok("cuda", "Available devices:\n  CUDA0: NVIDIA GeForce RTX 5070 (12226 MiB, 10316 MiB free)"));
        assert!(!device_ok("cuda", "Available devices:\n"));
        assert!(device_ok("cpu", ""));
    }
    #[test]
    fn launch_keeps_key_out_of_args() {
        let (l, c) = launch(Path::new("C:/e/llama-server.exe"), Path::new("C:/m/Qwen3.5-0.8B-Q4_K_M.gguf"), &StartOptions { context_size: 4096, gpu_layers: -1, kv_cache: "q8_0".into(), cuda_major: Some(13), ..Default::default() });
        assert!(!l.args.iter().any(|a| a == c.key.as_deref().unwrap()));
        assert!(l.args.contains(&"-ctk".to_string()) && !l.args.contains(&"-ngl".to_string()));
        assert_eq!(c.model, "Qwen3.5-0.8B-Q4_K_M");
    }
    #[test]
    fn speculative_and_idle_unload_reach_the_engine() {
        let exe = Path::new("C:/e/llama-server.exe");
        let m = Path::new("C:/m/x.gguf");
        let (off, _) = launch(exe, m, &StartOptions { context_size: 4096, gpu_layers: -1, ..Default::default() });
        assert!(!off.args.iter().any(|a| a == "--spec-default" || a == "--sleep-idle-seconds"));
        let (on, _) = launch(exe, m, &StartOptions { context_size: 4096, gpu_layers: -1, speculative: "ngram".into(), idle_unload_min: 15, ..Default::default() });
        assert!(on.args.contains(&"--spec-default".to_string()));
        let i = on.args.iter().position(|a| a == "--sleep-idle-seconds").unwrap();
        if std::env::var_os("NAKHLA_AI_IDLE_SECONDS").is_none() {
            assert_eq!(on.args[i + 1], "900");
        }
    }
}
