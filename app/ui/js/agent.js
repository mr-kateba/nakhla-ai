// "وضع الوكيل" (agent mode) and MCP tools in the chat, ported from the Electron app's
// lib/agenttools.js: reading runs at once, a change runs only after the user approves the plan
// (Rust plans it, then runs it into the request's journal, so "تراجع" puts everything back).
import { invoke, listen, h, svg, ICON, toast } from './api.js';
import { t, errText } from './i18n.js';
import { extractFile } from './docs.js';
import { onChatShown, addToolProvider, addMessageAction, refreshList } from './chat.js';

const fn = (name, description, properties, required = []) => ({ type: 'function', function: { name, description, parameters: { type: 'object', properties, required } } });
const str = (description) => ({ type: 'string', description });
const strs = (description) => ({ type: 'array', items: { type: 'string' }, description });
const pairs = { type: 'array', description: 'What goes where.', items: { type: 'object', properties: { from: str('File or folder path.'), to: str('Destination folder (ending with \\) or full new path.') }, required: ['from', 'to'] } };

export const AGENT_TOOLS = [
  fn('list_folder', 'List what is in a folder: names, types, sizes, dates, and counts by type.', { path: str('Folder path; Desktop, Documents, Downloads, Pictures, Videos and Music also work as names.') }, ['path']),
  fn('find_files', 'Find files by name, type or date (newest first). Use plain words from the file name, not a pattern.', { query: str('Words in the file name (optional).'), type: { type: 'string', enum: ['images', 'videos', 'audio', 'documents', 'archives', 'programs', 'code', 'other'] }, extension: str('For example pdf (optional).'), folder: str('Only inside this folder (optional).'), modified_after: str('YYYY-MM-DD (optional).'), modified_before: str('YYYY-MM-DD (optional).') }),
  fn('read_file', 'Read the text of one file (documents, PDF, Word, text, code).', { path: str('Full path of the file.') }, ['path']),
  fn('open', 'Open a file or folder for the user with its usual program (not programs or scripts).', { path: str('Full path.') }, ['path']),
  fn('find_duplicates', 'Find identical files (same content) in a folder and its subfolders. Shows which copy is kept (the oldest).', { folder: str('Folder path.') }, ['folder']),
  fn('organize_folder', 'Sort the files directly in a folder into subfolders by type (pictures, documents, videos…) or by month. One call does the whole folder.', { folder: str('Folder path.'), by: { type: 'string', enum: ['type', 'date'] } }, ['folder']),
  fn('create_folder', 'Create a folder.', { path: str('Full path of the new folder.') }, ['path']),
  fn('move', 'Move files or folders. Give all of them in one call.', { items: pairs }, ['items']),
  fn('copy', 'Copy files. Give all of them in one call.', { items: pairs }, ['items']),
  fn('rename', 'Rename one file or folder.', { path: str('Current full path.'), new_name: str('New name with its extension, no folder.') }, ['path', 'new_name']),
  fn('delete', 'Move files or folders to the Recycle Bin. Only what the user asked to delete.', { paths: strs('Full paths.') }, ['paths']),
  fn('write_text_file', 'Create or replace a text file (txt, md, csv, html, code…).', { path: str('Full path with extension.'), content: str('The whole text of the file.') }, ['path', 'content']),
  fn('images_to_pdf', 'Make one PDF from pictures (JPG or PNG), one picture per page, in the given order.', { images: strs('Full paths of the pictures.'), output: str('Full path of the PDF (optional).') }, ['images']),
  fn('open_app', 'Start an installed program by its name (Chrome, Word, Steam, Calculator…).', { name: str('The program name.') }, ['name']),
];
const READS = new Set(['list_folder', 'find_files', 'read_file', 'find_duplicates', 'open', 'open_app']);
const MAX_RESULT = 12000;

export function agentRules(places) {
  const where = Object.entries(places).map(([k, v]) => `${k}: ${v}`).join('\n');
  const only = places.folder ? `You may only use this folder and what is inside it: ${places.folder}` : `The user's folders on this Windows computer:\n${where}`;
  return `${only}\n\nYou can work on the user's files with tools: look first (list_folder, find_files), never guess a path, then act. Sort a whole folder with organize_folder; move or copy many files in ONE call. Delete only what the user asked to delete. Every change is shown to the user, who approves or refuses it; if refused, stop and ask what to do instead. You cannot run commands or scripts. When done, say in one or two sentences what changed. All changes can be undone with the button under your reply.`;
}

// ---- the confirmation (a small modal; the chat waits for the answer) ----
export function confirmBox({ title, text, list = [], ok, cancel, danger = false }) {
  return new Promise((resolve) => {
    const done = (v) => {
      back.remove();
      document.removeEventListener('keydown', onKey);
      resolve(v);
    };
    const onKey = (e) => {
      if (e.key === 'Escape') done(false);
    };
    const okBtn = h('button', { class: `btn ${danger ? 'btn-danger' : 'btn-p'}`, id: 'dlg-ok', text: ok, onclick: () => done(true) });
    const box = h('div', { class: 'dlg', role: 'dialog', 'aria-modal': 'true', 'aria-label': title },
      h('h2', { text: title }),
      text ? h('p', { class: 'dlg-t', text }) : null,
      list.length ? h('ul', { class: 'dlg-list' }, list.map((l) => h('li', {}, h('bdi', { text: l })))) : null,
      h('div', { class: 'dlg-b' }, h('button', { class: 'btn btn-g', id: 'dlg-cancel', text: cancel, onclick: () => done(false) }), okBtn));
    const back = h('div', { class: 'dlg-back' }, box);
    document.body.append(back);
    document.addEventListener('keydown', onKey);
    // Deleting: Enter does not confirm by accident.
    (danger ? box.querySelector('#dlg-cancel') : okBtn).focus();
  });
}

const base = (p) => String(p || '').split(/[\\/]/).pop();
const short = (p) => String(p || '').split(/[\\/]/).slice(-2).join('\\');
// A name or short path inside an Arabic or English line: the path reads left to right (like Windows
// shows it), each part keeps its own direction (an Arabic folder of two words stays in order), and
// an Arabic file name stays left of its extension ("صورة-1.png", not "png.1-صورة").
const part = (x) => { const m = x.match(/^(.+?)(\.[A-Za-z0-9]{1,8})$/); return m ? `\u2068${m[1]}\u2069${m[2]}` : `\u2068${x}\u2069`; };
const iso = (s) => `\u2066${String(s).split('\\').map(part).join('\\')}\u2069`;

function planLines(plan) {
  return plan.steps.map((s) => {
    const to = base(s.from) === base(s.to) ? iso(short(s.to).split('\\')[0]) : iso(short(s.to));
    if (s.op === 'move') return t('agent.op.move', { a: iso(base(s.from)), b: to });
    if (s.op === 'copy') return t('agent.op.copy', { a: iso(base(s.from)), b: to });
    if (s.op === 'mkdir') return t('agent.op.mkdir', { a: iso(base(s.path)) });
    if (s.op === 'trash') return t('agent.op.trash', { a: iso(short(s.path)) });
    if (s.op === 'write') return t(s.overwrite ? 'agent.op.overwrite' : 'agent.op.write', { a: iso(short(s.path)) });
    return t('agent.op.pdf', { a: iso(short(s.path)) });
  });
}

function planSummary(p) {
  const parts = [];
  for (const [k, key] of [['moves', 'agent.n.moves'], ['copies', 'agent.n.copies'], ['new_folders', 'agent.n.folders'], ['deletes', 'agent.n.deletes'], ['writes', 'agent.n.writes'], ['pdfs', 'agent.n.pdfs']]) if (p[k]) parts.push(t(key, { n: p[k] }));
  return parts.join(t('agent.sep'));
}

function stepLabel(name, a) {
  const what = a.path || a.folder || a.query || a.name || (a.paths && a.paths[0]) || (a.items && a.items[0] && a.items[0].from) || (a.images && a.images[0]) || '';
  return `${t(`agent.step.${name}`)}${what ? ` · ${base(what) || what}` : ''}`;
}

// Runs one agent call; returns the text given back to the model.
export async function runAgentTool(name, args, msg, repaint) {
  const step = { label: stepLabel(name, args) };
  msg.steps = msg.steps || [];
  msg.steps.push(step);
  repaint();
  const fail = (e) => {
    step.failed = true;
    repaint();
    const code = String(e && (e.message || e)).split(':')[0];
    return `Failed: ${String(e && (e.message || e)).slice(0, 300)}. ${code === 'agent-denied' ? 'That place is protected (Windows, programs, app data, or outside the allowed folder); choose another place.' : ''}`;
  };
  try {
    if (READS.has(name)) {
      const r = await invoke('agent_read', { name, args });
      if (name === 'read_file' && r.needs_reader) {
        const buf = await invoke('agent_bytes', { path: r.file });
        const doc = await extractFile(new File([new Uint8Array(buf)], base(r.file)));
        r.text = doc.text.slice(0, MAX_RESULT);
        r.truncated = doc.text.length > MAX_RESULT;
        delete r.needs_reader;
      }
      if (name === 'read_file' && r.file) msg.sources = [...(msg.sources || []), { title: base(r.file), url: '', file: r.file }];
      return JSON.stringify(r).slice(0, MAX_RESULT);
    }
    const plan = await invoke('agent_plan', { name, args });
    const total = plan.moves + plan.copies + plan.new_folders + plan.deletes + plan.writes + plan.pdfs;
    if (!total) return 'Nothing to change (already done).';
    const more = total > plan.steps.length ? [t('agent.more', { n: total - plan.steps.length })] : [];
    const ok = await confirmBox({ title: t('agent.ask'), text: planSummary(plan), list: [...planLines(plan), ...more], ok: plan.deletes ? t('agent.doDelete') : t('agent.doIt'), cancel: t('agent.no'), danger: Boolean(plan.deletes) });
    if (!ok) {
      step.failed = true;
      step.label = `${step.label} · ${t('agent.refused')}`;
      repaint();
      return 'The user refused this change. Nothing was changed. Ask what they want instead.';
    }
    msg.journal = msg.journal || `j-${Date.now().toString(16)}-${Math.random().toString(16).slice(2, 8)}`;
    const r = await invoke('agent_run', { planId: plan.planId, journal: msg.journal });
    msg.changed = (msg.changed || 0) + r.done;
    if (r.failed.length) step.failed = true;
    repaint();
    return JSON.stringify({ files_moved: plan.moves, files_copied: plan.copies, folders_created: plan.new_folders, moved_to_recycle_bin: plan.deletes, files_written: plan.writes, pdfs_made: plan.pdfs, failed: r.failed.slice(0, 20), created: r.created });
  } catch (e) {
    return fail(e);
  }
}

// ---- the chat: tools, the composer button, undo under the reply ----
addToolProvider(async (settings) => {
  if (!settings.agent_mode) return null;
  return { tools: AGENT_TOOLS, system: agentRules(await invoke('agent_places')), run: runAgentTool };
});

// MCP: each tool is confirmed once per chat and tool.
const allowed = new Set();
addToolProvider(async (settings) => {
  if (!(settings.mcp_servers || []).some((x) => x.enabled)) return null;
  await invoke('mcp_ensure').catch(() => null);
  const list = await invoke('mcp_tools').catch(() => []);
  if (!list.length) return null;
  const byName = new Map(list.map((m) => [m.spec.function.name, m]));
  return {
    tools: list.map((m) => m.spec),
    run: async (name, args, msg, repaint) => {
      const m = byName.get(name);
      const step = { label: t('mcp.step', { s: m.serverName, t: m.tool }) };
      msg.steps = msg.steps || [];
      msg.steps.push(step);
      repaint();
      const key = `${m.server}/${m.tool}`;
      if (!allowed.has(key)) {
        const ok = await confirmBox({ title: t('mcp.ask'), text: t('mcp.askText', { s: m.serverName, t: m.tool }), list: [JSON.stringify(args).slice(0, 600)], ok: t('mcp.allow'), cancel: t('agent.no') });
        if (!ok) {
          step.failed = true;
          repaint();
          return 'The user did not allow this tool. Do not call it again; answer without it.';
        }
        allowed.add(key);
      }
      try {
        const r = await invoke('mcp_call', { server: m.server, tool: m.tool, args });
        if (r.isError) step.failed = true;
        repaint();
        return r.text || '(empty)';
      } catch (e) {
        step.failed = true;
        repaint();
        return `The tool failed (${String(e).slice(0, 300)}).`;
      }
    },
  };
});

onChatShown(async (tools) => {
  const s = await invoke('get_settings');
  const icon = '<path d="M4 20l9-9M14.5 3.5l1 2.5 2.5 1-2.5 1-1 2.5-1-2.5-2.5-1 2.5-1zM19 11l.6 1.4 1.4.6-1.4.6-.6 1.4-.6-1.4-1.4-.6 1.4-.6z"/>';
  const b = h('button', { class: `icon-btn${s.agent_mode ? ' on' : ''}`, id: 'btn-agent', title: t('agent.toggle'), 'aria-label': t('agent.toggle'), 'aria-pressed': String(s.agent_mode) }, svg(icon));
  b.onclick = async () => {
    const now = await invoke('set_settings', { patch: { agent_mode: !b.classList.contains('on') } });
    b.classList.toggle('on', now.agent_mode);
    b.setAttribute('aria-pressed', String(now.agent_mode));
    toast(now.agent_mode ? t('agent.on') : t('agent.off'));
  };
  tools.append(b);
});

addMessageAction((m) => {
  if (!m.journal || !m.changed) return null;
  const b = h('button', { class: 'msg-act undo', title: t('agent.undo'), 'aria-label': t('agent.undo'), text: t('agent.undo') });
  b.onclick = async () => {
    const ok = await confirmBox({ title: t('agent.undo'), text: t('agent.undoAsk', { n: m.changed }), ok: t('agent.undo'), cancel: t('agent.no') });
    if (!ok) return;
    try {
      const r = await invoke('agent_undo', { journal: m.journal });
      m.changed = 0;
      toast(r.failed.length ? t('agent.undoPart', { n: r.undone, f: r.failed.length }) : t('agent.undone', { n: r.undone, b: r.inRecycleBin }));
      b.remove();
    } catch (e) {
      toast(errText(e), true);
    }
  };
  return b;
});

listen('tasks-done', (d) => {
  toast(t('tasks.done', { t: d.title || '' }));
  refreshList();
});
