// Memory: facts about the user added to every chat (settings.memory, the Electron app's format
// [{id, text, auto?}]). "/تذكر …" or "/remember …" in the composer saves a fact without sending it.
// Also the chat backup (save / restore) in Settings.
import { invoke, h, svg, toast } from './api.js';
import { t, errText } from './i18n.js';
import { onChatShown, addSendFilter, systemPrompt } from './chat.js';
import { addSettingsSection, setting } from './pages.js';
import './chats-i18n.js';
import './prefs-i18n.js';

const MAX = 200;
const newId = () => `m${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
const BRAIN = '<path d="M9 4a3 3 0 0 0-3 3 3 3 0 0 0-2 5 3 3 0 0 0 2 5 3 3 0 0 0 6 0V6a2 2 0 0 0-3-2zM15 4a3 3 0 0 1 3 3 3 3 0 0 1 2 5 3 3 0 0 1-2 5 3 3 0 0 1-6 0"/>';

export async function addFact(text) {
  const fact = String(text || '').trim().slice(0, 500);
  if (!fact) return null;
  const s = await invoke('get_settings');
  const memory = [...(s.memory || []), { id: newId(), text: fact }].slice(-MAX);
  return invoke('set_settings', { patch: { memory, memory_enabled: true } });
}

async function removeFact(id) {
  const s = await invoke('get_settings');
  return invoke('set_settings', { patch: { memory: (s.memory || []).filter((m) => m.id !== id) } });
}

addSendFilter(async (text) => {
  const m = text.match(/^\/(?:تذكر|تذكّر|remember)(?:\s+([\s\S]*))?$/i);
  if (!m) return false;
  const fact = (m[1] || '').trim();
  if (!fact) {
    toast(t('mem.empty'), true);
    return true;
  }
  const s = await addFact(fact);
  toast(t('mem.saved'));
  paintBtn(s);
  return true;
});

// The fact list with add and delete, used in Settings and in the chat's memory panel.
function memoryEditor(s, onChange = () => {}) {
  const list = h('div', { class: 'mem-list', id: 'mem-list' });
  const draw = (st) => {
    s = st;
    const items = s.memory || [];
    list.replaceChildren(...(items.length ? items.map((m) => h('div', { class: 'mem-item' }, h('span', { class: 'grow', dir: 'auto', text: m.text }), m.auto ? h('span', { class: 'tag', text: t('mem.auto') }) : null,
      h('button', { class: 'icon-btn', title: t('mem.remove'), 'aria-label': t('mem.remove'), onclick: async () => {
        draw(await removeFact(m.id));
        onChange(s);
      } }, svg('<path d="M6 6l12 12M18 6L6 18"/>')))) : [h('div', { class: 'note', text: t('mem.none') })]));
  };
  const input = h('input', { type: 'text', id: 'mem-input', maxlength: '500', placeholder: t('mem.ph'), dir: 'auto' });
  const add = async () => {
    if (!input.value.trim()) return;
    draw(await addFact(input.value));
    input.value = '';
    onChange(s);
  };
  input.addEventListener('keydown', (e) => e.key === 'Enter' && add());
  draw(s);
  return h('div', { class: 'mem-ed' }, h('div', { class: 'mem-add' }, input, h('button', { class: 'btn btn-g', id: 'mem-add', text: t('mem.add'), onclick: add })), list);
}

function paintBtn(s) {
  const b = document.getElementById('btn-memory');
  if (!b || !s) return;
  const n = (s.memory || []).length;
  b.classList.toggle('on', Boolean(s.memory_enabled && n));
  b.title = t('mem.btn', { n });
  b.setAttribute('aria-label', b.title);
}

onChatShown(async (tools) => {
  const s = await invoke('get_settings');
  const b = h('button', { class: 'icon-btn', id: 'btn-memory', onclick: () => openPanel(b) }, svg(BRAIN));
  tools.append(b);
  paintBtn(s);
});

async function openPanel(anchor) {
  const old = document.getElementById('mem-panel');
  if (old) return old.remove();
  const s = await invoke('get_settings');
  const toggle = h('label', { class: 'mem-toggle' }, h('input', { type: 'checkbox', checked: s.memory_enabled ? true : null, onchange: async (e) => {
    const now = await invoke('set_settings', { patch: { memory_enabled: e.target.checked } });
    paintBtn(now);
    off.hidden = now.memory_enabled;
    panel.classList.toggle('off', !now.memory_enabled);
  } }), h('span', { text: t('mem.enable') }));
  const off = h('div', { class: 'note', text: t('mem.off'), hidden: s.memory_enabled });
  const panel = h('div', { class: `cl-menu mem-panel${s.memory_enabled ? '' : ' off'}`, id: 'mem-panel' }, h('div', { class: 'cl-mh', text: t('mem.title') }), h('p', { class: 'note', text: t('mem.desc') }), toggle, off, memoryEditor(s, paintBtn));
  document.body.append(panel);
  // Above the composer box (not over the notice bar that sits on top of it).
  const r = anchor.getBoundingClientRect();
  const box = anchor.closest('.composer') || anchor;
  panel.style.bottom = `${window.innerHeight - Math.min(r.top, box.getBoundingClientRect().top) + 8}px`;
  if (document.documentElement.dir === 'rtl') panel.style.right = `${Math.max(8, window.innerWidth - r.right)}px`;
  else panel.style.left = `${Math.max(8, r.left)}px`;
  const close = (e) => {
    if (!panel.contains(e.target) && !anchor.contains(e.target)) {
      panel.remove();
      document.removeEventListener('mousedown', close);
    }
  };
  setTimeout(() => document.addEventListener('mousedown', close), 0);
  panel.querySelector('#mem-input').focus();
}

addSettingsSection((s) => {
  const toggle = h('div', { class: 'seg' }, ...[[false, t('settings.off')], [true, t('settings.on')]].map(([v, label]) => h('button', { class: v === s.memory_enabled ? 'on' : '', text: label, onclick: async (e) => {
    await invoke('set_settings', { patch: { memory_enabled: v } });
    e.target.parentNode.querySelectorAll('button').forEach((x) => x.classList.toggle('on', x === e.target));
  } })));
  const out = h('span', { class: 'note', id: 'bk-out' });
  const run = (cmd, done) => async () => {
    try {
      const r = await invoke(cmd, {});
      if (r) out.textContent = done(r);
      window.nakhla.refreshChats();
    } catch (e) {
      out.textContent = errText(e);
    }
  };
  const auto = h('div', { class: 'seg', id: 'mem-auto' }, ...[[false, t('settings.off')], [true, t('settings.on')]].map(([v, label]) => h('button', { class: v === s.memory_auto ? 'on' : '', text: label, onclick: async (e) => {
    await invoke('set_settings', { patch: { memory_auto: v } });
    e.target.parentNode.querySelectorAll('button').forEach((x) => x.classList.toggle('on', x === e.target));
  } })));
  return [
    setting(t('mem.title'), t('mem.desc'), h('div', { class: 'mem-set' }, toggle, memoryEditor(s))),
    setting(t('mem.autoLearn'), t('mem.autoLearn.note'), auto),
    setting(t('bk.title'), t('bk.desc'), h('div', { class: 'bk-btns' },
      h('button', { class: 'btn btn-g', id: 'bk-save', text: t('bk.save'), onclick: run('chats_backup', (r) => t('bk.saved', { n: r.count })) }),
      h('button', { class: 'btn btn-g', id: 'bk-restore', text: t('bk.restore'), onclick: run('chats_restore', (r) => t('bk.restored', { a: r.added, u: r.updated, s: r.skipped })) }), out)),
  ];
});

// For tests: the instructions the open chat would send now.
window.nakhlaSystemPrompt = async () => systemPrompt(await invoke('get_settings'));
