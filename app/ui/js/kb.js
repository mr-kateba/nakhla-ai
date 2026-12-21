// "مكتبتي" — the knowledge library page, indexing loop (the page reads the documents with docs.js,
// Rust splits and embeds them) and the chat context from the closest passages.
import { invoke, listen, h, svg, ICON, progress, toast } from './api.js';
import { t, size, errText } from './i18n.js';
import { extractFile } from './docs.js';
import { onChatShown, addContextProvider } from './chat.js';

const K = { running: false, done: 0, total: 0, file: '', model: null };
const $ = (id) => document.getElementById(id);
const base = (p) => String(p).split(/[\\/]/).pop();
const isPage = () => Boolean(document.querySelector('.page.kb'));

listen('kb-model-progress', (p) => {
  K.model = p;
  if (p.state === 'error') toast(errText(p.error), true);
  if (isPage()) showLibrary($('main'));
});

/// Reads every new or changed file of the library folders. Returns { done, failed, stopped }.
/// `stopWhen` (optional, async) is asked before each file: true stops the run (e.g. the user is back).
export async function indexAll(onStep = () => {}, { stopWhen } = {}) {
  if (K.running) return null;
  K.running = true;
  let failed = 0;
  let stopped = false;
  const step = () => onStep({ done: K.done, total: K.total, file: K.file, running: K.running });
  try {
    const plan = await invoke('kb_plan');
    K.total = plan.length;
    K.done = 0;
    for (const f of plan) {
      if (stopWhen && (await stopWhen())) {
        stopped = true;
        break;
      }
      K.file = base(f.path);
      step();
      try {
        const buf = await invoke('kb_read', { path: f.path });
        const file = new File([new Uint8Array(buf)], base(f.path));
        const r = await extractFile(file);
        await invoke('kb_add_text', { path: f.path, size: f.size, mtime: f.mtime, text: r.text });
      } catch (e) {
        const code = String(e.message || e).split(/[:\n]/)[0];
        if (/^kb-(no-engine|no-model|engine-failed)/.test(code)) throw e;
        failed += 1;
        await invoke('kb_mark_error', { path: f.path, size: f.size, mtime: f.mtime, code: code || 'file-unreadable' });
      }
      K.done += 1;
      step();
    }
    return { done: K.done, failed, stopped };
  } finally {
    K.running = false;
    K.file = '';
    await invoke('kb_release').catch(() => {});
    step();
  }
}
export const indexing = () => K.running;

export async function showLibrary(main) {
  const st = await invoke('kb_status');
  const page = h('div', { class: 'page kb' });
  page.append(h('div', { class: 'ph' }, h('h1', { text: t('kb.title') }), h('p', { text: t('kb.sub') })));
  const repaint = () => isPage() && showLibrary(main);
  // What it needs first: llama.cpp (from Engines) and the reading model.
  if (!st.engine) page.append(h('div', { class: 'banner' }, h('span', { class: 'grow', text: t('kb.needEngine') }), h('button', { class: 'btn btn-g btn-sm', text: t('nav.engines'), onclick: () => window.nakhla.go('engines') })));
  else if (!st.model) {
    const p = K.model;
    const row = h('div', { class: 'banner' }, h('span', { class: 'grow', text: t('kb.needModel') }));
    if (p && p.state === 'downloading') row.append(progress(p.done, p.total, t('prog.of', { a: size(p.done), b: size(p.total) }), () => invoke('kb_model_cancel'), t('m.cancel')));
    else row.append(h('button', { class: 'btn btn-g btn-sm', text: p && p.state === 'paused' ? t('m.resume') : t('m.download'), onclick: () => invoke('kb_model_download').catch((e) => toast(errText(e), true)) }));
    page.append(row);
  }
  page.append(h('div', { class: 'sec' }, h('h2', { text: t('kb.folders') }), h('button', { class: 'btn btn-g btn-sm', text: t('kb.addFolder'), onclick: async () => {
    const f = await invoke('pick_folder');
    if (f) await invoke('kb_add_folder', { path: f }).catch((e) => toast(errText(e), true));
    repaint();
  } })));
  const folders = st.folders || [];
  if (!folders.length) page.append(h('p', { class: 'empty', text: t('kb.noFolders') }));
  page.append(h('div', { class: 'rows' }, folders.map((f) => h('div', { class: 'mrow' }, h('div', {}, h('div', { class: 'nm' }, h('span', { class: 'ltr', text: f }))), h('div', { class: 'acts' }, h('button', { class: 'btn-ghost', text: t('chat.remove'), onclick: async () => {
    await invoke('kb_remove_folder', { path: f });
    repaint();
  } }))))));
  const live = h('div', { id: 'kb-live', style: 'margin-top:16px' });
  const paintLive = () => {
    live.replaceChildren();
    if (K.running) live.append(progress(K.done, K.total, `${t('prog.of', { a: K.done, b: K.total })} · ${K.file}`));
  };
  const indexBtn = h('button', { class: 'btn btn-p', disabled: !st.engine || !st.model || !folders.length || K.running ? true : null, text: t('kb.index'), onclick: async () => {
    indexBtn.disabled = true;
    try {
      const r = await indexAll(paintLive);
      if (r) toast(t('kb.indexed', { n: r.done, f: r.failed }));
    } catch (e) {
      toast(errText(e.message || e), true);
    }
    repaint();
  } });
  page.append(h('div', { style: 'margin-top:18px;display:flex;gap:12px;align-items:center' }, indexBtn, h('span', { class: 'mt', text: t('kb.stats', { f: st.files, c: st.chunks }) })), live);
  paintLive();
  if ((st.list || []).length) {
    page.append(h('div', { class: 'sec' }, h('h2', { text: t('kb.files') })));
    page.append(h('div', { class: 'rows' }, st.list.slice(0, 200).map((f) => h('div', { class: 'mrow' }, h('div', {}, h('div', { class: 'nm', text: f.name }), h('div', { class: 'mt' }, f.error ? h('span', { class: 'err', text: errText(f.error) }) : h('span', { text: t('kb.passages', { n: f.chunks }) }))), h('span')))));
  }
  main.replaceChildren(page);
}

// The book button in the composer: answer from the library.
onChatShown(async (tools) => {
  const s = await invoke('get_settings');
  const b = h('button', { class: `icon-btn${s.kb_in_chat ? ' on' : ''}`, id: 'btn-kb', title: t('kb.toggle'), 'aria-label': t('kb.toggle'), 'aria-pressed': String(s.kb_in_chat) }, svg(ICON.book));
  b.onclick = async () => {
    const now = await invoke('set_settings', { patch: { kb_in_chat: !b.classList.contains('on') } });
    b.classList.toggle('on', now.kb_in_chat);
    b.setAttribute('aria-pressed', String(now.kb_in_chat));
    toast(now.kb_in_chat ? t('kb.on') : t('kb.off'));
  };
  tools.append(b);
});

addContextProvider(async (question, settings) => {
  if (!settings.kb_in_chat || !question) return null;
  const passages = await invoke('kb_search', { question, limit: 5 });
  if (!passages.length) return null;
  const blocks = passages.map((p, i) => `[${i + 1}] ${p.name}\n${p.text}`).join('\n\n');
  return { system: `${t('kb.context')}\n\n${blocks}`, sources: passages.map((p) => ({ title: p.name, url: '', file: p.file })) };
});
