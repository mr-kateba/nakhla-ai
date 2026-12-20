//! The quick assistant (Electron: quick.js): a system-wide shortcut (Alt+Space by default)
//! copies the text selected in the app in front, then opens a small window with translate /
//! explain / fix / summarise / rephrase and a free question, answered by the running model.
//! The selection is read through the clipboard (Ctrl+C sent to that app) and the clipboard is
//! put back as it was; "replace" pastes the answer over the selection the same way.

use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

pub const MOD_ALT: u32 = 1;
pub const MOD_CONTROL: u32 = 2;
pub const MOD_SHIFT: u32 = 4;
pub const MOD_WIN: u32 = 8;

/// "Ctrl+Alt+K" → (modifiers, virtual key). Same rule as the Electron settings: 1–3 modifiers,
/// then A–Z, 0–9, Space or F1–F12.
pub fn parse_key(s: &str) -> Option<(u32, u32)> {
    let parts: Vec<&str> = s.split('+').collect();
    let (key, mods) = parts.split_last()?;
    if mods.is_empty() || mods.len() > 3 {
        return None;
    }
    let mut m = 0;
    for p in mods {
        let bit = match *p {
            "Ctrl" => MOD_CONTROL,
            "Alt" => MOD_ALT,
            "Shift" => MOD_SHIFT,
            "Super" => MOD_WIN,
            _ => return None,
        };
        if m & bit != 0 {
            return None;
        }
        m |= bit;
    }
    let vk = match *key {
        "Space" => 0x20,
        k if k.len() == 1 && k.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) => k.as_bytes()[0] as u32,
        k if k.starts_with('F') => match k[1..].parse::<u32>() {
            Ok(n) if (1..=12).contains(&n) => 0x6F + n,
            _ => return None,
        },
        _ => return None,
    };
    Some((m, vk))
}

#[cfg(windows)]
mod win {
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::DataExchange::*;
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

    const CF_UNICODETEXT: u32 = 13;
    /// Formats that are not memory blocks (bitmaps, metafiles, palettes, owner-drawn): not saved.
    const SKIP: [u32; 8] = [2, 3, 9, 14, 0x80, 0x82, 0x83, 0x8E];
    const MAX_SAVE: usize = 64 * 1024 * 1024;

    pub type Saved = Vec<(u32, Vec<u8>)>;

    fn open(owner: HWND) -> bool {
        for _ in 0..20 {
            if unsafe { OpenClipboard(owner) } != 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        false
    }

    pub fn seq() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    /// Everything on the clipboard that is plain memory (text, HTML, files, pictures as DIB…).
    pub fn save(owner: HWND) -> Option<Saved> {
        if !open(owner) {
            return None;
        }
        let mut out = vec![];
        let mut total = 0usize;
        let mut f = 0u32;
        loop {
            f = unsafe { EnumClipboardFormats(f) };
            if f == 0 {
                break;
            }
            if SKIP.contains(&f) {
                continue;
            }
            let h = unsafe { GetClipboardData(f) };
            if h.is_null() {
                continue;
            }
            let n = unsafe { GlobalSize(h) };
            if n == 0 || total + n > MAX_SAVE {
                continue;
            }
            let p = unsafe { GlobalLock(h) } as *const u8;
            if p.is_null() {
                continue;
            }
            out.push((f, unsafe { std::slice::from_raw_parts(p, n) }.to_vec()));
            unsafe { GlobalUnlock(h) };
            total += n;
        }
        unsafe { CloseClipboard() };
        Some(out)
    }

    pub fn restore(owner: HWND, saved: &Saved) {
        if !open(owner) {
            return;
        }
        unsafe { EmptyClipboard() };
        for (f, data) in saved {
            put(*f, data);
        }
        unsafe { CloseClipboard() };
    }

    fn put(f: u32, data: &[u8]) {
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1));
            if h.is_null() {
                return;
            }
            let p = GlobalLock(h) as *mut u8;
            if p.is_null() {
                return;
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            GlobalUnlock(h);
            SetClipboardData(f, h);
        }
    }

    pub fn set_text(owner: HWND, text: &str) -> bool {
        if !open(owner) {
            return false;
        }
        let w: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes: Vec<u8> = w.iter().flat_map(|c| c.to_le_bytes()).collect();
        unsafe { EmptyClipboard() };
        put(CF_UNICODETEXT, &bytes);
        unsafe { CloseClipboard() };
        true
    }

    pub fn text(owner: HWND) -> String {
        if !open(owner) {
            return String::new();
        }
        let mut s = String::new();
        unsafe {
            let h = GetClipboardData(CF_UNICODETEXT);
            if !h.is_null() {
                let n = GlobalSize(h) / 2;
                let p = GlobalLock(h) as *const u16;
                if !p.is_null() {
                    let w = std::slice::from_raw_parts(p, n);
                    let end = w.iter().position(|c| *c == 0).unwrap_or(n);
                    s = String::from_utf16_lossy(&w[..end]);
                    GlobalUnlock(h);
                }
            }
            CloseClipboard();
        }
        s
    }

    /// Waits (at most ~1 s) until the shortcut's keys are released, so Ctrl+C is not Ctrl+Alt+C.
    pub fn wait_keys_up() {
        let t = Instant::now();
        let down = |k: i32| unsafe { GetAsyncKeyState(k) } as u16 & 0x8000 != 0;
        while t.elapsed() < Duration::from_millis(1000) && [0x10, 0x11, 0x12, 0x5B, 0x5C].iter().any(|k| down(*k)) {
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    /// Ctrl + the key (0x43 C = copy, 0x56 V = paste) to the app in front.
    pub fn ctrl(vk: u16) {
        let key = |vk: u16, up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { 0 }, time: 0, dwExtraInfo: 0 } },
        };
        let inputs = [key(0x11, false), key(vk, false), key(vk, true), key(0x11, true)];
        unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
    }

    pub use hotkey::Hotkey;
    mod hotkey {
        use std::sync::mpsc;
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_HOTKEY, WM_QUIT};

        /// One system-wide shortcut, owned by its own thread (hotkeys belong to a thread's queue).
        pub struct Hotkey {
            tid: u32,
            join: Option<std::thread::JoinHandle<()>>,
        }

        impl Hotkey {
            pub fn register(mods: u32, vk: u32, on: impl Fn() + Send + 'static) -> Option<Hotkey> {
                let (tx, rx) = mpsc::channel();
                let join = std::thread::spawn(move || unsafe {
                    let mut msg: MSG = std::mem::zeroed();
                    PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE); // creates the queue
                    let ok = RegisterHotKey(std::ptr::null_mut(), 1, mods | MOD_NOREPEAT, vk) != 0;
                    let _ = tx.send(ok.then(|| GetCurrentThreadId()));
                    if !ok {
                        return;
                    }
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        if msg.message == WM_HOTKEY {
                            on();
                        }
                    }
                    UnregisterHotKey(std::ptr::null_mut(), 1);
                });
                let tid = rx.recv().ok().flatten()?;
                Some(Hotkey { tid, join: Some(join) })
            }
        }

        impl Drop for Hotkey {
            fn drop(&mut self) {
                unsafe { PostThreadMessageW(self.tid, WM_QUIT, 0, 0) };
                if let Some(j) = self.join.take() {
                    let _ = j.join();
                }
            }
        }
    }
}

#[derive(Default)]
pub struct Quick {
    #[cfg(windows)]
    hot: Mutex<Option<win::Hotkey>>,
    ctx: Mutex<Value>,
    busy: AtomicBool,
}

pub type Q<'a> = State<'a, Arc<Quick>>;

fn offscreen() -> bool {
    std::env::var_os("NAKHLA_AI_OFFSCREEN").is_some()
}

#[cfg(windows)]
fn owner(app: &AppHandle) -> windows_sys::Win32::Foundation::HWND {
    app.get_webview_window("main").and_then(|w| w.hwnd().ok()).map(|h| h.0 as _).unwrap_or(std::ptr::null_mut())
}

/// The selected text in the app in front, without leaving it on the clipboard.
#[cfg(windows)]
fn grab_selection(app: &AppHandle) -> String {
    let o = owner(app);
    win::wait_keys_up();
    let saved = win::save(o);
    let before = win::seq();
    win::ctrl(0x43);
    let mut copied = false;
    for _ in 0..12 {
        std::thread::sleep(Duration::from_millis(40));
        if win::seq() != before {
            copied = true;
            break;
        }
    }
    if !copied {
        return String::new();
    }
    std::thread::sleep(Duration::from_millis(30)); // the app may add more formats after the first
    let text = win::text(o);
    if let Some(s) = saved {
        win::restore(o, &s);
    }
    text.trim().chars().take(20_000).collect()
}

impl Quick {
    /// Registers the shortcut from the settings (none while off or in test runs).
    pub fn apply(self: &Arc<Self>, app: &AppHandle, enabled: bool, key: &str) -> Result<(), String> {
        #[cfg(windows)]
        {
            *self.hot.lock().unwrap() = None;
            if !enabled || offscreen() {
                return Ok(());
            }
            let (mods, vk) = parse_key(key).ok_or("quick-key-bad")?;
            let (me, app2) = (self.clone(), app.clone());
            let h = win::Hotkey::register(mods, vk, move || {
                let (me, app) = (me.clone(), app2.clone());
                std::thread::spawn(move || me.open(&app));
            })
            .ok_or("quick-key-taken")?;
            *self.hot.lock().unwrap() = Some(h);
        }
        let _ = (app, enabled, key);
        Ok(())
    }

    pub fn registered(&self) -> bool {
        #[cfg(windows)]
        return self.hot.lock().unwrap().is_some();
        #[cfg(not(windows))]
        false
    }

    fn open(&self, app: &AppHandle) {
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        #[cfg(windows)]
        let text = grab_selection(app);
        #[cfg(not(windows))]
        let text = String::new();
        let _ = self.open_with(app, text);
        self.busy.store(false, Ordering::SeqCst);
    }

    /// Shows the window near the mouse with this text (the hotkey passes the selection, tests pass text).
    pub fn open_with(&self, app: &AppHandle, text: String) -> Result<(), String> {
        let ctx = json!({"text": text, "at": crate::util::now_ms()});
        *self.ctx.lock().unwrap() = ctx.clone();
        let w = match app.get_webview_window("quick") {
            Some(w) => w,
            None => {
                let w = WebviewWindowBuilder::new(app, "quick", WebviewUrl::App("quick.html".into()))
                    .title("Nakhla AI")
                    .inner_size(560.0, 520.0)
                    .min_inner_size(420.0, 300.0)
                    .decorations(false)
                    .always_on_top(true)
                    .skip_taskbar(true)
                    .visible(false)
                    .background_color(tauri::window::Color(11, 11, 12, 255))
                    .build()
                    .map_err(|e| e.to_string())?;
                if !offscreen() {
                    let w2 = w.clone();
                    w.on_window_event(move |e| {
                        if let tauri::WindowEvent::Focused(false) = e {
                            let _ = w2.hide();
                        }
                    });
                }
                w
            }
        };
        if offscreen() {
            let _ = w.set_position(tauri::PhysicalPosition::new(-6000, -6000));
        } else if let Ok(p) = app.cursor_position() {
            let size = w.outer_size().unwrap_or(tauri::PhysicalSize::new(560, 520));
            let (ww, wh) = (size.width as f64, size.height as f64);
            let mut x = p.x - ww / 2.0;
            let mut y = p.y + 16.0;
            if let Ok(Some(m)) = app.monitor_from_point(p.x, p.y) {
                let a = m.work_area();
                let (ax, ay, aw, ah) = (a.position.x as f64, a.position.y as f64, a.size.width as f64, a.size.height as f64);
                x = x.min(ax + aw - ww - 8.0).max(ax + 8.0);
                y = y.min(ay + ah - wh - 8.0).max(ay + 8.0);
            }
            let _ = w.set_position(tauri::PhysicalPosition::new(x.round() as i32, y.round() as i32));
        }
        let _ = app.emit_to("quick", "quick-context", ctx);
        w.show().map_err(|e| e.to_string())?;
        if !offscreen() {
            let _ = w.set_focus();
        }
        Ok(())
    }
}

pub fn hide(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("quick") {
        let _ = w.hide();
    }
}

fn view(app: &AppHandle, q: &Quick, error: Option<String>) -> Value {
    let s = app.state::<Arc<crate::App>>().settings();
    json!({"enabled": s.quick_enabled, "key": s.quick_key, "registered": q.registered(), "error": error, "offscreen": offscreen()})
}

#[tauri::command]
pub fn quick_status(app: AppHandle, q: Q) -> Value {
    view(&app, &q, None)
}

/// Turns the assistant on/off and/or sets a new shortcut; a shortcut that is taken is not kept.
#[tauri::command]
pub fn quick_set(app: AppHandle, q: Q, enabled: Option<bool>, key: Option<String>) -> Value {
    let st = app.state::<Arc<crate::App>>();
    let old = st.settings();
    if let Some(k) = &key {
        if parse_key(k).is_none() {
            return view(&app, &q, Some("quick-key-bad".into()));
        }
    }
    let on = enabled.unwrap_or(old.quick_enabled);
    let k = key.clone().unwrap_or(old.quick_key.clone());
    let err = q.apply(&app, on, &k).err();
    if err.is_some() {
        let _ = q.apply(&app, old.quick_enabled, &old.quick_key);
    } else {
        let mut s = st.settings.lock().unwrap();
        s.apply(&json!({"quick_enabled": on, "quick_key": k}));
        s.save(&st.settings_file());
    }
    view(&app, &q, err)
}

#[tauri::command]
pub fn quick_context(q: Q) -> Value {
    q.ctx.lock().unwrap().clone()
}

#[tauri::command]
pub fn quick_hide(app: AppHandle) {
    hide(&app);
}

/// Puts the answer in place of the selected text in the app it came from.
#[tauri::command]
pub async fn quick_replace(app: AppHandle, q: Q<'_>, text: String) -> Result<bool, String> {
    let has_sel = q.ctx.lock().unwrap()["text"].as_str().is_some_and(|t| !t.is_empty());
    if text.is_empty() || !has_sel || offscreen() {
        return Ok(false);
    }
    hide(&app);
    let text: String = text.chars().take(40_000).collect();
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(windows)]
        {
            // Windows gives the focus back to that app once our window hides.
            std::thread::sleep(Duration::from_millis(200));
            let o = owner(&app);
            let saved = win::save(o);
            if !win::set_text(o, &text) {
                return false;
            }
            win::wait_keys_up();
            win::ctrl(0x56);
            std::thread::sleep(Duration::from_millis(400));
            if let Some(s) = saved {
                win::restore(o, &s);
            }
            true
        }
        #[cfg(not(windows))]
        {
            let _ = (app, text);
            false
        }
    })
    .await
    .map_err(|e| e.to_string())
}

/// Continues the question in a new chat in the main window.
#[tauri::command]
pub fn quick_to_chat(app: AppHandle, text: String) {
    hide(&app);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        if !offscreen() {
            let _ = w.set_focus();
        }
    }
    let _ = app.emit_to("main", "quick-to-chat", text.chars().take(40_000).collect::<String>());
}

/// Test runs only: opens the window with this text as if it had been selected.
#[tauri::command]
pub async fn quick_open_test(app: AppHandle, q: Q<'_>, text: String) -> Result<(), String> {
    if !offscreen() {
        return Err("test only".into());
    }
    q.open_with(&app, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts() {
        assert_eq!(parse_key("Alt+Space"), Some((MOD_ALT, 0x20)));
        assert_eq!(parse_key("Ctrl+Shift+K"), Some((MOD_CONTROL | MOD_SHIFT, 0x4B)));
        assert_eq!(parse_key("Super+Alt+F12"), Some((MOD_WIN | MOD_ALT, 0x7B)));
        assert_eq!(parse_key("Ctrl+7"), Some((MOD_CONTROL, 0x37)));
        for bad in ["Space", "Ctrl+Ctrl+A", "Ctrl+a", "Ctrl+F13", "Meta+A", "Ctrl+Alt+Shift+Super+A", ""] {
            assert_eq!(parse_key(bad), None, "{bad}");
        }
    }
}
