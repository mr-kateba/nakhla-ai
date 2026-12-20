//! What this computer has: NVIDIA card (name, VRAM, driver, CUDA level), RAM, free disk.

use serde::Serialize;
use std::path::Path;
use std::time::Duration;

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub vram_mb: u64,
    pub vram_free_mb: u64,
    pub driver: String,
    pub cuda_major: u32,
    pub cuda_minor: u32,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Hardware {
    pub gpu: Option<Gpu>,
    pub ram_mb: u64,
    pub ram_free_mb: u64,
    pub disk_free_mb: u64,
    pub cpu_threads: u32,
    pub cpu: String,
}

/// `nvidia-smi --query-gpu=name,memory.total,memory.free,driver_version --format=csv,noheader,nounits`
pub fn parse_smi_query(text: &str) -> Option<Gpu> {
    let line = text.lines().map(str::trim).find(|l| l.contains(','))?;
    let f: Vec<&str> = line.split(',').map(str::trim).collect();
    if f.len() < 4 {
        return None;
    }
    Some(Gpu { name: f[0].into(), vram_mb: f[1].parse().ok()?, vram_free_mb: f[2].parse().unwrap_or(0), driver: f[3].into(), ..Default::default() })
}

/// The "CUDA Version: 13.0" in nvidia-smi's banner: the newest CUDA the driver runs.
pub fn parse_cuda_version(text: &str) -> Option<(u32, u32)> {
    // Older drivers: "CUDA Version: 12.8"; newer: "CUDA UMD Version: 13.4".
    let (i, n) = ["CUDA Version:", "CUDA UMD Version:"].iter().find_map(|k| text.find(k).map(|i| (i, k.len())))?;
    let rest = text[i + n..].trim_start();
    let v: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let mut it = v.split('.');
    Some((it.next()?.parse().ok()?, it.next().unwrap_or("0").parse().unwrap_or(0)))
}

/// When the banner has no CUDA line: the CUDA major version a driver of this branch supports.
pub fn cuda_from_driver(driver: &str) -> u32 {
    match driver.split('.').next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0) {
        d if d >= 580 => 13,
        d if d >= 525 => 12,
        d if d >= 450 => 11,
        _ => 0,
    }
}

fn smi() -> Option<std::path::PathBuf> {
    let sys = std::env::var_os("SystemRoot").map(|r| Path::new(&r).join("System32").join("nvidia-smi.exe"));
    if let Some(p) = sys.filter(|p| p.exists()) {
        return Some(p);
    }
    Some("nvidia-smi".into())
}

pub fn gpu() -> Option<Gpu> {
    if let Ok(fake) = std::env::var("NAKHLA_AI_FAKE_GPU") {
        // Tests: "name,vram_mb,cuda_major" or "none".
        if fake == "none" {
            return None;
        }
        let f: Vec<&str> = fake.split(',').collect();
        return Some(Gpu { name: f[0].into(), vram_mb: f.get(1)?.parse().ok()?, vram_free_mb: f.get(1)?.parse().ok()?, driver: "test".into(), cuda_major: f.get(2).and_then(|v| v.parse().ok()).unwrap_or(12), cuda_minor: 0 });
    }
    let exe = smi()?;
    let mut q = crate::util::hidden(&exe);
    q.args(["--query-gpu=name,memory.total,memory.free,driver_version", "--format=csv,noheader,nounits"]);
    let (ok, text) = crate::util::run_capture(q, Duration::from_secs(15));
    if !ok {
        return None;
    }
    let mut g = parse_smi_query(&text)?;
    let (_, banner) = crate::util::run_capture(crate::util::hidden(&exe), Duration::from_secs(15));
    if let Some((a, b)) = parse_cuda_version(&banner) {
        g.cuda_major = a;
        g.cuda_minor = b;
    } else {
        g.cuda_major = cuda_from_driver(&g.driver);
    }
    Some(g)
}

/// (total, available) system memory in MB.
pub fn memory_mb() -> (u64, u64) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut m) != 0 {
            return (m.ullTotalPhys / 1_048_576, m.ullAvailPhys / 1_048_576);
        }
    }
    (0, 0)
}

pub fn detect(data_dir: &Path) -> Hardware {
    let (ram, ram_free) = memory_mb();
    Hardware {
        gpu: gpu(),
        ram_mb: ram,
        ram_free_mb: ram_free,
        disk_free_mb: crate::util::free_bytes(data_dir) / 1_048_576,
        cpu_threads: std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1),
        cpu: cpu_name().unwrap_or_else(|| std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_nvidia_smi() {
        let g = parse_smi_query("NVIDIA GeForce RTX 5070, 12227, 10316, 617.42\r\n").unwrap();
        assert_eq!(g.name, "NVIDIA GeForce RTX 5070");
        assert_eq!((g.vram_mb, g.vram_free_mb), (12227, 10316));
        assert_eq!(parse_cuda_version("| NVIDIA-SMI 617.42   Driver Version: 617.42   CUDA Version: 13.1     |"), Some((13, 1)));
        assert_eq!(parse_cuda_version("| NVIDIA-SMI 617.42   KMD Version: 617.42   CUDA UMD Version: 13.4     |"), Some((13, 4)));
        assert_eq!(parse_cuda_version("nothing"), None);
        assert_eq!((cuda_from_driver("617.42"), cuda_from_driver("560.94"), cuda_from_driver("")), (13, 12, 0));
        assert!(parse_smi_query("").is_none());
    }
    #[test]
    fn memory_is_read() {
        let (t, a) = memory_mb();
        assert!(t > 0 && a > 0 && a <= t);
    }
}

/// The processor's marketing name ("13th Gen Intel(R) Core(TM) i5-13400F"), from the registry;
/// PROCESSOR_IDENTIFIER only says "Intel64 Family 6 Model 151 …".
fn cpu_name() -> Option<String> {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
        let w = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (key, val) = (w(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"), w("ProcessorNameString"));
        let mut buf = [0u16; 256];
        let mut len = (buf.len() * 2) as u32;
        if RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), val.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) == 0 {
            let n = (len as usize / 2).saturating_sub(1).min(buf.len());
            let s = String::from_utf16_lossy(&buf[..n]).trim().to_string();
            return (!s.is_empty()).then_some(s);
        }
    }
    None
}
