// The chat screen: list of saved chats, messages, streaming replies.
import { invoke, listen, h, svg, ICON, progress, toast } from './api.js';
import { t, errText, size } from './i18n.js';
import { render as md } from './md.js';

const C = { chat: null, streaming: null, list: [], engine: null, dl: {} };
const $ = (id) => document.getElementById(id);
const newId = () => (crypto.randomUUID ? crypto.randomUUID() : `${Date.now().toString(16)}-${Math.random().toString(16).slice(2, 10)}`);

export const chatState = () => ({ chat: C.chat, streaming: Boolean(C.streaming), engine: C.engine });

listen('chat-delta', (d) => {
  const s = C.streaming;
  if (!s || d.id !== s.chatId) return;
  s.msg.content += d.content || '';
  s.msg.reasoning = (s.msg.reasoning || '') + (d.reasoning || '');
  paintStreaming();
});
listen('chat-done', async (d) => {
  const s = C.streaming;
  if (!s || d.id !== s.chatId) return;
  if (d.error) s.msg.error = d.error;
  if (d.stats) {
    s.msg.timings = { predicted_per_second: d.stats.tps, predicted_n: d.stats.tokens };
    if (d.stats.stopped) s.msg.stopped = true;
    s.msg.model = d.model;
  }
  C.streaming = null;
  await save();
  if (isOpen()) paint();
});
listen('engine-state', (s) => {
  C.engine = s;
  if (isOpen()) paintBanner();
});
listen('model-progress', (s) => {
  C.dl[s.id] = s;
  if (isOpen()) paintBanner();
});

const isOpen = () => Boolean(document.querySelector('.chat'));

export async function refreshList() {
  C.list = await invoke('chats_list');
  const box = $('chat-list');
  box.replaceChildren();
  if (!C.list.length) box.append(h('div', { class: 'side-empty', text: t('nav.nochats') }));
  for (const c of C.list) {
    const del = h('span', { class: 'icon-btn', role: 'button', title: t('chat.delete'), onclick: async (e) => {
      e.stopPropagation();
      await invoke('chat_delete', { id: c.id });
      if (C.chat && C.chat.id === c.id) C.chat = null;
      refreshList();
      if (isOpen()) paint();
    } }, svg(ICON.trash));
    box.append(h('button', { class: `ci${C.chat && C.chat.id === c.id ? ' on' : ''}`, onclick: () => openChat(c.id) }, h('span', { text: c.title || t('chat.untitled') }), del));
  }
}

export async function openChat(id) {
  const go = window.nakhla.go;
  if (id) {
    try {
      C.chat = await invoke('chat_get', { id });
    } catch (e) {
      toast(errText(e), true);
      C.chat = null;
    }
  } else C.chat = null;
  go('chat');
}

export async function showChat(main) {
  C.engine = await invoke('engine_state');
  const head = h('div', { class: 'chat-head' }, h('span', { class: 'mname', id: 'chat-model' }), h('span', { class: 'meta', id: 'chat-meta' }));
  const msgs = h('div', { class: 'msgs', id: 'msgs' });
  const ta = h('textarea', { id: 'composer', rows: '1', placeholder: t('chat.ph'), 'aria-label': t('chat.ph') });
  const btn = h('button', { class: 'btn btn-p', id: 'send', style: 'height:36px;padding:0 12px' });
  ta.addEventListener('input', () => {
    ta.style.height = 'auto';
    ta.style.height = `${Math.min(220, ta.scrollHeight)}px`;
  });
  ta.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      send();
    }
  });
  btn.addEventListener('click', () => (C.streaming ? invoke('chat_stop') : send()));
  const comp = h('div', { class: 'composer' }, h('div', { id: 'banner' }), h('div', { class: 'composer-in' }, ta, btn));
  main.replaceChildren(h('section', { class: 'chat' }, head, msgs, comp));
  paint();
  paintBanner();
  ta.focus();
}

function paintHead() {
  const s = C.engine || {};
  const conn = s.connection;
  $('chat-model').textContent = conn ? conn.model : '';
  $('chat-meta').textContent = conn ? conn.engine : '';
}

function msgEl(m, live) {
  const tx = h('div', { class: 'tx' });
  if (m.role === 'user') tx.textContent = m.content;
  else {
    tx.append(md(m.content));
    if (live) tx.append(h('span', { class: 'caret' }));
  }
  const kids = [];
  if (m.reasoning) kids.push(h('details', { class: 'think', open: live && !m.content ? true : null }, h('summary', { text: t('chat.thinking') }), h('div', { text: m.reasoning })));
  kids.push(tx);
  const info = [];
  if (m.error) info.push(h('span', { class: 'err', text: t('chat.err', { e: errText(m.error) }) }));
  if (m.stopped) info.push(h('span', { text: t('chat.stopped') }));
  if (m.timings && m.timings.predicted_per_second) info.push(h('span', { class: 'n', text: t('chat.tps', { n: m.timings.predicted_per_second.toFixed(1) }) }));
  if (m.model) info.push(h('span', { class: 'ltr', text: m.model }));
  if (info.length) kids.push(h('div', { class: 'info' }, info));
  return h('div', { class: `msg ${m.role}${m.error && !m.content ? ' error' : ''}` }, kids);
}

function paint() {
  const box = $('msgs');
  if (!box) return;
  paintHead();
  paintSend();
  box.replaceChildren();
  if (!C.chat || !C.chat.messages.length) {
    const sugs = ['chat.sug.1', 'chat.sug.2', 'chat.sug.3'].map((k) => h('button', { class: 'sug', text: t(k), onclick: () => (($('composer').value = t(k)), send()) }));
    box.append(h('div', { class: 'empty-chat' }, h('h1', { text: t('chat.empty.t') }), h('p', { text: t('chat.empty.b') }), h('div', { class: 'sugs' }, sugs)));
    return;
  }
  const inner = h('div', { class: 'msgs-in' });
  C.chat.messages.forEach((m, i) => inner.append(msgEl(m, C.streaming && i === C.chat.messages.length - 1)));
  box.append(inner);
  box.scrollTop = box.scrollHeight;
}

function paintStreaming() {
  const box = $('msgs');
  if (!box) return;
  const inner = box.querySelector('.msgs-in');
  const last = inner && inner.lastElementChild;
  if (!last) return paint();
  const near = box.scrollHeight - box.scrollTop - box.clientHeight < 80;
  last.replaceWith(msgEl(C.streaming.msg, true));
  if (near) box.scrollTop = box.scrollHeight;
}

function paintSend() {
  const btn = $('send');
  if (!btn) return;
  btn.replaceChildren(svg(C.streaming ? ICON.stop : ICON.send));
  btn.title = C.streaming ? t('chat.stop') : t('chat.send');
  btn.setAttribute('aria-label', btn.title);
  btn.className = C.streaming ? 'btn btn-g' : 'btn btn-p';
}

async function paintBanner() {
  const box = $('banner');
  if (!box) return;
  paintHead();
  const s = C.engine || {};
  box.replaceChildren();
  if (s.phase === 'ready') return;
  const settings = await invoke('get_settings');
  const dl = C.dl[settings.model];
  let content;
  if (!settings.model) content = [h('span', { class: 'grow', text: t('chat.needmodel') }), h('button', { class: 'btn btn-g btn-sm', onclick: () => window.nakhla.go('models'), text: t('chat.pick') })];
  else if (dl && dl.state === 'downloading') content = [h('span', { class: 'grow', text: `${settings.model} · ${t('prog.of', { a: size(dl.done), b: size(dl.total) })}` }), progress(dl.done, dl.total, '')];
  else if (s.phase === 'installing' || s.phase === 'starting') content = [h('span', { class: 'grow', text: t(`st.${s.phase}`) }), progress(s.done || 0, s.total || 0, '')];
  else content = [h('span', { class: 'grow', text: s.phase === 'error' ? `${t('st.error')}: ${errText(s.error)}` : t('chat.notready') }), h('button', { class: 'btn btn-g btn-sm', onclick: () => invoke('engine_start', {}).catch((e) => toast(errText(e), true)), text: t('chat.start') })];
  box.append(h('div', { class: 'banner' }, content));
}

async function save() {
  if (!C.chat) return;
  const first = C.chat.messages.find((m) => m.role === 'user');
  if (!C.chat.title && first) C.chat.title = first.content.slice(0, 60);
  try {
    const saved = await invoke('chat_save', { chat: C.chat });
    C.chat.updatedAt = saved.updatedAt;
  } catch (e) {
    toast(errText(e), true);
  }
  refreshList();
}

export async function send() {
  const ta = $('composer');
  const text = ta.value.trim();
  if (!text || C.streaming) return;
  const st = await invoke('engine_state');
  C.engine = st;
  if (st.phase !== 'ready') {
    toast(t('chat.notready'), true);
    paintBanner();
    return;
  }
  ta.value = '';
  ta.style.height = 'auto';
  if (!C.chat) C.chat = { id: newId(), title: '', messages: [] };
  C.chat.messages.push({ role: 'user', content: text });
  const msg = { role: 'assistant', content: '', reasoning: '' };
  const history = C.chat.messages.filter((m) => !m.error).map((m) => ({ role: m.role, content: m.content }));
  C.chat.messages.push(msg);
  C.streaming = { chatId: C.chat.id, msg };
  paint();
  await save();
  try {
    await invoke('chat_send', { id: C.chat.id, messages: history });
  } catch (e) {
    msg.error = String(e);
    C.streaming = null;
    paint();
    save();
  }
}
