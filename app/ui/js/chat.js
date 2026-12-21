// The chat screen: list of saved chats, messages, streaming replies.
import { invoke, listen, h, svg, ICON, progress, toast, modelLabel } from './api.js';
import { t, errText, size } from './i18n.js';
import { render as md } from './md.js';
import { kindOf, extractFile, imageDataUrl } from './docs.js';
import { renderChatList, ensureListTools, listQuery } from './chatlist.js';

const C = { chat: null, streaming: null, list: [], engine: null, dl: {} };
const $ = (id) => document.getElementById(id);
const newId = () => (crypto.randomUUID ? crypto.randomUUID() : `${Date.now().toString(16)}-${Math.random().toString(16).slice(2, 10)}`);

export const chatState = () => ({ chat: C.chat, streaming: Boolean(C.streaming), engine: C.engine, pending: C.pending });

// Other modules add buttons to the composer / chat header and context to each request.
const hooks = [];
export const onChatShown = (f) => hooks.push(f);
const contextProviders = [];
export const addContextProvider = (f) => contextProviders.push(f);
// The base instructions (personas.js replaces it with the chosen persona's).
let systemBase = (s) => s.system_prompt;
export const setSystemBase = (f) => (systemBase = f);
// Tools the model may call (agent mode, MCP): each provider gives { tools, system, run(name, args, msg, repaint) }.
const toolProviders = [];
export const addToolProvider = (f) => toolProviders.push(f);
const MAX_TOOL_ROUNDS = 8;

// Calls some servers leave in the text instead of tool_calls: <tool_call>{"name":…,"arguments":…}</tool_call>.
export function textToolCalls(text) {
  const calls = [];
  const rest = String(text || '').replace(/<tool_call>\s*([\s\S]*?)\s*<\/tool_call>/g, (all, body) => {
    try {
      const j = JSON.parse(body);
      if (j && j.name) calls.push({ id: '', type: 'function', function: { name: String(j.name), arguments: typeof j.arguments === 'string' ? j.arguments : JSON.stringify(j.arguments || {}) } });
      return '';
    } catch {
      return all;
    }
  });
  return { calls, rest };
}

// The model asked for tools: run them (changes ask the user first), then ask the model again.
async function toolRound(s, d) {
  const api = s.api;
  const roundText = s.msg.content.slice(s.roundStart || 0);
  const leaked = (d.tool_calls || []).length ? { calls: [], rest: roundText } : textToolCalls(roundText);
  const calls = [...(d.tool_calls || []), ...leaked.calls].filter((c) => c && c.function && c.function.name);
  if (!calls.length || d.error || (d.stats && d.stats.stopped) || api.round >= MAX_TOOL_ROUNDS) return false;
  s.msg.content = s.msg.content.slice(0, s.roundStart || 0) + leaked.rest;
  calls.forEach((c, i) => (c.id = c.id || `call_${api.round}_${i}`));
  api.history.push({ role: 'assistant', content: leaked.rest, tool_calls: calls });
  s.msg.steps = s.msg.steps || [];
  for (const c of calls) {
    let args = {};
    try {
      args = JSON.parse(c.function.arguments || '{}') || {};
    } catch {}
    const kit = api.kits.find((k) => k.tools.some((tl) => tl.function.name === c.function.name));
    let result;
    try {
      result = kit ? await kit.run(c.function.name, args, s.msg, paintStreaming) : `Unknown tool ${c.function.name}.`;
    } catch (e) {
      result = `Failed: ${String(e.message || e).slice(0, 300)}`;
    }
    api.history.push({ role: 'tool', tool_call_id: c.id, content: String(result).slice(0, 12000) });
  }
  api.round += 1;
  if (s.msg.content && !/\n$/.test(s.msg.content)) s.msg.content += '\n\n';
  s.roundStart = s.msg.content.length;
  paintStreaming();
  // The last round has no tools, so the model answers with what it found.
  await invoke('chat_send', { id: s.chatId, messages: api.history, system: api.system, tools: api.round < MAX_TOOL_ROUNDS ? api.tools : null });
  return true;
}

// Filters that may take a message before it is sent (e.g. "/remember …"); return true when handled.
const sendFilters = [];
export const addSendFilter = (f) => sendFilters.push(f);

// ---- attachments (ported from the Electron chat page) ----
C.pending = { files: [], images: [] };
const MAX_IMAGES = 4;
const MAX_FILES = 5;
const CHARS_PER_TOKEN = 3;
const FILE_SHARE = 0.6;

export async function addAttachments(list) {
  for (const f of list) {
    const kind = kindOf(f.name);
    try {
      if (kind === 'image') {
        if (C.pending.images.length >= MAX_IMAGES) throw new Error('too-many');
        C.pending.images.push(await imageDataUrl(f));
      } else {
        if (C.pending.files.length >= MAX_FILES) throw new Error('too-many');
        const note = { name: f.name, loading: true };
        C.pending.files.push(note);
        paintPending();
        try {
          Object.assign(note, await extractFile(f), { loading: false });
        } catch (e) {
          C.pending.files.splice(C.pending.files.indexOf(note), 1);
          throw e;
        }
      }
    } catch (e) {
      toast(`${f.name}: ${errText(e.message || e)}`, true);
    }
    paintPending();
  }
}

function paintPending() {
  const box = $('attach-preview');
  if (!box) return;
  box.replaceChildren();
  C.pending.images.forEach((url, i) => box.append(h('div', { class: 'att img' }, h('img', { src: url, alt: '' }), h('button', { class: 'att-x', title: t('chat.remove'), onclick: () => (C.pending.images.splice(i, 1), paintPending()) }, svg(ICON.x)))));
  C.pending.files.forEach((f, i) => box.append(h('div', { class: 'att' }, svg(ICON.file), h('span', { class: 'nm', dir: 'auto', text: f.name }), h('span', { class: 'mt n', text: f.loading ? '…' : f.pages ? t('chat.pages', { n: f.pages }) : t('chat.chars', { n: f.chars.toLocaleString('en') }) }), h('button', { class: 'att-x', title: t('chat.remove'), onclick: () => (C.pending.files.splice(i, 1), paintPending()) }, svg(ICON.x)))));
}

// Attached files go before the question, each inside <file> tags, cut to their share of the context.
function withFiles(m, fileBudget) {
  if (!m.files || !m.files.length) return m.content;
  const per = Math.floor(fileBudget / m.files.length);
  const blocks = m.files.map((f) => {
    const cut = f.text.length > per;
    return `<file name="${f.name.replace(/"/g, "'")}">\n${cut ? f.text.slice(0, per) : f.text}${cut ? `\n${t('chat.fileCut')}` : ''}\n</file>`;
  });
  return `${blocks.join('\n\n')}\n\n${m.content || t('chat.summarizeFile')}`;
}

// OpenAI content: text, or text + image parts (only the user's own pictures, only when the
// running model can see; otherwise a note, so a model without vision never gets images).
function apiContent(m, fileBudget, vision) {
  const text = withFiles(m, fileBudget);
  const images = m.role === 'user' && vision ? m.images || [] : [];
  if (!images.length) {
    if (m.images && m.images.length && !text) return t('chat.imageNotSeen');
    return text;
  }
  return [{ type: 'text', text: text || t('chat.describeImage') }, ...images.map((url) => ({ type: 'image_url', image_url: { url } }))];
}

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
  if (s.api && s.api.tools.length) {
    try {
      if (await toolRound(s, d)) return;
    } catch (e) {
      s.msg.error = String(e);
    }
  }
  if (d.error) s.msg.error = d.error;
  if (d.stats) {
    s.msg.timings = { predicted_per_second: d.stats.tps, predicted_n: d.stats.tokens };
    if (d.stats.stopped) s.msg.stopped = true;
    s.msg.model = d.model;
    const conn = C.engine && C.engine.connection;
    if (conn && conn.model === d.model && conn.model_id) s.msg.model_id = conn.model_id;
  }
  C.streaming = null;
  await save();
  if (isOpen()) paint();
  const chat = C.chat;
  if (chat && chat.id === s.chatId) for (const f of doneHooks) Promise.resolve(f(s.msg, chat)).catch(() => {});
});
// Called once a reply is finished and saved (e.g. learning facts for the memory).
const doneHooks = [];
export const onReplyDone = (f) => doneHooks.push(f);
// Lines under a reply added by other modules (e.g. what the memory learned).
const msgExtras = [];
export const addMessageExtra = (f) => msgExtras.push(f);
export const repaintChat = () => isOpen() && paint();
export const saveChat = () => save();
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
  ensureListTools(refreshList);
  const query = listQuery();
  C.list = query ? await invoke('chats_search', { query }) : await invoke('chats_list');
  renderChatList(C.list, query, {
    current: C.chat && C.chat.id,
    open: openChat,
    refresh: refreshList,
    deleted: (id) => {
      if (C.chat && C.chat.id === id) {
        C.chat = null;
        if (isOpen()) paint();
      }
    },
    renamed: (id, title) => {
      if (C.chat && C.chat.id === id) C.chat.title = title;
    },
  });
}

export async function openChat(id, messageIndex = -1) {
  const go = window.nakhla.go;
  if (id) {
    try {
      C.chat = await invoke('chat_get', { id });
    } catch (e) {
      toast(errText(e), true);
      C.chat = null;
    }
  } else C.chat = null;
  await go('chat');
  // From a search result: show the message that matched.
  const el = messageIndex >= 0 && document.querySelector(`.msgs-in > .msg:nth-child(${messageIndex + 1})`);
  if (el) {
    el.scrollIntoView({ block: 'center' });
    el.classList.add('hit');
    setTimeout(() => el.classList.remove('hit'), 2500);
  }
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
  // Attachments: files (text, PDF, Word) and pictures, by button or by dropping them on the chat.
  const input = h('input', { type: 'file', id: 'file-input', multiple: true, hidden: true, accept: '.pdf,.docx,.txt,.md,.csv,.json,.html,.xml,.py,.js,.ts,.rs,.c,.cpp,.cs,.java,.go,.sql,.log,.png,.jpg,.jpeg,.webp,.gif,.bmp' });
  input.addEventListener('change', () => {
    addAttachments([...input.files]);
    input.value = '';
  });
  const attach = h('button', { class: 'icon-btn', id: 'btn-attach', title: t('chat.attach'), 'aria-label': t('chat.attach'), onclick: () => input.click() }, svg(ICON.clip));
  const tools = h('div', { class: 'comp-tools', id: 'comp-tools' }, attach);
  const comp = h('div', { class: 'composer' }, h('div', { id: 'banner' }), h('div', { class: 'attach-preview', id: 'attach-preview' }), h('div', { class: 'composer-in' }, tools, ta, btn), input);
  const section = h('section', { class: 'chat' }, head, msgs, comp);
  section.addEventListener('dragover', (e) => {
    e.preventDefault();
    section.classList.add('over');
  });
  section.addEventListener('dragleave', (e) => {
    if (e.target === section) section.classList.remove('over');
  });
  section.addEventListener('drop', (e) => {
    e.preventDefault();
    section.classList.remove('over');
    addAttachments([...e.dataTransfer.files]);
  });
  main.replaceChildren(section);
  paintPending();
  hooks.forEach((f) => f(tools, head));
  paint();
  paintBanner();
  ta.focus();
}

function paintHead() {
  const s = C.engine || {};
  const conn = s.connection;
  $('chat-model').textContent = modelLabel(conn);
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
  if (m.role === 'user' && ((m.files && m.files.length) || (m.images && m.images.length))) {
    kids.push(h('div', { class: 'msg-att' }, ...(m.images || []).map((url) => h('img', { src: url, alt: '' })), ...(m.files || []).map((f) => h('span', { class: 'att' }, svg(ICON.file), h('span', { class: 'nm', dir: 'auto', text: f.name })))));
  }
  if (Array.isArray(m.steps) && m.steps.length) kids.push(h('div', { class: 'tool-steps' }, m.steps.map((st) => h('div', { class: `tool-step${st.failed ? ' failed' : ''}` }, h('span', { class: 'ti', text: st.failed ? '×' : '•' }), h('bdi', { text: st.label })))));
  if (m.reasoning) kids.push(h('details', { class: 'think', open: live && !m.content ? true : null }, h('summary', { text: t('chat.thinking') }), h('div', { text: m.reasoning })));
  kids.push(tx);
  if (Array.isArray(m.sources) && m.sources.length) {
    kids.push(h('div', { class: 'sources' }, ...m.sources.map((s, i) => (s.url ? h('button', { class: 'src', onclick: () => invoke('open_url', { url: s.url }), title: s.url }, h('b', { class: 'n', text: String(i + 1) }), h('span', { text: s.title || s.url })) : h('span', { class: 'src' }, h('b', { class: 'n', text: String(i + 1) }), h('span', { text: s.title || s.file || '' }))))));
  }
  const info = [];
  if (m.error) info.push(h('span', { class: 'err', text: t('chat.err', { e: errText(m.error) }) }));
  if (m.stopped) info.push(h('span', { text: t('chat.stopped') }));
  if (m.timings && m.timings.predicted_per_second) info.push(h('span', {}, h('bdi', { class: 'n', text: m.timings.predicted_per_second.toFixed(1) }), ` ${t('chat.tps', { n: '' }).trim()}`));
  if (m.model) info.push(h('span', { class: 'ltr', text: modelLabel({ model: m.model, model_id: m.model_id }) }));
  if (!live && m.role === 'assistant' && m.content) msgActions.forEach((f) => info.push(f(m)));
  if (info.length) kids.push(h('div', { class: 'info' }, info));
  if (!live) for (const f of msgExtras) {
    const e = f(m);
    if (e) kids.push(e);
  }
  return h('div', { class: `msg ${m.role}${m.error && !m.content ? ' error' : ''}` }, kids);
}

// Buttons under each finished reply (copy, read aloud, translate…), added by other modules.
const msgActions = [(m) => h('button', { class: 'msg-act', title: t('chat.copy'), 'aria-label': t('chat.copy'), onclick: () => navigator.clipboard.writeText(m.content).then(() => toast(t('chat.copied'))) }, svg(ICON.copy))];
export const addMessageAction = (f) => msgActions.push(f);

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
  if (!C.chat.title && first) C.chat.title = (first.content || (first.files && first.files[0] && first.files[0].name) || t('chat.untitled')).slice(0, 60);
  try {
    const saved = await invoke('chat_save', { chat: C.chat });
    C.chat.updatedAt = saved.updatedAt;
  } catch (e) {
    toast(errText(e), true);
  }
  refreshList();
}

// The instructions sent with a message: the persona's (or the user's own), the remembered facts, then context.
export function systemPrompt(settings, extra = []) {
  let system = systemBase(settings);
  const memory = settings.memory_enabled ? settings.memory || [] : [];
  if (memory.length) system += `\n\n${t('mem.context')}\n${memory.map((m) => `- ${m.text}`).join('\n')}`;
  if (extra.length) system += `\n\n${extra.join('\n\n')}`;
  return system;
}

export async function send(opts = {}) {
  const ta = $('composer');
  const text = ta.value.trim();
  const files = C.pending.files.filter((f) => !f.loading);
  const images = C.pending.images.slice();
  if ((!text && !files.length && !images.length) || C.streaming) return;
  for (const f of sendFilters) {
    if (text && (await f(text))) {
      ta.value = '';
      ta.style.height = 'auto';
      return;
    }
  }
  const st = await invoke('engine_state');
  C.engine = st;
  if (st.phase !== 'ready') {
    toast(t('chat.notready'), true);
    paintBanner();
    return;
  }
  ta.value = '';
  ta.style.height = 'auto';
  C.pending = { files: [], images: [] };
  paintPending();
  if (!C.chat) C.chat = { id: newId(), title: '', messages: [] };
  const user = { role: 'user', content: text };
  if (files.length) user.files = files.map(({ name, kind, text: ft, chars, pages }) => ({ name, kind, text: ft, chars, pages }));
  if (images.length) user.images = images;
  C.chat.messages.push(user);
  const msg = { role: 'assistant', content: '', reasoning: '' };
  C.chat.messages.push(msg);
  C.streaming = { chatId: C.chat.id, msg };
  paint();
  await save();
  try {
    // Extra context for this question (knowledge library, web search…) and its sources.
    const settings = await invoke('get_settings');
    const extra = [];
    for (const p of contextProviders) {
      const r = await p(text, settings, opts).catch(() => null);
      if (r && r.system) extra.push(r.system);
      if (r && r.sources && r.sources.length) msg.sources = (msg.sources || []).concat(r.sources);
    }
    const vision = Boolean(st.connection && st.connection.vision);
    const fileBudget = Math.floor(settings.context_size * CHARS_PER_TOKEN * FILE_SHARE);
    const history = C.chat.messages.slice(0, -1).filter((m) => !m.error).map((m) => ({ role: m.role, content: apiContent(m, fileBudget, vision) }));
    let system = systemPrompt(settings, extra);
    // Tools for this reply (agent mode, MCP) and their instructions.
    const kits = (await Promise.all(toolProviders.map((p) => Promise.resolve(p(settings)).catch(() => null)))).filter((k) => k && k.tools && k.tools.length);
    for (const k of kits) if (k.system) system += `\n\n${k.system}`;
    const tools = kits.flatMap((k) => k.tools);
    if (C.streaming) C.streaming.api = { history, system, tools, kits, round: 0 };
    await invoke('chat_send', { id: C.chat.id, messages: history, system, tools: tools.length ? tools : null });
  } catch (e) {
    msg.error = String(e);
    C.streaming = null;
    paint();
    save();
  }
}
