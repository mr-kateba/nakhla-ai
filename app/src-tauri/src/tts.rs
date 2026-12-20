//! Reading replies aloud with a voice that ships with the app (port of the Electron app's tts.js),
//! so it works on any Windows (the Windows voices need the Arabic speech pack).
//! - Program: Piper (MIT), release 2023.11.14-2, the last one under MIT; its archive holds
//!   espeak-ng's data and libtashkeel (adds the Arabic diacritics). Size and sha256 fixed here.
//! - Voice: ar_JO "kareem" (medium) from rhasspy/piper-voices, pinned to v1.0.0, sha256 from HF.
//! - Speaking: piper.exe with fixed arguments; the text goes in on stdin (one line) and the WAV is
//!   written to a file (piper's stdout is in text mode on Windows). Nothing from the text reaches
//!   the command line.
//! - A Piper and voice the Electron app downloaded are used in place (read only).

use crate::voice::{find_file, old_roots};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

const PROGRAM: (&str, u64, &str) = ("piper_windows_amd64.zip", 22477236, "f3c58906402b24f3a96d92145f58acba6d86c9b5db896d207f78dc80811efcea");
const EXE: &str = if cfg!(windows) { "piper.exe" } else { "piper" };
const VOICE_REPO: &str = "rhasspy/piper-voices";
const VOICE_REV: &str = "v1.0.0";
const VOICE_DIR: &str = "ar/ar_JO/kareem/medium";
pub const VOICE: &str = "ar_JO-kareem-medium.onnx";
pub const MAX_CHARS: usize = 2000; // one call; the page sends a long reply in pieces
const TIMEOUT: Duration = Duration::from_secs(120);

fn release() -> String {
    std::env::var("NAKHLA_AI_PIPER_BASE").unwrap_or_else(|_| "https://github.com/rhasspy/piper/releases/download/2023.11.14-2".into()).trim_end_matches('/').to_string()
}
fn hf() -> String {
    std::env::var("NAKHLA_AI_HF_ENDPOINT").unwrap_or_else(|_| "https://huggingface.co".into()).trim_end_matches('/').to_string()
}

fn roots(data: &Path) -> Vec<PathBuf> {
    let mut v = vec![data.join("tts")];
    v.extend(old_roots().into_iter().map(|r| r.join("tts")));
    v
}

pub fn installed_exe(data: &Path) -> Option<PathBuf> {
    roots(data).iter().find_map(|r| find_file(&r.join("bin"), EXE, 3))
}

fn with_json(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".json");
    PathBuf::from(s)
}

pub fn voice_file(data: &Path) -> Option<PathBuf> {
    roots(data).iter().map(|r| r.join("voices").join(VOICE)).find(|p| p.is_file() && with_json(p).is_file())
}

pub fn status(data: &Path) -> Value {
    json!({"installed": installed_exe(data).is_some() && voice_file(data).is_some()})
}

/// (model size, model sha256, config size) from Hugging Face's file list.
fn voice_files() -> Result<(u64, Option<String>, u64), String> {
    let list = crate::util::get_json(&format!("{}/api/models/{VOICE_REPO}/tree/{VOICE_REV}/{VOICE_DIR}", hf())).map_err(|e| format!("tts-install: {e}"))?;
    let find = |n: String| list.as_array().into_iter().flatten().find(|f| f["path"] == json!(format!("{VOICE_DIR}/{n}"))).cloned();
    let model = find(VOICE.into()).filter(|m| m["lfs"].is_object()).ok_or("tts-install: voice files not found")?;
    let config = find(format!("{VOICE}.json")).ok_or("tts-install: voice files not found")?;
    Ok((model["lfs"]["size"].as_u64().unwrap_or(0), model["lfs"]["oid"].as_str().map(String::from), config["size"].as_u64().unwrap_or(0)))
}

/// What the download would be, in bytes (for the consent text).
pub fn plan() -> Result<Value, String> {
    let (m, _, c) = voice_files()?;
    Ok(json!({"bytes": PROGRAM.1 + m + c}))
}

/// `progress(stage, done, total)`, stage "program" | "voice".
pub fn install(data: &Path, cancel: &AtomicBool, mut progress: impl FnMut(&str, u64, u64)) -> Result<Value, String> {
    let root = data.join("tts");
    if installed_exe(data).is_none() {
        let file = root.join("downloads").join(PROGRAM.0);
        crate::download::download(&format!("{}/{}", release(), PROGRAM.0), &file, Some(PROGRAM.1), Some(PROGRAM.2), cancel, |d, t| progress("program", d, t)).map_err(|e| e.to_string())?;
        let target = root.join("bin");
        let temp = root.join("bin.partial");
        let _ = std::fs::remove_dir_all(&temp);
        crate::engines::unzip(&file, &temp)?;
        if find_file(&temp, EXE, 3).is_none() {
            return Err(format!("tts-install: {EXE} not in {}", PROGRAM.0));
        }
        let _ = std::fs::remove_dir_all(&target);
        move_dir(&temp, &target).map_err(|e| format!("tts-install: {e}"))?;
        let _ = std::fs::remove_file(&file);
    }
    if voice_file(data).is_none() {
        let (msize, msha, csize) = voice_files()?;
        let model = root.join("voices").join(VOICE);
        let config = with_json(&model);
        let base = format!("{}/{VOICE_REPO}/resolve/{VOICE_REV}/{VOICE_DIR}", hf());
        crate::download::download(&format!("{base}/{VOICE}.json"), &config, Some(csize), None, cancel, |_, _| {}).map_err(|e| e.to_string())?;
        if serde_json::from_slice::<Value>(&std::fs::read(&config).unwrap_or_default()).is_err() {
            let _ = std::fs::remove_file(&config);
            return Err("tts-install: voice settings file is not JSON".into());
        }
        crate::download::download(&format!("{base}/{VOICE}"), &model, Some(msize), msha.as_deref(), cancel, |d, t| progress("voice", d, t)).map_err(|e| e.to_string())?;
    }
    Ok(status(data))
}

/// Renames a folder; a virus scanner may still hold the new program for a moment, so it is tried a
/// few times and then copied instead.
fn move_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    for _ in 0..10 {
        if std::fs::rename(from, to).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    copy_dir(from, to)?;
    let _ = std::fs::remove_dir_all(from);
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let p = e.path();
        if p.is_dir() {
            copy_dir(&p, &to.join(e.file_name()))?;
        } else {
            std::fs::copy(&p, to.join(e.file_name()))?;
        }
    }
    Ok(())
}

/// One line for piper: no control characters, spaces squeezed, at most MAX_CHARS characters.
pub fn clean_line(text: &str) -> String {
    let t: String = text.chars().map(|c| if (c as u32) < 0x20 || c == '\u{7f}' { ' ' } else { c }).collect();
    t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_CHARS).collect()
}

/// Text -> WAV bytes (empty for empty text).
pub fn synth(data: &Path, text: &str) -> Result<Vec<u8>, String> {
    let (Some(exe), Some(voice)) = (installed_exe(data), voice_file(data)) else { return Err("tts-missing".into()) };
    let line = clean_line(text);
    if line.is_empty() {
        return Ok(vec![]);
    }
    let out = std::env::temp_dir().join(format!("nakhla-tts-{}-{}.wav", std::process::id(), crate::util::random_hex(6)));
    let err_file = with_json(&out);
    let mut child = crate::util::hidden(&exe)
        .args([std::ffi::OsStr::new("--model"), voice.as_os_str(), std::ffi::OsStr::new("--output_file"), out.as_os_str(), std::ffi::OsStr::new("--quiet")])
        .current_dir(exe.parent().unwrap_or(Path::new(".")))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&err_file).map(Stdio::from).unwrap_or(Stdio::null()))
        .spawn()
        .map_err(|e| format!("tts-failed: {e}"))?;
    if let Some(mut si) = child.stdin.take() {
        let _ = si.write_all(format!("{line}\n").as_bytes()); // a crash before reading shows in the exit code
    }
    let t0 = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.code(),
            Ok(None) if t0.elapsed() > TIMEOUT => {
                crate::util::kill_child(&mut child);
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break None,
        }
    };
    let wav = std::fs::read(&out).unwrap_or_default();
    let err = std::fs::read_to_string(&err_file).unwrap_or_default();
    let _ = std::fs::remove_file(&out);
    let _ = std::fs::remove_file(&err_file);
    if code != Some(0) || wav.len() < 44 || &wav[0..4] != b"RIFF" {
        return Err(format!("tts-failed: {}", if err.trim().is_empty() { format!("exit {code:?}") } else { err.chars().rev().take(600).collect::<Vec<_>>().into_iter().rev().collect() }));
    }
    Ok(wav)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_is_cleaned() {
        assert_eq!(clean_line("  مرحبا\n\tبك\u{7}  "), "مرحبا بك");
        assert_eq!(clean_line(&"ا".repeat(3000)).chars().count(), MAX_CHARS);
        assert_eq!(clean_line(" \n "), "");
    }

    #[test]
    fn folder_moves() {
        let tmp = std::env::temp_dir().join(format!("nakhla-tts-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(tmp.join("a/piper/data")).unwrap();
        std::fs::write(tmp.join("a/piper/data/x.txt"), b"x").unwrap();
        move_dir(&tmp.join("a"), &tmp.join("b")).unwrap();
        assert!(tmp.join("b/piper/data/x.txt").is_file() && !tmp.join("a").exists());
        copy_dir(&tmp.join("b"), &tmp.join("c")).unwrap();
        assert_eq!(std::fs::read(tmp.join("c/piper/data/x.txt")).unwrap(), b"x");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn missing_voice_is_an_error() {
        // (no Piper in the test folders, nor in the Electron folders of a build machine)
        let data = std::env::temp_dir().join("nakhla-no-such-data");
        if installed_exe(&data).is_none() {
            assert_eq!(status(&data)["installed"], json!(false));
            assert_eq!(synth(&data, "مرحبا").unwrap_err(), "tts-missing");
        }
    }
}
