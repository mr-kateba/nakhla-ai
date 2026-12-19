// Calls into the Rust side, events, and small DOM helpers.
const T = window.__TAURI__;
export const invoke = (cmd, args) => T.core.invoke(cmd, args);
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
};

export function toast(msg, bad = false) {
  const el = h('div', { class: bad ? 'toast bad' : 'toast', text: msg });
  document.getElementById('toasts').append(el);
  setTimeout(() => el.remove(), 5000);
}

export function progress(done, total, label, onCancel, cancelText) {
  const pct = total > 0 ? Math.min(100, (done / total) * 100) : 0;
  const bar = h('div', { class: total > 0 ? 'bar' : 'bar ind' }, h('i', { style: total > 0 ? `width:${pct.toFixed(1)}%` : null }));
  const right = onCancel ? h('button', { class: 'btn btn-g btn-sm', onclick: onCancel, text: cancelText }) : null;
  const pctText = total > 0 ? h('span', { class: 'n', text: `${Math.floor(pct)}%` }) : null;
  return h('div', { class: 'prog' }, bar, h('div', { class: 'pl' }, h('span', { style: 'display:flex;gap:12px' }, pctText, h('span', {}, label)), right));
}
