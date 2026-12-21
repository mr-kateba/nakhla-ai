// The look: dark (default), light, or the same as Windows ("system": Windows' app colour setting,
// read from Rust because the web view's prefers-color-scheme does not follow it; checked again when
// the window gets focus and every minute). Sets <html data-theme>; colours are CSS variables.
const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);
let pref = 'dark';
let sys = 'dark';

function set(next) {
  if (document.documentElement.dataset.theme === next) return;
  document.documentElement.dataset.theme = next;
  window.dispatchEvent(new Event('nakhla:theme'));
}

async function readSystem() {
  try {
    sys = await invoke('system_theme');
  } catch {
    sys = window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
  }
  if (pref === 'system') set(sys);
}

export function applyTheme(p) {
  if (p) pref = p;
  if (pref === 'system') {
    set(sys);
    readSystem();
  } else set(pref === 'light' ? 'light' : 'dark');
}

window.addEventListener('focus', () => pref === 'system' && readSystem());
setInterval(() => pref === 'system' && readSystem(), 60000);

/// A colour from the current theme (for canvas drawing).
export const cssVar = (name) => getComputedStyle(document.documentElement).getPropertyValue(name).trim();
