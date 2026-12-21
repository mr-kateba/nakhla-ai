// The quick assistant window (quick.rs): the text selected in another app, five one-click
// actions, a free question, and the answer streamed from the running model (chat_send).
import { invoke, listen, win } from './api.js';
import { t, setLang } from './i18n.js';
import { applyTheme } from './theme.js';
import { render } from './md.js';

const $ = (id) => document.getElementById(id);
const Q = { selected: '', answer: '', prompt: '', id: null, n: 0 };
const ACTIONS = ['translate', 'explain', 'fix', 'summarize', 'rephrase'];

function label() {
  document.title = t('quick.wintitle');
  $('q-title').textContent = t('quick.title');
  $('q-in').placeholder = t('quick.ph');
  $('q-copy').textContent = t('quick.copy');
  $('q-chat').textContent = t('quick.tochat');
  $('q-replace').textContent = t('quick.replace');
  $('q-replace').title = t('quick.replace.note');
  $('q-close').title = t('tb.close');
  $('q-acts').replaceChildren(...ACTIONS.map((a) => {
    const b = document.createElement('button');
    b.type = 'button';
    b.dataset.action = a;
    b.textContent = t(`quick.a.${a}`);
    b.onclick = () => ask(`${t(`quick.p.${a}`)}\n\n${Q.selected}`);
    return b;
  }));
}

async function showContext(ctx) {
  const s = await invoke('get_settings');
  setLang(s.lang);
  applyTheme(s.theme);
  label();
  stop();
  Q.selected = (ctx && ctx.text) || '';
  Q.answer = '';
  $('q-ans').replaceChildren();
  tools();
  const box = $('q-sel');
  if (Q.selected) {
    const tx = document.createElement('div');
    tx.className = 'q-sel-tx';
    tx.dir = 'auto';
    tx.textContent = Q.selected.length > 600 ? `${Q.selected.slice(0, 600)}…` : Q.selected;
    const l = document.createElement('span');
    l.className = 'mt';
    l.textContent = t('quick.selected');
    box.replaceChildren(l, tx);
  } else {
    const p = document.createElement('p');
    p.textContent = t('quick.notext');
    box.replaceChildren(p);
  }
  $('q-acts').hidden = !Q.selected;
  $('q-in').placeholder = t(Q.selected ? 'quick.ph' : 'quick.ph.free');
  $('q-in').value = '';
  setTimeout(() => $('q-in').focus(), 30);
}

function tools() {
  const done = Q.answer && !Q.id;
  $('q-copy').hidden = !done;
  $('q-chat').hidden = !done;
  $('q-replace').hidden = !done || !Q.selected;
}

function stop() {
  if (Q.id) invoke('chat_stop').catch(() => {});
  Q.id = null;
}

async function ask(prompt) {
  stop();
  Q.prompt = prompt;
  Q.answer = '';
  const out = $('q-ans');
  out.replaceChildren();
  tools();
  const st = await invoke('engine_state');
  if (st.phase !== 'ready') {
    out.replaceChildren(Object.assign(document.createElement('p'), { className: 'q-note', textContent: t('quick.notready') }));
    return;
  }
  const s = await invoke('get_settings');
  let system = s.system_prompt;
  const memory = s.memory_enabled ? s.memory || [] : [];
  if (memory.length) system += `\n\n${t('mem.context')}\n${memory.map((m) => `- ${m.text}`).join('\n')}`;
  Q.id = `quick-${Date.now()}-${++Q.n}`;
  out.classList.add('wait');
  try {
    await invoke('chat_send', { id: Q.id, messages: [{ role: 'user', content: prompt }], system });
  } catch (e) {
    Q.id = null;
    out.classList.remove('wait');
    out.replaceChildren(Object.assign(document.createElement('p'), { className: 'err', textContent: t('quick.failed') }));
  }
}

listen('chat-delta', (d) => {
  if (!Q.id || d.id !== Q.id || !d.content) return;
  Q.answer += d.content;
  const out = $('q-ans');
  out.classList.remove('wait');
  out.replaceChildren(render(Q.answer));
  out.dir = 'auto';
  out.scrollTop = out.scrollHeight;
});
listen('chat-done', (d) => {
  if (!Q.id || d.id !== Q.id) return;
  Q.id = null;
  const out = $('q-ans');
  out.classList.remove('wait');
  if (d.error && !Q.answer) out.replaceChildren(Object.assign(document.createElement('p'), { className: 'err', textContent: t('quick.failed') }));
  tools();
});

$('q-form').addEventListener('submit', (e) => {
  e.preventDefault();
  const q = $('q-in').value.trim();
  if (!q) return;
  ask(Q.selected ? `${q}\n\n«${Q.selected}»` : q);
});
$('q-copy').onclick = () => navigator.clipboard.writeText(Q.answer).then(() => {
  $('q-copy').textContent = t('quick.copied');
  setTimeout(() => ($('q-copy').textContent = t('quick.copy')), 1500);
});
$('q-chat').onclick = () => invoke('quick_to_chat', { text: Q.prompt });
$('q-replace').onclick = () => Q.answer.trim() && invoke('quick_replace', { text: Q.answer.trim() });
$('q-close').onclick = () => invoke('quick_hide');
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') invoke('quick_hide');
});

listen('quick-context', showContext);
invoke('quick_context').then(showContext);
// Hooks for the test harness.
window.nakhlaQuick = { state: () => ({ selected: Q.selected, answer: Q.answer, busy: Boolean(Q.id) }), ask, ready: true, win };
