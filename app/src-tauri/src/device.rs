//! "جهازي": live hardware readings (GPU via nvidia-smi, CPU load, RAM, disk, CPU temperature from
//! LibreHardwareMonitor), temperature alerts, the hardware summary for the model, the benchmark,
//! and the local OpenAI-compatible API switch for other programs (ports of the Electron
//! monitor.js, hardware/*, benchmark.js and the api:* handlers).
//!
//! Sampling runs only while a page watches (`device_start(client, interval)`; the fastest interval
//! wins). While the engine runs and nobody watches, a light GPU check every 10 s keeps alerts working.
//! Events: `device-sample` (one sample, Electron field names) and `device-alerts` ([{code, level, value}]).

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};

pub const HISTORY_SEC: u32 = 300;
const INTERVALS: [u64; 4] = [500, 1000, 2000, 5000];
const BACKGROUND_MS: u64 = 10_000;
const LHM_RETRY_MS: u128 = 10_000;
const LHM_PORT: u16 = 8085;

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GpuSample {
    pub util: Option<f64>,
    pub mem_used: Option<f64>,
    pub mem_total: Option<f64>,
    pub temp: Option<f64>,
    pub power: Option<f64>,
    pub power_limit: Option<f64>,
    pub fan: Option<f64>,
    pub pstate: Option<String>,
    pub clock_mhz: Option<f64>,
    pub mem_clock_mhz: Option<f64>,
    pub reasons: HashMap<String, bool>,
}

const GPU_FIELDS: &str = "utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw,power.limit,fan.speed,pstate,clocks.gr,clocks.mem,clocks_throttle_reasons.gpu_idle,clocks_throttle_reasons.hw_slowdown,clocks_throttle_reasons.sw_thermal_slowdown,clocks_throttle_reasons.hw_thermal_slowdown,clocks_throttle_reasons.hw_power_brake_slowdown,clocks_throttle_reasons.sw_power_cap";
const REASONS: [&str; 6] = ["gpu_idle", "hw_slowdown", "sw_thermal_slowdown", "hw_thermal_slowdown", "hw_power_brake_slowdown", "sw_power_cap"];

/// One line of `nvidia-smi --query-gpu=<GPU_FIELDS> --format=csv,noheader,nounits`.
/// "[N/A]" / "[Not Supported]" become None.
pub fn parse_gpu_sample(text: &str) -> Option<GpuSample> {
    let line = text.lines().map(str::trim).find(|l| l.contains(','))?;
    let f: Vec<&str> = line.split(',').map(str::trim).collect();
    if f.len() < 10 {
        return None;
    }
    let n = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok());
    let mut reasons = HashMap::new();
    for (k, name) in REASONS.iter().enumerate() {
        if let Some(v) = f.get(10 + k) {
            reasons.insert(name.to_string(), v.eq_ignore_ascii_case("Active"));
        }
    }
    Some(GpuSample {
        util: n(0),
        mem_used: n(1),
        mem_total: n(2),
        temp: n(3),
        power: n(4),
        power_limit: n(5),
        fan: n(6),
        pstate: f.get(7).filter(|v| v.starts_with('P')).map(|v| v.to_string()),
        clock_mhz: n(8),
        mem_clock_mhz: n(9),
        reasons,
    })
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TempLimits {
    pub shutdown: Option<f64>,
    pub slowdown: Option<f64>,
    pub max_operating: Option<f64>,
}

/// `nvidia-smi -q -d TEMPERATURE`: "GPU Shutdown Temp : 98 C", "GPU Max Operating Temp : 93 C".
pub fn parse_temp_limits(text: &str) -> TempLimits {
    let get = |key: &str| {
        text.lines().find(|l| l.trim_start().starts_with(key)).and_then(|l| l.split(':').nth(1)).and_then(|v| v.trim().trim_end_matches('C').trim().parse::<f64>().ok())
    };
    TempLimits { shutdown: get("GPU Shutdown Temp"), slowdown: get("GPU Slowdown Temp"), max_operating: get("GPU Max Operating Temp") }
}

fn smi() -> std::path::PathBuf {
    let sys = std::env::var_os("SystemRoot").map(|r| std::path::Path::new(&r).join("System32").join("nvidia-smi.exe"));
    sys.filter(|p| p.exists()).unwrap_or_else(|| "nvidia-smi".into())
}

fn smi_run(args: &[&str]) -> Option<String> {
    if std::env::var_os("NAKHLA_AI_FAKE_GPU").is_some() {
        return None; // tests with a pretend card never call the real one
    }
    let mut c = crate::util::hidden(smi());
    c.args(args);
    let (ok, out) = crate::util::run_capture(c, Duration::from_secs(8));
    ok.then_some(out)
}

pub fn sample_gpu() -> Option<GpuSample> {
    parse_gpu_sample(&smi_run(&[&format!("--query-gpu={GPU_FIELDS}"), "--format=csv,noheader,nounits"])?)
}

/// Card memory used by one process (MB), from `--query-compute-apps=pid,used_memory`.
pub fn parse_process_vram(text: &str, pid: u32) -> Option<f64> {
    text.lines().find_map(|l| {
        let mut it = l.split(',').map(str::trim);
        (it.next()?.parse::<u32>().ok()? == pid).then(|| it.next()?.parse::<f64>().ok()).flatten()
    })
}

// ---------- CPU, memory, LibreHardwareMonitor ----------

/// (idle, total) CPU time since boot, in 100 ns units.
fn cpu_times() -> Option<(u64, u64)> {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::GetSystemTimes;
        let (mut i, mut k, mut u): (FILETIME, FILETIME, FILETIME) = std::mem::zeroed();
        if GetSystemTimes(&mut i, &mut k, &mut u) != 0 {
            let v = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
            // Kernel time includes idle time.
            return Some((v(i), v(k) + v(u)));
        }
    }
    None
}

/// Busy percentage between two (idle, total) readings.
pub fn cpu_percent(a: (u64, u64), b: (u64, u64)) -> Option<f64> {
    let total = b.1.checked_sub(a.1)?;
    let idle = b.0.checked_sub(a.0)?;
    (total > 0).then(|| ((total - idle.min(total)) as f64 * 100.0 / total as f64).clamp(0.0, 100.0))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lhm {
    pub status: String, // ok | off | auth | no-sensor
    pub temp_c: Option<f64>,
    pub power_w: Option<f64>,
}

fn find_cpu(node: &Value) -> Option<&Value> {
    let id = node["HardwareId"].as_str().unwrap_or("");
    let is_cpu = (id.starts_with("/intelcpu/") || id.starts_with("/amdcpu/")) && id.rsplit('/').next().is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    if is_cpu {
        return Some(node);
    }
    node["Children"].as_array()?.iter().find_map(find_cpu)
}

fn sensors<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
    if node["SensorId"].is_string() && node["RawValue"].is_number() {
        out.push(node);
    }
    for c in node["Children"].as_array().into_iter().flatten() {
        sensors(c, out);
    }
}

/// CPU package temperature and power from LibreHardwareMonitor's `/data.json` tree.
pub fn lhm_from_tree(tree: &Value) -> Lhm {
    let Some(cpu) = find_cpu(tree) else { return Lhm { status: "no-sensor".into(), ..Default::default() } };
    let mut list = vec![];
    sensors(cpu, &mut list);
    let pick = |ty: &str, names: &[&str]| names.iter().find_map(|n| list.iter().find(|s| s["Type"] == ty && s["Text"] == *n).and_then(|s| s["RawValue"].as_f64()));
    let temp_c = pick("Temperature", &["CPU Package", "Core (Tctl/Tdie)", "Core Max", "Tctl", "Tdie"]);
    let power_w = pick("Power", &["CPU Package", "Package"]);
    Lhm { status: if temp_c.is_some() || power_w.is_some() { "ok" } else { "no-sensor" }.into(), temp_c, power_w }
}

fn read_lhm(port: u16) -> Lhm {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_millis(800)).build();
    match agent.get(&format!("http://127.0.0.1:{port}/data.json")).call() {
        Ok(r) => r.into_json::<Value>().map(|t| lhm_from_tree(&t)).unwrap_or(Lhm { status: "off".into(), ..Default::default() }),
        Err(ureq::Error::Status(401, _)) => Lhm { status: "auth".into(), ..Default::default() },
        Err(_) => Lhm { status: "off".into(), ..Default::default() },
    }
}

// ---------- thresholds and alerts ----------

/// Warn / danger GPU temperatures from the card's own maximum (else 80/88 °C).
pub fn thresholds(limits: &TempLimits) -> Value {
    let max = limits.max_operating.or(limits.slowdown);
    let danger = max.unwrap_or(88.0);
    let warn = max.map(|m| m - 5.0).unwrap_or(80.0);
    json!({"gpuTempWarn": warn, "gpuTempDanger": danger, "source": if max.is_some() { "card" } else { "default" }})
}

/// Alert codes for one GPU reading: gpu-temp, thermal-slowdown, hw-slowdown, vram-full.
pub fn alerts_for(g: &GpuSample, th: &Value, engine_running: bool) -> Vec<Value> {
    let mut out = vec![];
    let (warn, danger) = (th["gpuTempWarn"].as_f64().unwrap_or(80.0), th["gpuTempDanger"].as_f64().unwrap_or(88.0));
    if let Some(t) = g.temp {
        if t >= danger {
            out.push(json!({"code": "gpu-temp", "level": "danger", "value": t}));
        } else if t >= warn {
            out.push(json!({"code": "gpu-temp", "level": "warn", "value": t}));
        }
    }
    let r = |k: &str| g.reasons.get(k).copied().unwrap_or(false);
    if r("hw_thermal_slowdown") || r("sw_thermal_slowdown") {
        out.push(json!({"code": "thermal-slowdown", "level": "danger"}));
    } else if r("hw_slowdown") || r("hw_power_brake_slowdown") {
        out.push(json!({"code": "hw-slowdown", "level": "warn"}));
    }
    // The card's memory is full while the model runs: Windows moves the model to normal memory.
    if let (true, Some(total), Some(used)) = (engine_running, g.mem_total, g.mem_used) {
        if total - used < 350.0 {
            out.push(json!({"code": "vram-full", "level": "warn", "value": (total - used).round()}));
        }
    }
    out
}

fn levels(a: &[Value]) -> Vec<(String, String)> {
    let mut v: Vec<_> = a.iter().map(|x| (x["code"].as_str().unwrap_or("").to_string(), x["level"].as_str().unwrap_or("").to_string())).collect();
    v.sort();
    v
}

// ---------- the monitor ----------

#[derive(Default)]
struct Inner {
    clients: HashMap<String, u64>,
    last: Option<Value>,
    alerts: Vec<Value>,
    cpu_prev: Option<(u64, u64)>,
    lhm: Option<Lhm>,
    lhm_at: Option<Instant>,
    limits: Option<TempLimits>,
    storage: Option<(Instant, Value)>,
    vram: Option<(Instant, Option<f64>)>,
    bg_at: Option<Instant>,
}

#[derive(Default)]
pub struct Monitor {
    inner: Mutex<Inner>,
}

pub type M<'a> = State<'a, Arc<Monitor>>;

impl Monitor {
    fn limits(&self, has_gpu: bool) -> TempLimits {
        if !has_gpu {
            return TempLimits::default();
        }
        if let Some(l) = self.inner.lock().unwrap().limits.clone() {
            return l;
        }
        let l = smi_run(&["-q", "-d", "TEMPERATURE"]).map(|t| parse_temp_limits(&t)).unwrap_or_default();
        self.inner.lock().unwrap().limits = Some(l.clone());
        l
    }

    fn interval(&self) -> Option<u64> {
        self.inner.lock().unwrap().clients.values().min().copied()
    }

    fn check_alerts(&self, app: &AppHandle, g: &GpuSample, th: &Value, running: bool) {
        let next = alerts_for(g, th, running);
        let mut i = self.inner.lock().unwrap();
        if levels(&next) != levels(&i.alerts) {
            i.alerts = next.clone();
            drop(i);
            let _ = app.emit("device-alerts", next);
        }
    }

    /// One full reading (used by the loop and by `device_sample`).
    fn tick(&self, st: &crate::App) -> Value {
        let hw = st.hw();
        let pid = st.engines.pid();
        let g = hw.gpu.as_ref().and_then(|_| sample_gpu());
        let now = cpu_times();
        let mut i = self.inner.lock().unwrap();
        let cpu = match (i.cpu_prev, now) {
            (Some(a), Some(b)) => cpu_percent(a, b),
            _ => None,
        };
        if now.is_some() {
            i.cpu_prev = now;
        }
        // LibreHardwareMonitor: asked again only every 10 s while it does not answer.
        let lhm_due = i.lhm.as_ref().is_none_or(|l| l.status == "ok") || i.lhm_at.is_none_or(|t| t.elapsed().as_millis() >= LHM_RETRY_MS);
        let storage_due = i.storage.as_ref().is_none_or(|(t, _)| t.elapsed() >= Duration::from_secs(30));
        let vram_due = pid.is_some() && hw.gpu.is_some() && i.vram.as_ref().is_none_or(|(t, _)| t.elapsed() >= Duration::from_secs(2));
        drop(i);
        if lhm_due {
            let l = read_lhm(LHM_PORT);
            let mut i = self.inner.lock().unwrap();
            i.lhm = Some(l);
            i.lhm_at = Some(Instant::now());
        }
        if storage_due {
            let models = st.models_dir();
            let v = json!({"freeBytes": crate::util::free_bytes(&st.dir), "modelsDir": models});
            self.inner.lock().unwrap().storage = Some((Instant::now(), v));
        }
        if vram_due {
            let v = smi_run(&["--query-compute-apps=pid,used_memory", "--format=csv,noheader,nounits"]).and_then(|t| parse_process_vram(&t, pid.unwrap_or(0)));
            self.inner.lock().unwrap().vram = Some((Instant::now(), v));
        }
        let (total, avail) = crate::hardware::memory_mb();
        let i = self.inner.lock().unwrap();
        let lhm = i.lhm.clone().unwrap_or_default();
        let vram = if pid.is_some() { i.vram.as_ref().and_then(|(_, v)| *v) } else { None };
        let sample = json!({
            "t": crate::util::now_ms(),
            "gpu": g,
            "cpu": {"total": cpu, "threads": hw.cpu_threads, "tempC": lhm.temp_c, "powerW": lhm.power_w, "sensor": lhm.status},
            "ram": {"totalBytes": total * 1_048_576, "usedBytes": (total - avail) * 1_048_576, "freeBytes": avail * 1_048_576},
            "server": {"running": pid.is_some(), "vramMB": vram, "vramSource": vram.map(|_| "nvidia-smi")},
            "storage": i.storage.as_ref().map(|(_, v)| v.clone()),
        });
        drop(i);
        self.inner.lock().unwrap().last = Some(sample.clone());
        sample
    }

    /// The sampling thread, started once from `run()`'s setup.
    pub fn spawn(self: &Arc<Self>, app: AppHandle, st: Arc<crate::App>) {
        let me = self.clone();
        std::thread::spawn(move || loop {
            match me.interval() {
                Some(ms) => {
                    let s = me.tick(&st);
                    let _ = app.emit("device-sample", &s);
                    if let Ok(g) = serde_json::from_value::<Option<GpuSampleIn>>(s["gpu"].clone()) {
                        if let Some(g) = g {
                            let th = thresholds(&me.limits(true));
                            me.check_alerts(&app, &g.into(), &th, s["server"]["running"].as_bool().unwrap_or(false));
                        }
                    }
                    std::thread::sleep(Duration::from_millis(ms));
                }
                None => {
                    let due = me.inner.lock().unwrap().bg_at.is_none_or(|t| t.elapsed() >= Duration::from_millis(BACKGROUND_MS));
                    if due && st.engines.pid().is_some() && st.hw().gpu.is_some() {
                        me.inner.lock().unwrap().bg_at = Some(Instant::now());
                        if let Some(g) = sample_gpu() {
                            let th = thresholds(&me.limits(true));
                            me.check_alerts(&app, &g, &th, true);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        });
    }
}

/// Reads a sample's gpu object back (camelCase) for the alert check.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct GpuSampleIn {
    temp: Option<f64>,
    mem_used: Option<f64>,
    mem_total: Option<f64>,
    #[serde(default)]
    reasons: HashMap<String, bool>,
}
impl From<GpuSampleIn> for GpuSample {
    fn from(g: GpuSampleIn) -> Self {
        GpuSample { temp: g.temp, mem_used: g.mem_used, mem_total: g.mem_total, reasons: g.reasons, ..Default::default() }
    }
}

/// Plain-text hardware summary for the model: readings only, no names or paths.
pub fn model_summary(hw: &crate::hardware::Hardware, g: Option<&GpuSample>, limits: &TempLimits, last: Option<&Value>) -> String {
    let mut lines = vec![];
    if let Some(gpu) = &hw.gpu {
        lines.push(format!("GPU: {}, driver {}, CUDA {}.{}", gpu.name, gpu.driver, gpu.cuda_major, gpu.cuda_minor));
        if let Some(g) = g {
            let part = |label: &str, v: Option<f64>, unit: &str| v.map(|v| format!("{label} {}{unit}", v.round()));
            let p: Vec<String> = [
                part("usage", g.util, "%"),
                g.mem_used.zip(g.mem_total).map(|(u, t)| format!("VRAM {:.1}/{:.1} GB", u / 1024.0, t / 1024.0)),
                part("temperature", g.temp, "°C"),
                part("power", g.power, " W"),
                g.power_limit.map(|v| format!("power limit {} W", v.round())),
                part("fan", g.fan, "%"),
                g.pstate.as_ref().map(|s| format!("state {s}")),
            ]
            .into_iter()
            .flatten()
            .collect();
            lines.push(p.join(", "));
            let mut r: Vec<&str> = g.reasons.iter().filter(|(k, v)| **v && k.as_str() != "gpu_idle").map(|(k, _)| k.as_str()).collect();
            r.sort();
            if !r.is_empty() {
                lines.push(format!("GPU clock slowdown reasons active: {}", r.join(", ")));
            }
        }
        if let Some(m) = limits.max_operating {
            lines.push(format!("GPU max operating temperature: {m}°C"));
        }
    } else {
        lines.push("No NVIDIA GPU detected; the model runs on the CPU.".into());
    }
    let cpu = last.and_then(|l| l["cpu"]["total"].as_f64()).map(|v| format!(", usage {}%", v.round())).unwrap_or_default();
    let temp = last.and_then(|l| l["cpu"]["tempC"].as_f64()).map(|v| format!(", temperature {}°C", v.round())).unwrap_or_default();
    let note = if temp.is_empty() { " CPU temperature is not available on Windows without a sensor driver." } else { "" };
    let name = if hw.cpu.is_empty() { "unknown" } else { hw.cpu.as_str() };
    lines.push(format!("CPU: {name}, {} threads{cpu}{temp}.{note}", hw.cpu_threads));
    lines.push(format!("RAM: {:.1}/{:.1} GB used", (hw.ram_mb - hw.ram_free_mb) as f64 / 1024.0, hw.ram_mb as f64 / 1024.0));
    lines.join("\n")
}

// ---------- benchmark ----------

const PARAGRAPH: &str = "تعتمد نماذج الذكاء الاصطناعي اللغوية على شبكات عصبية ضخمة تتعلم أنماط اللغة من كميات هائلة من النصوص، ثم تستخدم ما تعلمته لتوقع الكلمة التالية في الجملة. وعند تشغيل هذه النماذج على جهاز شخصي، تُحمَّل أوزانها في ذاكرة كرت الشاشة حتى يتمكن المعالج الرسومي من إجراء ملايين العمليات الحسابية في الثانية. ";

/// The benchmark prompt: a random tag first defeats llama-server's prompt cache.
pub fn bench_prompt(nonce: &str) -> String {
    format!("[{nonce}]\n{}\nلخّص النص السابق في فقرة واحدة.", PARAGRAPH.repeat(6))
}

/// Speeds from the reply: llama.cpp `timings`, else `usage` over the wall time.
pub fn bench_result(reply: &Value, seconds: f64) -> Value {
    let t = &reply["timings"];
    let gen_n = t["predicted_n"].as_f64().or(reply["usage"]["completion_tokens"].as_f64());
    json!({
        "promptTokens": t["prompt_n"].as_f64().or(reply["usage"]["prompt_tokens"].as_f64()),
        "promptPerSecond": t["prompt_per_second"].as_f64(),
        "genTokens": gen_n,
        "genPerSecond": t["predicted_per_second"].as_f64().or_else(|| gen_n.filter(|_| seconds > 0.0).map(|n| n / seconds)),
        "seconds": seconds,
    })
}

fn run_benchmark(st: &crate::App) -> Result<Value, String> {
    let c = st.engines.connection().ok_or("bench-not-ready")?;
    let has_gpu = st.hw().gpu.is_some();
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let peaks = Arc::new(Mutex::new((None::<f64>, None::<f64>)));
    let sampler = has_gpu.then(|| {
        let (done, peaks) = (done.clone(), peaks.clone());
        std::thread::spawn(move || {
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                if let Some(g) = sample_gpu() {
                    let mut p = peaks.lock().unwrap();
                    p.0 = g.temp.map(|t| p.0.map_or(t, |m: f64| m.max(t))).or(p.0);
                    p.1 = g.power.map(|t| p.1.map_or(t, |m: f64| m.max(t))).or(p.1);
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        })
    });
    let started = Instant::now();
    let body = json!({
        "model": c.model,
        "messages": [{"role": "user", "content": bench_prompt(&crate::util::random_hex(12))}],
        "max_tokens": 256, "temperature": 0, "stream": false,
        "chat_template_kwargs": {"enable_thinking": false},
    });
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(600)).build();
    let mut req = agent.post(&format!("{}/chat/completions", c.base));
    if let Some(k) = &c.key {
        req = req.set("Authorization", &format!("Bearer {k}"));
    }
    let r = req.send_json(body);
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Some(h) = sampler {
        let _ = h.join();
    }
    let reply: Value = match r {
        Ok(r) => r.into_json().map_err(|e| format!("bench-failed: {e}"))?,
        Err(ureq::Error::Status(s, _)) => return Err(format!("bench-failed: HTTP {s}")),
        Err(e) => return Err(format!("bench-failed: {e}")),
    };
    let mut v = bench_result(&reply, started.elapsed().as_secs_f64());
    let p = *peaks.lock().unwrap();
    v["maxTempC"] = json!(p.0);
    v["maxPowerW"] = json!(p.1);
    v["at"] = json!(crate::util::now_ms());
    v["model"] = json!(c.model);
    v["engine"] = json!(c.engine);
    // Kept like the Electron app's last results (newest first, 20 at most).
    let file = st.dir.join("benchmarks.json");
    let mut all: Vec<Value> = crate::util::read_json(&file);
    all.insert(0, v.clone());
    all.truncate(20);
    let _ = crate::util::write_json(&file, &all);
    Ok(v)
}

// ---------- commands ----------

type S<'a> = State<'a, Arc<crate::App>>;

#[tauri::command(async)]
pub fn device_info(st: S, m: M) -> Value {
    let hw = st.hw();
    let limits = m.limits(hw.gpu.is_some());
    json!({
        "cpu": {"name": hw.cpu, "threads": hw.cpu_threads},
        "ramBytes": hw.ram_mb * 1_048_576,
        "gpu": hw.gpu.as_ref().map(|g| json!({"name": g.name, "vramMB": g.vram_mb, "driver": g.driver, "cuda": format!("{}.{}", g.cuda_major, g.cuda_minor), "limits": limits})),
        "historySec": HISTORY_SEC,
        "intervals": INTERVALS,
        "thresholds": thresholds(&limits),
    })
}

#[tauri::command]
pub fn device_start(m: M, client: Option<String>, interval_ms: Option<u64>) {
    let ms = interval_ms.filter(|v| INTERVALS.contains(v)).unwrap_or(2000);
    m.inner.lock().unwrap().clients.insert(client.unwrap_or_else(|| "device".into()), ms);
}

#[tauri::command]
pub fn device_stop(m: M, client: Option<String>) {
    m.inner.lock().unwrap().clients.remove(&client.unwrap_or_else(|| "device".into()));
}

/// One reading now (also when nobody watches), plus the current alerts.
#[tauri::command]
pub async fn device_sample(st: S<'_>, m: M<'_>) -> Result<Value, String> {
    let (st, m) = (st.inner().clone(), m.inner().clone());
    tauri::async_runtime::spawn_blocking(move || {
        let s = m.tick(&st);
        json!({"sample": s, "alerts": m.inner.lock().unwrap().alerts})
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn device_summary(st: S<'_>, m: M<'_>) -> Result<String, String> {
    let (st, m) = (st.inner().clone(), m.inner().clone());
    tauri::async_runtime::spawn_blocking(move || {
        let hw = st.hw();
        let last = m.inner.lock().unwrap().last.clone().filter(|l| crate::util::now_ms().saturating_sub(l["t"].as_u64().unwrap_or(0)) < 15_000);
        let g = hw.gpu.as_ref().and_then(|_| sample_gpu());
        model_summary(&hw, g.as_ref(), &m.limits(hw.gpu.is_some()), last.as_ref())
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn device_benchmark(st: S<'_>) -> Result<Value, String> {
    let st = st.inner().clone();
    tauri::async_runtime::spawn_blocking(move || run_benchmark(&st)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn device_benchmarks(st: S) -> Vec<Value> {
    crate::util::read_json(&st.dir.join("benchmarks.json"))
}

// ---------- local API for other programs ----------

/// Same format as the Electron app: `bz-` + 48 hex.
pub fn new_api_key() -> String {
    format!("bz-{}", crate::util::random_hex(48))
}

pub type A<'a> = State<'a, Arc<crate::api::ApiServer>>;

fn api_view(st: &crate::App, srv: &crate::api::ApiServer, error: Option<String>) -> Value {
    let s = st.settings();
    let c = st.engines.connection();
    let port = srv.port().unwrap_or(s.api_port);
    json!({"enabled": s.api_enabled, "listening": srv.port().is_some(), "error": error, "key": if s.api_enabled { s.api_key.clone() } else { String::new() }, "port": port, "base": format!("http://127.0.0.1:{port}/v1"), "model": c.map(|c| c.model), "running": st.engines.pid().is_some()})
}

fn set_api(st: &crate::App, patch: Value) {
    let mut s = st.settings.lock().unwrap();
    s.apply(&patch);
    s.save(&st.settings_file());
}

/// Starts or stops the server to match the settings (also called once at app start).
pub fn api_apply(st: &Arc<crate::App>, srv: &crate::api::ApiServer) -> Option<String> {
    let s = st.settings();
    if s.api_enabled && !s.api_key.is_empty() {
        srv.start(s.api_port, st.clone()).err()
    } else {
        srv.stop();
        None
    }
}

#[tauri::command]
pub fn api_status(st: S, srv: A) -> Value {
    api_view(&st, &srv, None)
}

#[tauri::command]
pub fn api_set_enabled(st: S, srv: A, on: bool) -> Value {
    let key = st.settings().api_key;
    let key = if on && key.is_empty() { new_api_key() } else { key };
    set_api(&st, json!({"api_enabled": on, "api_key": key}));
    let err = api_apply(st.inner(), &srv);
    api_view(&st, &srv, err)
}

/// A new key works at once; programs with the old one get 401 from the next request.
#[tauri::command]
pub fn api_new_key(st: S, srv: A) -> Value {
    set_api(&st, json!({"api_key": new_api_key()}));
    api_view(&st, &srv, None)
}

#[tauri::command]
pub fn api_set_port(st: S, srv: A, port: u16) -> Value {
    set_api(&st, json!({"api_port": port}));
    let err = api_apply(st.inner(), &srv);
    api_view(&st, &srv, err)
}

// ---------- device report ----------

/// Windows name and build from the registry ("Windows 11 Pro", "24H2", 26100).
fn os_info() -> Value {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
        let w = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let key = w(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
        let get = |name: &str| {
            let mut buf = [0u16; 256];
            let mut len = (buf.len() * 2) as u32;
            (RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), w(name).as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) == 0)
                .then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1).min(buf.len())]).trim().to_string())
        };
        let build: Option<u32> = get("CurrentBuild").and_then(|b| b.parse().ok());
        // Windows 11 still says "Windows 10" in ProductName; the build tells them apart.
        let name = get("ProductName").map(|n| if build.is_some_and(|b| b >= 22000) { n.replacen("Windows 10", "Windows 11", 1) } else { n });
        return json!({"name": name, "version": get("DisplayVersion"), "build": build, "arch": std::env::consts::ARCH});
    }
    #[cfg(not(windows))]
    json!({"arch": std::env::consts::ARCH})
}

/// "تصدير تقرير الجهاز": specifications and the latest reading as JSON. Nothing identifying: no
/// computer or user name and no paths (only the drive letter of the models folder).
pub fn build_report(version: &str, hw: &crate::hardware::Hardware, engine: Value, last: Option<&Value>, bench: Option<&Value>, thresholds: Value, os: Value) -> Value {
    let reading = last.map(|l| {
        let mut r = l.clone();
        if let Some(st) = r.get_mut("storage").and_then(|s| s.as_object_mut()) {
            let drive = st.remove("modelsDir").and_then(|d| d.as_str().and_then(|d| d.get(..2)).filter(|d| d.ends_with(':')).map(String::from));
            st.insert("drive".into(), json!(drive));
        }
        r["at"] = json!(r["t"]);
        r.as_object_mut().map(|o| o.remove("t"));
        r
    });
    json!({
        "generatedAt": crate::util::now_ms(),
        "app": {"name": "Nakhla AI", "version": version},
        "engine": engine,
        "specs": {
            "os": os,
            "cpu": {"name": hw.cpu, "threads": hw.cpu_threads},
            "memory": {"totalMB": hw.ram_mb},
            "gpu": hw.gpu.as_ref().map(|g| json!({"name": g.name, "vramMB": g.vram_mb, "driver": g.driver, "cuda": format!("{}.{}", g.cuda_major, g.cuda_minor)})),
        },
        "thresholds": thresholds,
        "latestReading": reading,
        "lastBenchmark": bench,
        "notAvailable": {
            "cpuTemperature": "Windows has no standard interface for CPU temperature without a hardware sensor driver; read from LibreHardwareMonitor when it runs with its web server on.",
            "cpuPower": "Windows has no standard interface for CPU power without a hardware sensor driver; read from LibreHardwareMonitor when it runs with its web server on.",
            "totalSystemPower": "Not measurable without external hardware; only GPU board power is reported.",
        },
    })
}

/// Saves the report to a file the user picks (a path in test runs). Null = cancelled.
#[tauri::command]
pub async fn device_report(app: AppHandle, st: S<'_>, m: M<'_>, path: Option<String>) -> Result<Option<Value>, String> {
    let file = match crate::chatmgmt::test_path(path)? {
        Some(p) => p,
        None => match crate::chatmgmt::pick_file(&app, true, format!("nakhla-device-report-{}.json", crate::chatmgmt::today())).await {
            Some(p) => p,
            None => return Ok(None),
        },
    };
    let (st, m) = (st.inner().clone(), m.inner().clone());
    let version = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let hw = st.hw();
        // A fresh reading when the device page is not open.
        let fresh = m.inner.lock().unwrap().last.clone().filter(|l| crate::util::now_ms().saturating_sub(l["t"].as_u64().unwrap_or(0)) < 15_000);
        let last = fresh.unwrap_or_else(|| m.tick(&st));
        let es = st.engines.state();
        let conn = st.engines.connection();
        let engine = json!({"engine": es.engine, "phase": es.phase, "model": conn.as_ref().map(|c| c.model.clone()).or((!es.model_id.is_empty()).then(|| es.model_id.clone())), "vision": conn.map(|c| c.vision)});
        let bench: Vec<Value> = crate::util::read_json(&st.dir.join("benchmarks.json"));
        let th = thresholds(&m.limits(hw.gpu.is_some()));
        let report = build_report(&version, &hw, engine, Some(&last), bench.last(), th, os_info());
        std::fs::write(&file, serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        Ok(Some(json!({"saved": true, "file": file})))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_gpu_sample() {
        let g = parse_gpu_sample("37, 4521, 12227, 54, 31.25, 250.00, 30, P2, 2610, 10501, Not Active, Not Active, Not Active, Active, Not Active, Not Active\r\n").unwrap();
        assert_eq!((g.util, g.mem_used, g.mem_total, g.temp), (Some(37.0), Some(4521.0), Some(12227.0), Some(54.0)));
        assert_eq!((g.power, g.power_limit, g.fan), (Some(31.25), Some(250.0), Some(30.0)));
        assert_eq!(g.pstate.as_deref(), Some("P2"));
        assert!(g.reasons["hw_thermal_slowdown"] && !g.reasons["gpu_idle"]);
        let n = parse_gpu_sample("0, 100, 8192, 40, [N/A], [N/A], [Not Supported], P8, 210, 405").unwrap();
        assert_eq!((n.power, n.fan), (None, None));
        assert!(parse_gpu_sample("").is_none());
    }

    #[test]
    fn reads_temperature_limits() {
        let l = parse_temp_limits("    GPU Current Temp                  : 45 C\n    GPU Shutdown Temp                 : 98 C\n    GPU Slowdown Temp                 : 95 C\n    GPU Max Operating Temp            : 93 C\n    GPU Target Temperature            : N/A\n");
        assert_eq!(l, TempLimits { shutdown: Some(98.0), slowdown: Some(95.0), max_operating: Some(93.0) });
        let th = thresholds(&l);
        assert_eq!((th["gpuTempWarn"].as_f64(), th["gpuTempDanger"].as_f64(), th["source"].as_str()), (Some(88.0), Some(93.0), Some("card")));
        let d = thresholds(&TempLimits::default());
        assert_eq!((d["gpuTempWarn"].as_f64(), d["gpuTempDanger"].as_f64()), (Some(80.0), Some(88.0)));
    }

    #[test]
    fn alerts_follow_the_card() {
        let th = thresholds(&TempLimits::default());
        let mut g = GpuSample { temp: Some(82.0), mem_total: Some(12000.0), mem_used: Some(11800.0), ..Default::default() };
        let a = alerts_for(&g, &th, true);
        assert_eq!(levels(&a), vec![("gpu-temp".into(), "warn".into()), ("vram-full".into(), "warn".into())]);
        assert!(alerts_for(&g, &th, false).iter().all(|x| x["code"] != "vram-full"));
        g.temp = Some(90.0);
        g.reasons.insert("sw_thermal_slowdown".into(), true);
        let a = alerts_for(&g, &th, false);
        assert_eq!(levels(&a), vec![("gpu-temp".into(), "danger".into()), ("thermal-slowdown".into(), "danger".into())]);
    }

    #[test]
    fn cpu_load_and_process_vram() {
        assert_eq!(cpu_percent((100, 1000), (175, 1100)), Some(25.0));
        assert_eq!(cpu_percent((100, 1000), (100, 1000)), None);
        assert_eq!(parse_process_vram("1234, 512\r\n5678, 6144\r\n", 5678), Some(6144.0));
        assert_eq!(parse_process_vram("1234, 512", 9), None);
        let a = cpu_times().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let p = cpu_percent(a, cpu_times().unwrap()).unwrap();
        assert!((0.0..=100.0).contains(&p));
    }

    #[test]
    fn lhm_tree() {
        let tree = json!({"Children": [{"Text": "PC", "Children": [
            {"Text": "AMD Ryzen 7", "HardwareId": "/amdcpu/0", "Children": [
                {"Text": "Temperatures", "Children": [{"Text": "Core (Tctl/Tdie)", "Type": "Temperature", "SensorId": "/amdcpu/0/temperature/2", "RawValue": 61.5}]},
                {"Text": "Powers", "Children": [{"Text": "Package", "Type": "Power", "SensorId": "/amdcpu/0/power/0", "RawValue": 44.0}]}
            ]},
            {"Text": "GPU", "HardwareId": "/gpu-nvidia/0", "Children": []}
        ]}]});
        assert_eq!(lhm_from_tree(&tree), Lhm { status: "ok".into(), temp_c: Some(61.5), power_w: Some(44.0) });
        assert_eq!(lhm_from_tree(&json!({"Children": []})).status, "no-sensor");
    }

    #[test]
    fn benchmark_numbers() {
        let p = bench_prompt("abc123");
        assert!(p.starts_with("[abc123]\n") && p.ends_with("فقرة واحدة."));
        let r = bench_result(&json!({"timings": {"prompt_n": 610, "prompt_per_second": 2400.5, "predicted_n": 256, "predicted_per_second": 61.2}}), 5.0);
        assert_eq!((r["promptTokens"].as_f64(), r["genPerSecond"].as_f64()), (Some(610.0), Some(61.2)));
        let u = bench_result(&json!({"usage": {"prompt_tokens": 600, "completion_tokens": 100}}), 4.0);
        assert_eq!(u["genPerSecond"].as_f64(), Some(25.0));
    }

    #[test]
    fn summary_and_key() {
        let hw = crate::hardware::Hardware { gpu: None, ram_mb: 32768, ram_free_mb: 16384, cpu_threads: 16, cpu: "Test CPU".into(), ..Default::default() };
        let s = model_summary(&hw, None, &TempLimits::default(), None);
        assert!(s.contains("No NVIDIA GPU") && s.contains("CPU: Test CPU, 16 threads.") && s.contains("RAM: 16.0/32.0 GB"));
        let k = new_api_key();
        assert!(k.starts_with("bz-") && k.len() == 51 && k[3..].chars().all(|c| c.is_ascii_hexdigit()));
        let mut set = crate::settings::Settings::default();
        set.apply(&json!({"api_key": k}));
        assert_eq!(set.api_key, k, "settings keep the Electron key format");
    }

    #[test]
    fn report_has_no_paths_or_names() {
        let hw = crate::hardware::Hardware { cpu: "Test CPU".into(), cpu_threads: 8, ram_mb: 16000, ..Default::default() };
        let last = json!({"t": 5, "storage": {"freeBytes": 1, "modelsDir": "D:\\Users\\salem\\models"}, "ram": {"totalBytes": 1}});
        let r = build_report("2.0.0", &hw, json!({"engine": "llamacpp"}), Some(&last), None, json!({}), json!({"arch": "x86_64"}));
        let text = r.to_string();
        assert!(!text.contains("salem") && !text.contains("Users"), "{text}");
        assert_eq!(r["latestReading"]["storage"]["drive"], "D:");
        assert_eq!(r["latestReading"]["at"], 5);
        assert_eq!(r["specs"]["cpu"]["threads"], 8);
        assert!(r["notAvailable"]["cpuTemperature"].is_string());
    }
}
