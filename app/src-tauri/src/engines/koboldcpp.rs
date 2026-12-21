//! KoboldCpp (LostRuins/koboldcpp, AGPL-3.0): one official program file, run unchanged as a
//! separate process. It reads the same GGUF files as llama.cpp, so a model downloaded once
//! works with both. CUDA build with an NVIDIA card, the small no-CUDA build otherwise.

use super::{digest_sha, dl_err, Connection, Launch, Progress, StartOptions};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

const API: &str = "https://api.github.com/repos/LostRuins/koboldcpp/releases/latest";

pub fn asset_name(nvidia: bool) -> &'static str {
    if nvidia {
        "koboldcpp.exe"
    } else {
        "koboldcpp-nocuda.exe"
    }
}

pub fn pick(release: &Value, nvidia: bool) -> Option<(String, String, u64, Option<String>)> {
    let a = release["assets"].as_array()?.iter().find(|a| a["name"] == asset_name(nvidia))?;
    Some((release["tag_name"].as_str()?.into(), a["browser_download_url"].as_str()?.into(), a["size"].as_u64()?, digest_sha(a)))
}

pub fn installed(dir: &Path) -> Option<PathBuf> {
    let cur: Value = crate::util::read_json(&dir.join("current.json"));
    let exe = crate::util::rebase(dir, Path::new(cur["exe"].as_str()?));
    exe.exists().then_some(exe)
}

pub fn install(dir: &Path, nvidia: bool, cancel: &AtomicBool, progress: Progress) -> Result<PathBuf, String> {
    if let Some(e) = installed(dir) {
        return Ok(e);
    }
    let rel = crate::util::get_json(&std::env::var("NAKHLA_AI_KOBOLD_RELEASE").unwrap_or_else(|_| API.into()))?;
    let (tag, url, size, sha) = pick(&rel, nvidia).ok_or("engine-no-asset")?;
    let free = crate::util::free_bytes(dir);
    if free > 0 && free < size * 2 {
        return Err("disk-full".into());
    }
    let exe = dir.join(&tag).join(asset_name(nvidia));
    crate::download::download(&url, &exe, Some(size), sha.as_deref(), cancel, |d, t| progress("download", d, t)).map_err(dl_err)?;
    crate::util::write_json(&dir.join("current.json"), &json!({"tag": tag, "exe": exe, "cuda": nvidia})).map_err(|e| e.to_string())?;
    Ok(exe)
}

pub fn launch(exe: &Path, model: &Path, o: &StartOptions) -> (Launch, Connection) {
    let port = crate::util::free_port();
    let mut args: Vec<String> = vec![
        "--model".into(), model.to_string_lossy().into(),
        "--host".into(), "127.0.0.1".into(),
        "--port".into(), port.to_string(),
        "--contextsize".into(), o.context_size.to_string(),
        "--gpulayers".into(), o.gpu_layers.to_string(), // -1 = automatic
        "--skiplauncher".into(), "--quiet".into(),
    ];
    if o.cuda_major.is_some() {
        args.push("--usecuda".into());
    }
    if let Some(mm) = &o.mmproj {
        args.extend(["--mmproj".into(), mm.to_string_lossy().into()]);
    }
    let launch = Launch {
        program: exe.to_path_buf(),
        args,
        env: vec![],
        cwd: exe.parent().unwrap_or(Path::new(".")).to_path_buf(),
        health: format!("http://127.0.0.1:{port}/api/v1/model"),
        // The program unpacks itself on every start before loading the model.
        start_timeout: Duration::from_secs(420),
    };
    let name = model.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    (launch, Connection { engine: "koboldcpp".into(), base: format!("http://127.0.0.1:{port}/v1"), key: None, model: name, model_id: String::new(), port, vision: false })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picks_cuda_or_small_build() {
        let rel = json!({"tag_name": "v1.126.2", "assets": [
            {"name": "koboldcpp.exe", "browser_download_url": "https://g/k.exe", "size": 660000000, "digest": format!("sha256:{}", "b".repeat(64))},
            {"name": "koboldcpp-nocuda.exe", "browser_download_url": "https://g/n.exe", "size": 92000000},
            {"name": "koboldcpp-linux-x64", "browser_download_url": "https://g/l", "size": 1}
        ]});
        let (tag, url, _, sha) = pick(&rel, true).unwrap();
        assert_eq!((tag.as_str(), url.as_str()), ("v1.126.2", "https://g/k.exe"));
        assert!(sha.is_some());
        assert_eq!(pick(&rel, false).unwrap().1, "https://g/n.exe");
    }
}
