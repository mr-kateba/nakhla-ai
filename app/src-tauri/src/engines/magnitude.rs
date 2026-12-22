//! Magnitude (magnitudedev/magnitude, Apache-2.0): the official Windows CLI, downloaded into
//! engines/magnitude/cli/<version>, checked the way its own installer checks it (release offer,
//! size, SHA-256, GitHub digest, Authenticode signature of "Magnitude AI Inc.", the CLI's own
//! publisher check), and run hidden. Its data lives in engines/magnitude/home.
//! `magnitude serve` must run inside a kill-on-close job object, so a hidden PowerShell host
//! (magnitude-host.ps1) creates one and starts the server in it: stopping the host stops all.

use super::{dl_err, Connection, Launch, Progress};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

const ORIGIN: &str = "https://magnitude.dev";
const PUBLISHER: &str = "Magnitude AI Inc.";
const REQUIRED: [&str; 4] = ["magnitude.exe", "magnitude-service.exe", "desktop-host.node", "magnitude-launcher.exe"];
const SIGNED: [&str; 3] = ["magnitude.exe", "magnitude-service.exe", "desktop-host.node"];
pub const HOST_PS1: &str = include_str!("magnitude-host.ps1");

fn cli_root(dir: &Path) -> PathBuf {
    dir.join("cli")
}
pub fn home(dir: &Path) -> PathBuf {
    dir.join("home")
}

pub fn installed(dir: &Path) -> Option<(String, PathBuf)> {
    let v = std::fs::read_to_string(cli_root(dir).join("current")).ok()?.trim().to_string();
    if v.is_empty() || !v.chars().all(|c| c.is_ascii_alphanumeric() || ".+-".contains(c)) {
        return None;
    }
    let exe = cli_root(dir).join(&v).join("magnitude.exe");
    exe.exists().then_some((v, exe))
}

fn powershell() -> PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
}

fn child_env(dir: &Path, port: Option<u16>) -> Vec<(String, String)> {
    let h = home(dir).to_string_lossy().into_owned();
    let mut no_proxy = std::env::var("NO_PROXY").unwrap_or_default();
    no_proxy = [no_proxy.as_str(), "127.0.0.1", "localhost"].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(",");
    let mut env = vec![("HOME".into(), h.clone()), ("USERPROFILE".into(), h), ("NO_COLOR".into(), "1".into()), ("NO_PROXY".into(), no_proxy)];
    if let Some(p) = port {
        env.push(("MAGNITUDE_PORT".into(), p.to_string()));
    }
    env
}

/// The offer must name a GitHub release asset with a size and a SHA-256.
pub fn check_offer(offer: &Value) -> Result<(String, String, u64, String), String> {
    let r = &offer["release"];
    let version = r["version"].as_str().unwrap_or("").to_string();
    let bytes = r["bytes"].as_u64().unwrap_or(0);
    let sha = r["sha256"].as_str().unwrap_or("").to_string();
    let url = offer["download"].as_str().unwrap_or("").to_string();
    let ver_ok = version.split('.').count() == 3 && version.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    let url_ok = url.starts_with("https://github.com/magnitudedev/magnitude/releases/download/") && !url.contains(['?', '#', ' ']);
    let sha_ok = sha.len() == 64 && sha.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
    if !(ver_ok && url_ok && sha_ok && bytes > 0 && bytes < (1 << 31)) {
        return Err("magnitude-verify: unexpected release offer".into());
    }
    Ok((version, url, bytes, sha))
}

fn authenticode(file: &Path) -> bool {
    let script = "$ErrorActionPreference='Stop';$s=Get-AuthenticodeSignature -LiteralPath $env:NAKHLA_FILE;[Console]::Out.Write(('{0}|{1}|{2}' -f $s.Status,$s.SignerCertificate.GetNameInfo('SimpleName',$false),[bool]$s.TimeStamperCertificate))";
    let mut c = crate::util::hidden(powershell());
    c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script]).env("NAKHLA_FILE", file);
    let (_, out) = crate::util::run_capture(c, Duration::from_secs(60));
    out.trim() == format!("Valid|{PUBLISHER}|True")
}

fn write_config(dir: &Path, version: &str) {
    let data = home(dir).join(".magnitude");
    let _ = std::fs::create_dir_all(&data);
    let file = data.join("config.json");
    let mut cfg: Value = crate::util::read_json(&file);
    if !cfg.is_object() {
        cfg = json!({});
    }
    cfg["autoDownloadUpdates"] = json!(false);
    cfg["pinnedVersion"] = json!(version);
    cfg["onboarding"] = json!("Completed");
    cfg["network"] = json!({"enabled": false});
    let _ = std::fs::write(file, serde_json::to_vec_pretty(&cfg).unwrap_or_default());
}

pub fn install(dir: &Path, cancel: &AtomicBool, progress: Progress) -> Result<PathBuf, String> {
    if let Some((_, exe)) = installed(dir) {
        return Ok(exe);
    }
    let offer = crate::util::get_json(&format!("{ORIGIN}/api/installer?os=windows&arch=x64&package=cli-only&offer=1"))?;
    let (version, url, bytes, sha) = check_offer(&offer)?;
    // GitHub's own record of the asset must agree (skipped when its API is rate limited).
    let tag = url.split("/releases/download/").nth(1).and_then(|r| r.split('/').next()).unwrap_or("");
    let asset = url.rsplit('/').next().unwrap_or("");
    if let Ok(rel) = crate::util::get_json(&format!("https://api.github.com/repos/magnitudedev/magnitude/releases/tags/{tag}")) {
        if let Some(a) = rel["assets"].as_array().and_then(|a| a.iter().find(|x| x["name"] == asset)) {
            if a["digest"].as_str().is_some_and(|d| d != format!("sha256:{sha}")) {
                return Err("magnitude-verify: GitHub digest differs".into());
            }
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let free = crate::util::free_bytes(dir);
    if free > 0 && free < bytes * 4 {
        return Err("disk-full".into());
    }
    let archive = dir.join(format!("magnitude-cli-{version}.tar.gz"));
    let offer_file = dir.join(format!("offer-{version}.json"));
    std::fs::write(&offer_file, serde_json::to_vec(&offer).unwrap_or_default()).map_err(|e| e.to_string())?;
    crate::download::download(&url, &archive, Some(bytes), Some(&sha), cancel, |d, t| progress("download", d, t)).map_err(dl_err)?;
    progress("verify", bytes, bytes);
    let staging = cli_root(dir).join(format!(".staging-{version}"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let result = (|| -> Result<(), String> {
        let gz = flate2::read::GzDecoder::new(std::fs::File::open(&archive).map_err(|e| e.to_string())?);
        let mut t = tar::Archive::new(gz);
        for e in t.entries().map_err(|e| e.to_string())? {
            let mut e = e.map_err(|e| e.to_string())?;
            // unpack_in refuses paths that leave the folder.
            if !e.unpack_in(&staging).map_err(|e| e.to_string())? {
                return Err("magnitude-verify: unsafe path".into());
            }
        }
        for f in REQUIRED {
            if !staging.join(f).exists() {
                return Err(format!("magnitude-verify: missing {f}"));
            }
        }
        for f in SIGNED {
            if !authenticode(&staging.join(f)) {
                return Err(format!("magnitude-verify: signature of {f}"));
            }
        }
        let mut c = crate::util::hidden(staging.join("magnitude.exe"));
        c.args(["_verify-windows-installation"]).arg(&offer_file).arg(&archive).args(["stable", "cli-only"]).envs(child_env(dir, None));
        let (ok, out) = crate::util::run_capture(c, Duration::from_secs(120));
        if !ok {
            return Err(format!("magnitude-verify: publisher signature {}", out.trim().chars().take(300).collect::<String>()));
        }
        let mut c = crate::util::hidden(staging.join("magnitude.exe"));
        c.arg("--version").envs(child_env(dir, None));
        let (_, out) = crate::util::run_capture(c, Duration::from_secs(60));
        if out.trim() != version {
            return Err(format!("magnitude-verify: reports {}", out.trim()));
        }
        let target = cli_root(dir).join(&version);
        let _ = std::fs::remove_dir_all(&target);
        std::fs::rename(&staging, &target).map_err(|e| e.to_string())?;
        std::fs::write(cli_root(dir).join("current"), &version).map_err(|e| e.to_string())
    })();
    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_file(&archive);
    let _ = std::fs::remove_file(&offer_file);
    result?;
    write_config(dir, &version);
    installed(dir).map(|x| x.1).ok_or_else(|| "magnitude-missing".into())
}

/// Magnitude keeps `state` private to itself and refuses to start ("couldn't take ownership of its
/// data folder") when something else created it. Nakhla AI 2.0.0 and 2.0.1 did, importing from 1.x.
/// Such a folder never got Magnitude's own lock file: it is set aside and Magnitude makes a new one.
fn heal_state(dir: &Path) {
    let data = home(dir).join(".magnitude");
    let state = data.join("state");
    if !state.is_dir() || state.join("application.lock").exists() {
        return;
    }
    let aside = (0..100).map(|n| data.join(format!("state-imported{}", if n == 0 { String::new() } else { format!("-{n}") }))).find(|p| !p.exists());
    if let Some(p) = aside {
        let _ = std::fs::rename(&state, p);
    }
}

pub fn launch(dir: &Path) -> Result<(Launch, Connection), String> {
    let (version, exe) = installed(dir).ok_or("magnitude-missing")?;
    write_config(dir, &version);
    heal_state(dir);
    let host = dir.join("nakhla-host.ps1");
    std::fs::write(&host, HOST_PS1).map_err(|e| e.to_string())?;
    let port = crate::util::free_port();
    let mut env = child_env(dir, Some(port));
    // PowerShell keeps the user's own profile; only magnitude.exe gets the app's folder.
    env.retain(|(k, _)| k != "HOME" && k != "USERPROFILE");
    env.push(("NAKHLA_MAGNITUDE_HOME".into(), home(dir).to_string_lossy().into_owned()));
    let launch = Launch {
        program: powershell(),
        args: vec!["-NoProfile".into(), "-NonInteractive".into(), "-ExecutionPolicy".into(), "Bypass".into(), "-WindowStyle".into(), "Hidden".into(), "-File".into(), host.to_string_lossy().into(), "-Exe".into(), exe.to_string_lossy().into()],
        env,
        cwd: dir.to_path_buf(),
        health: format!("http://127.0.0.1:{port}/health"),
        // The first start measures the card and can take minutes.
        start_timeout: Duration::from_secs(360),
    };
    Ok((launch, Connection { engine: "magnitude".into(), base: format!("http://127.0.0.1:{port}/inference/v1"), key: None, model: String::new(), model_id: String::new(), port, vision: false }))
}

/// One CLI command against the running server, answered as JSON.
pub fn cli(dir: &Path, port: u16, args: &[&str], timeout: Duration) -> Result<Value, String> {
    let (_, exe) = installed(dir).ok_or("magnitude-missing")?;
    let mut c = crate::util::hidden(&exe);
    c.args(args).arg("--json").envs(child_env(dir, Some(port))).current_dir(exe.parent().unwrap());
    let (ok, out) = crate::util::run_capture(c, timeout);
    let json = out.find('{').and_then(|a| out.rfind('}').map(|b| &out[a..=b])).and_then(|s| serde_json::from_str::<Value>(s).ok());
    match json {
        Some(j) => Ok(j),
        None if ok => Ok(Value::Null),
        None => Err(format!("magnitude-cli: {}", out.trim().chars().take(400).collect::<String>())),
    }
}

/// Loads a model now, so the first message does not wait; a model that does not load is an error.
pub fn load(dir: &Path, port: u16, model: &str) -> Result<(), String> {
    let (_, exe) = installed(dir).ok_or("magnitude-missing")?;
    let mut c = crate::util::hidden(&exe);
    c.args(["models", "load", model, "--json"]).envs(child_env(dir, Some(port))).current_dir(exe.parent().unwrap());
    let (ok, out) = crate::util::run_capture(c, Duration::from_secs(600));
    if ok { Ok(()) } else { Err(format!("magnitude-load\n{}", out.trim().chars().take(400).collect::<String>())) }
}

/// Magnitude measures the card after its first start and lists nothing until then: how far it is.
pub fn preparing(list: &Value) -> Value {
    let p = &list["preparation"];
    let (m, a) = (&p["measurement"], &p["assessment"]);
    if m["_tag"] == "Measuring" {
        return json!({"done": m["progress"]["completed"].as_u64().unwrap_or(0), "total": m["progress"]["total"].as_u64().unwrap_or(0)});
    }
    if a["complete"] == false || p["discovery"]["complete"] == false {
        return json!({"done": a["settledModels"].as_u64().unwrap_or(0), "total": a["totalModels"].as_u64().unwrap_or(0)});
    }
    Value::Null
}

/// One model in the shape the pages use.
pub fn shape(x: &Value, downloaded: bool) -> Value {
    let pres = &x["presentation"];
    let ex = &x["explore"];
    let a = &x["servingState"]["assessment"];
    let acq = &x["acquisitionState"];
    let speed = a["residency"]["performance"]["samples"][0]["estimatedTokensPerSecond"].as_f64().map(|s| s.round());
    let name = [pres["displayName"].as_str(), pres["variantLabel"].as_str()].iter().flatten().cloned().collect::<Vec<_>>().join(" ");
    json!({
        "id": x["modelId"], "name": name, "maker": pres["developer"]["name"], "license": pres["license"],
        "size": ex["quant"]["downloadBytes"].as_u64().or(x["storageBytes"].as_u64()).unwrap_or(0),
        "fit": if a["_tag"] == "Fits" { if a["placement"]["hostBytes"].as_u64().unwrap_or(0) > 0 { "mixed" } else { "gpu" } } else { "no" },
        "speed": speed, "intelligence": ex["intelligence"],
        "installed": downloaded,
        "state": acq["_tag"].as_str().unwrap_or(if downloaded { "Installed" } else { "Available" }),
        "progress": if acq["progress"].is_object() { json!({"done": acq["progress"]["completedBytes"], "total": acq["progress"]["totalBytes"]}) } else { Value::Null },
    })
}

/// Downloaded models + Magnitude's recommendations for this computer.
pub fn list_models(dir: &Path, port: u16) -> Value {
    let (rec, loc) = std::thread::scope(|s| {
        let r = s.spawn(|| cli(dir, port, &["models", "recommend", "--limit", "12"], Duration::from_secs(60)));
        let l = cli(dir, port, &["models", "list"], Duration::from_secs(60));
        (r.join().unwrap_or_else(|_| Err("magnitude-cli".into())), l)
    });
    let error = loc.as_ref().err().or(rec.as_ref().err()).cloned();
    let (rec, loc) = (rec.unwrap_or(Value::Null), loc.unwrap_or(Value::Null));
    let mut out: Vec<Value> = vec![];
    for m in loc["models"].as_array().into_iter().flatten().filter(|m| m["modelId"].is_string()) {
        let done = m["acquisitionState"].is_null() || m["acquisitionState"]["_tag"] == "Installed";
        out.push(shape(m, done));
    }
    let rec_ids: Vec<Value> = rec["models"].as_array().into_iter().flatten().map(|r| r["model"]["modelId"].clone()).collect();
    for r in rec["models"].as_array().into_iter().flatten() {
        if !out.iter().any(|m| m["id"] == r["model"]["modelId"]) {
            out.push(shape(&r["model"], false));
        }
    }
    for m in &mut out {
        m["recommended"] = json!(rec_ids.contains(&m["id"]));
    }
    // The suggestion: runs fully on the card at a usable speed, the smartest of those.
    let best = out
        .iter()
        .filter(|m| m["fit"] == "gpu" && m["speed"].as_f64().is_none_or(|s| s >= 15.0))
        .max_by(|a, b| a["intelligence"].as_f64().unwrap_or(0.0).total_cmp(&b["intelligence"].as_f64().unwrap_or(0.0)))
        .map(|m| m["id"].clone());
    json!({"models": out, "recommended": best, "preparing": preparing(&loc), "error": error, "initializing": rec["initializing"].as_bool().unwrap_or(false) || loc["initializing"].as_bool().unwrap_or(false)})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offer_checks() {
        let good = json!({"release": {"version": "0.3.38", "bytes": 1000, "sha256": "a".repeat(64)}, "download": "https://github.com/magnitudedev/magnitude/releases/download/v0.3.38/m.tar.gz"});
        assert_eq!(check_offer(&good).unwrap().0, "0.3.38");
        let mut bad = good.clone();
        bad["download"] = json!("https://evil.example/m.tar.gz");
        assert!(check_offer(&bad).is_err());
        let mut bad = good.clone();
        bad["release"]["sha256"] = json!("xyz");
        assert!(check_offer(&bad).is_err());
    }
    #[test]
    fn a_state_folder_magnitude_did_not_make_is_set_aside() {
        let dir = std::env::temp_dir().join(format!("nakhla-mag-{}", crate::util::now_ms()));
        let data = home(&dir).join(".magnitude");
        std::fs::create_dir_all(data.join("state")).unwrap();
        std::fs::write(data.join("state/models.json"), b"{}").unwrap();
        heal_state(&dir);
        assert!(!data.join("state").exists() && data.join("state-imported/models.json").exists());
        // Its own folder (with its lock file) stays.
        std::fs::create_dir_all(data.join("state")).unwrap();
        std::fs::write(data.join("state/application.lock"), b"").unwrap();
        heal_state(&dir);
        assert!(data.join("state/application.lock").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn says_when_it_still_measures_the_card() {
        let l = json!({"preparation": {"discovery": {"complete": true}, "assessment": {"complete": false, "settledModels": 26, "totalModels": 55}, "measurement": {"_tag": "Measuring", "progress": {"completed": 3, "total": 121}}}});
        assert_eq!(preparing(&l), json!({"done": 3, "total": 121}));
        assert_eq!(preparing(&json!({"preparation": {"discovery": {"complete": true}, "assessment": {"complete": true}, "measurement": {"_tag": "Measured"}}})), Value::Null);
        assert_eq!(preparing(&Value::Null), Value::Null);
    }
    #[test]
    fn host_script_is_bundled() {
        assert!(HOST_PS1.contains("JobObject") && HOST_PS1.contains("MAGNITUDE_CLI_LAUNCHER_PROTOCOL"));
    }
}
