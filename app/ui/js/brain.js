// "عقل جهازك" (the Electron app's brain.js): the user's folders become library folders, Rust keeps
// a list of every file name (for find_files) and says when the computer has been idle; then this
// page reads new and changed files into the library (kb.js indexAll) and stops when the user is
// back. In the chat: search_my_files (by meaning) and find_files / read_file / open.
import { invoke, listen, h, toast } from './api.js';
import { t, errText } from './i18n.js';
import { addToolProvider, addContextProvider } from './chat.js';
import { addSettingsSection, setting } from './pages.js';
import { indexAll, indexing } from './kb.js';
import { AGENT_TOOLS, runAgentTool } from './agent.js';
import './prefs-i18n.js';

const B = { progress: null, paused: false, error: null };
const $ = (id) => document.getElementById(id);
const fmt = (n) => Number(n || 0).toLocaleString('en');

/// Reads new and changed files. In the background it stops as soon as the user touches the
/// computer (the next idle minute continues).
export async function readFiles(background) {
  const st = await invoke('brain_status');
  if (!st.enabled || !st.engine || !st.model || indexing()) return st;
  B.paused = false;
  B.error = null;
  B.progress = { done: 0, total: 0 };
  paint();
  try {
    const r = await indexAll((p) => {
      B.progress = p.running ? p : null;
      paint();
    }, background ? { stopWhen: async () => (await invoke('idle_seconds_cmd')) < 5 } : {});
    if (r && r.stopped) {
      B.paused = true;
      await invoke('brain_unfinished');
    }
  } catch (e) {
    B.error = String(e.message || e);
    if (background) await invoke('brain_unfinished');
  } finally {
    B.progress = null;
    paint();
  }
  return invoke('brain_status');
}

listen('brain-pass', () => readFiles(true));

// ---- Settings ----
async function paint(box = $('brain-set')) {
  if (!box) return;
  const st = await invoke('brain_status');
  const kids = [];
  kids.push(setting(t('brain.enable'), t('brain.enable.note'), h('div', { class: 'seg', id: 'brain-onoff' }, ...[[false, t('settings.off')], [true, t('settings.on')]].map(([v, label]) => h('button', { class: v === st.enabled ? 'on' : '', 'data-v': String(v), text: label, onclick: async () => {
    try {
      await invoke('brain_enable', { on: v });
    } catch (e) {
      toast(errText(e), true);
    }
    await paint();
    if (v) readFiles(false);
  } })))));
  if (st.enabled) {
    const rows = st.folders.map((f) => h('div', { class: 'brain-folder' }, h('span', { class: 'grow ltr', text: f }), h('button', { class: 'btn-ghost btn-sm', text: t('brain.remove'), onclick: async () => {
      await invoke('brain_remove_folder', { path: f });
      paint();
    } })));
    const add = h('button', { class: 'btn btn-g btn-sm', id: 'brain-add', text: t('brain.add'), onclick: async () => {
      const f = await invoke('pick_folder');
      if (!f) return;
      try {
        await invoke('brain_add_folder', { path: f });
      } catch (e) {
        toast(errText(e), true);
      }
      await paint();
      readFiles(false);
    } });
    kids.push(setting(t('brain.folders'), t('brain.note'), h('div', { class: 'brain-folders', id: 'brain-folders' }, ...rows, h('div', {}, add))));
    let line;
    if (B.progress) line = B.progress.total ? t('brain.running', { d: fmt(B.progress.done), t: fmt(B.progress.total) }) : t('brain.listing');
    else if (!st.engine || !st.model) line = t('brain.needModel');
    else if (B.error) line = errText(B.error);
    else if (B.paused) line = t('brain.paused');
    else if (st.known) line = `${t('brain.status', { k: fmt(st.known), r: fmt(st.read), p: fmt(st.passages) })}${st.updatedAt ? ` ${t('brain.updated', { t: new Date(st.updatedAt).toLocaleString(document.documentElement.lang === 'en' ? 'en' : 'ar-u-nu-latn') })}` : ''}`;
    else line = t('brain.never');
    const now = h('button', { class: 'btn btn-p btn-sm', id: 'brain-refresh', disabled: B.progress || !st.engine || !st.model ? true : null, text: t('brain.refresh'), onclick: async () => {
      now.disabled = true;
      try {
        await invoke('brain_refresh');
      } catch (e) {
        toast(errText(e), true);
      }
      await readFiles(false);
    } });
    const status = setting(t('brain.state'), line, now);
    status.querySelector('.note').id = 'brain-status';
    kids.push(status);
  }
  box.replaceChildren(...kids);
}

addSettingsSection(() => {
  const box = h('div', { id: 'brain-set' });
  paint(box);
  return [h('div', { class: 'sec', id: 'brain-sec' }, h('h2', { text: t('brain.title') })), h('p', { class: 'brain-desc', text: t('brain.desc') }), box];
});

// ---- the chat ----
const SEARCH = { type: 'function', function: { name: 'search_my_files', description: "Search inside the user's own files (documents, PDFs, notes, bills, contracts) by meaning. Use it when the user asks about something that is probably written in their files. Returns passages with the file path.", parameters: { type: 'object', properties: { question: { type: 'string', description: 'What to look for, as a full question or phrase.' } }, required: ['question'] } } };
const READS = new Set(['find_files', 'read_file', 'open']);

async function searchMyFiles(args, msg, repaint) {
  const step = { label: `${t('brain.step.search')} · ${String(args.question || '').slice(0, 60)}` };
  msg.steps = msg.steps || [];
  msg.steps.push(step);
  repaint();
  try {
    const found = await invoke('kb_search', { question: String(args.question || ''), limit: 6 });
    if (!found.length) return 'Nothing in the indexed files matches. Try find_files with words from the file name, or other words.';
    msg.sources = [...(msg.sources || []), ...found.map((p) => ({ title: p.name, url: '', file: p.file }))];
    return found.map((p, i) => `[${i + 1}] ${p.file}\n${p.text}`).join('\n\n').slice(0, 12000);
  } catch (e) {
    step.failed = true;
    repaint();
    return `Failed: ${String(e).slice(0, 300)}`;
  }
}

addToolProvider(async (settings) => {
  if (!settings.brain_enabled || !(settings.brain_folders || []).length) return null;
  // With agent mode on, its kit already offers find_files / read_file / open.
  const tools = [SEARCH, ...(settings.agent_mode ? [] : AGENT_TOOLS.filter((x) => READS.has(x.function.name)))];
  const system = `The user's files in these folders are indexed: ${settings.brain_folders.join(', ')}. When a question is probably answered by something in their own files (a contract, a bill, notes, a document), call search_my_files first; use find_files for names, types and dates. Say which file the answer came from, and offer to open it.`;
  return { tools, system, run: (name, args, msg, repaint) => (name === 'search_my_files' ? searchMyFiles(args, msg, repaint) : runAgentTool(name, args, msg, repaint)) };
});

// "ابحث في ملفاتي: …" asks for the user's files outright: the passages are looked up before the
// reply, so a small model that would not call search_my_files still answers from them.
const OWN_FILES = /ملف(?:ّ)?ات[يى]|مستندات[يى]|وثائق[يى]|\bmy (?:files|documents|docs)\b/i;
addContextProvider(async (question, settings) => {
  if (!settings.brain_enabled || !(settings.brain_folders || []).length || settings.kb_in_chat || !OWN_FILES.test(question || '')) return null;
  const found = await invoke('kb_search', { question, limit: 5 });
  if (!found.length) return null;
  const blocks = found.map((p, i) => `[${i + 1}] ${p.name}\n${p.text}`).join('\n\n').slice(0, 12000);
  return { system: `${t('kb.context')}\n\n${blocks}`, sources: found.map((p) => ({ title: p.name, url: '', file: p.file })) };
});

// For tests.
window.nakhlaBrain = { readFiles, state: () => ({ ...B }) };
