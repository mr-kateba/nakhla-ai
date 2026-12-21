// Calls into the Rust side, events, and small DOM helpers.
const T = window.__TAURI__;
// The third argument (options: headers for raw-body commands such as voice_transcribe) must reach Tauri.
// Off-screen test runs may answer some calls in the page (window.__nakhlaStub returns a promise, or
// nothing to let the call through); the harness sets it, the app never does.
export const invoke = (cmd, args, options) =>
  (window.__nakhlaStub && window.__nakhlaStub(cmd, args, options)) || T.core.invoke(cmd, args, options);
export const listen = (ev, fn) => T.event.listen(ev, (e) => fn(e.payload));
export const win = () => T.window.getCurrentWindow();

export function h(tag, attrs = {}, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k === 'class') el.className = v;
    else if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else if (k === 'text') el.textContent = v;
    else el.setAttribute(k, v === true ? '' : v);
  }
  for (const c of kids.flat()) if (c != null && c !== false) el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  return el;
}

export const svg = (d, box = '0 0 24 24') => {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  s.setAttribute('viewBox', box);
  s.innerHTML = d; // authored constant paths only
  return s;
};

export const ICON = {
  send: '<path d="M5 12h13M13 6l6 6-6 6"/>',
  stop: '<rect x="7" y="7" width="10" height="10" rx="1"/>',
  trash: '<path d="M5 7h14M10 7V4.5h4V7M7 7l1 13h8l1-13"/>',
  pen: '<path d="M4 20h4L19 9l-4-4L4 16z"/>',
  down: '<path d="M12 4v11M7 10.5l5 5 5-5M5 20h14"/>',
  clip: '<path d="M20 11.5l-8 8a5 5 0 0 1-7-7l8.5-8.5a3.3 3.3 0 0 1 4.7 4.7l-8.4 8.4a1.7 1.7 0 0 1-2.4-2.4l7.6-7.6"/>',
  x: '<path d="M6 6l12 12M18 6L6 18"/>',
  file: '<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4M9 12h6M9 16h6"/>',
  copy: '<rect x="8" y="8" width="12" height="12" rx="1"/><path d="M16 8V4H4v12h4"/>',
  mic: '<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3"/>',
  speaker: '<path d="M4 9h4l5-4v14l-5-4H4z"/><path d="M16.5 8.5a5 5 0 0 1 0 7M19 6a8.5 8.5 0 0 1 0 12"/>',
  globe: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/>',
  book: '<path d="M4 5a2 2 0 0 1 2-2h13v16H6a2 2 0 0 0-2 2z"/><path d="M4 19V5M8 7h7"/>',
  pin: '<path d="M9 4h6l-1 5 3 3H7l3-3zM12 12v8"/>',
  folder: '<path d="M3 6h6l2 2h10v11H3z"/>',
  dots: '<circle cx="5" cy="12" r="1.2"/><circle cx="12" cy="12" r="1.2"/><circle cx="19" cy="12" r="1.2"/>',
  search: '<circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5"/>',
  translate: '<path d="M4 5h9M8.5 3v2M6 5c1 4 3.5 6.5 6 7.5M11 5c-1 4-3.5 7-6.5 8.5M13 21l4-9 4 9M14.5 18h5"/>',
  export: '<path d="M12 15V4M7.5 8.5L12 4l4.5 4.5M5 14v6h14v-6"/>',
};

// The catalog's name of the running model ("Gemma 4 12B"), not its file name; the file name when
// the model is not in the catalog (the user's own file).
let MODEL_NAMES = null;
export async function loadModelNames() {
  if (MODEL_NAMES) return MODEL_NAMES;
  try {
    const r = await invoke('models_overview', { engine: 'llamacpp' });
    MODEL_NAMES = Object.fromEntries((r.models || []).filter((m) => m.id && m.name).map((m) => [m.id, m.name]));
  } catch {
    MODEL_NAMES = {};
  }
  return MODEL_NAMES;
}
export const modelLabel = (conn) => (conn ? (MODEL_NAMES && conn.model_id && MODEL_NAMES[conn.model_id]) || conn.model || '' : '');

export function toast(msg, bad = false) {
  const box = document.getElementById('toasts');
  // The same notice again (several settings changed in a row) replaces the old one instead of stacking.
  for (const old of [...box.children]) if (old.textContent === String(msg)) old.remove();
  const el = h('div', { class: bad ? 'toast bad' : 'toast', text: msg });
  box.append(el);
  setTimeout(() => el.remove(), 5000);
}

export function progress(done, total, label, onCancel, cancelText) {
  const pct = total > 0 ? Math.min(100, (done / total) * 100) : 0;
  const bar = h('div', { class: total > 0 ? 'bar' : 'bar ind' }, h('i', { style: total > 0 ? `width:${pct.toFixed(1)}%` : null }));
  const right = onCancel ? h('button', { class: 'btn btn-g btn-sm', onclick: onCancel, text: cancelText }) : null;
  const pctText = total > 0 ? h('span', { class: 'n', text: `${Math.floor(pct)}%` }) : null;
  return h('div', { class: 'prog' }, bar, h('div', { class: 'pl' }, h('span', { style: 'display:flex;gap:12px' }, pctText, h('span', {}, label)), right));
}
