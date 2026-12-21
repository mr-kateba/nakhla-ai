// "الأدوات" page: agent mode (and the one folder it may use), MCP servers, scheduled tasks.
import { invoke, h, svg, ICON, toast } from './api.js';
import { t, errText } from './i18n.js';

const newId = () => `${Date.now().toString(16)}-${Math.random().toString(16).slice(2, 10)}`;
const DAYS = [0, 1, 2, 3, 4, 5, 6];
let mcpState = {};

function seg(options, value, onpick) {
  const box = h('div', { class: 'seg' });
  for (const [v, label] of options) box.append(h('button', { class: v === value ? 'on' : '', text: label, onclick: () => onpick(v) }));
  return box;
}

const setting = (label, note, control) => h('div', { class: 'set' }, h('div', {}, h('div', { class: 'lbl', text: label }), note ? h('div', { class: 'note', text: note }) : null), h('div', {}, control));

// "npx -y @x/server "C:\My Files"" → ["npx", "-y", "@x/server", "C:\My Files"]
export function splitCommand(line) {
  const out = [];
  const re = /"([^"]*)"|(\S+)/g;
  let m;
  while ((m = re.exec(String(line || '')))) out.push(m[1] ?? m[2]);
  return out;
}

export async function showTools(main) {
  const s = await invoke('get_settings');
  const page = h('div', { class: 'page tools' });
  const again = () => showTools(main);
  const save = async (patch) => {
    await invoke('set_settings', { patch });
    again();
  };
  page.append(h('div', { class: 'ph' }, h('h1', { text: t('tools.title') }), h('p', { text: t('tools.sub') })));

  // Agent mode
  page.append(h('div', { class: 'sec' }, h('h2', { text: t('agent.title') })));
  page.append(setting(t('agent.mode'), t('agent.mode.note'), seg([[false, t('settings.off')], [true, t('settings.on')]], s.agent_mode, (v) => save({ agent_mode: v }))));
  const folderText = h('div', { class: 'nm', dir: s.agent_folder ? 'ltr' : null, id: 'agent-folder', text: s.agent_folder || t('agent.folder.any') });
  page.append(setting(t('agent.folder'), t('agent.folder.note'), h('div', { class: 'row-acts' }, folderText,
    h('button', { class: 'btn btn-g btn-sm', text: t('agent.folder.pick'), onclick: async () => {
      const f = await invoke('pick_folder');
      if (f) save({ agent_folder: f });
    } }),
    s.agent_folder ? h('button', { class: 'btn-ghost', text: t('agent.folder.clear'), onclick: () => save({ agent_folder: '' }) }) : null)));

  // MCP servers
  page.append(h('div', { class: 'sec' }, h('h2', { text: t('mcp.title') }), h('button', { class: 'btn btn-g btn-sm', id: 'mcp-check', text: t('mcp.check'), onclick: async (e) => {
    e.target.disabled = true;
    try {
      for (const x of await invoke('mcp_ensure')) mcpState[x.id] = x;
    } catch (err) {
      toast(errText(err), true);
    }
    again();
  } })));
  page.append(h('p', { class: 'note', text: t('mcp.note') }));
  const servers = s.mcp_servers || [];
  if (!servers.length) page.append(h('p', { class: 'empty', text: t('mcp.none') }));
  page.append(h('div', { class: 'rows' }, servers.map((x) => {
    const st = mcpState[x.id];
    const status = !x.enabled ? t('mcp.off') : !st ? t('mcp.unknown') : st.ready ? t('mcp.ready', { n: st.tools.length }) : `${t('mcp.failed')}: ${errText(st.error)}`;
    return h('div', { class: 'mrow' },
      h('div', {}, h('div', { class: 'nm', dir: 'auto', text: x.name }), h('div', { class: 'ds', dir: 'ltr', text: [x.command, ...(x.args || [])].join(' ') }), h('div', { class: 'mt' }, h('span', { class: st && st.ready && x.enabled ? 'ok' : st && !st.ready ? 'err' : '', text: status }))),
      h('div', { class: 'acts' },
        seg([[false, t('settings.off')], [true, t('settings.on')]], Boolean(x.enabled), (v) => save({ mcp_servers: servers.map((y) => (y.id === x.id ? { ...y, enabled: v } : y)) })),
        h('button', { class: 'icon-btn', title: t('chat.remove'), 'aria-label': t('chat.remove'), onclick: async () => {
          await invoke('mcp_stop', { id: x.id });
          save({ mcp_servers: servers.filter((y) => y.id !== x.id) });
        } }, svg(ICON.trash))));
  })));
  const mName = h('input', { type: 'text', id: 'mcp-name', placeholder: t('mcp.name'), 'aria-label': t('mcp.name') });
  const mCmd = h('input', { type: 'text', id: 'mcp-cmd', dir: 'ltr', placeholder: 'npx -y @modelcontextprotocol/server-filesystem D:\\Docs', 'aria-label': t('mcp.command') });
  page.append(h('div', { class: 'add-row' }, mName, mCmd, h('button', { class: 'btn btn-g', id: 'mcp-add', text: t('mcp.add'), onclick: () => {
    const parts = splitCommand(mCmd.value);
    if (!mName.value.trim() || !parts.length) return toast(t('mcp.need'), true);
    save({ mcp_servers: [...servers, { id: newId(), name: mName.value.trim().slice(0, 60), command: parts[0], args: parts.slice(1), enabled: true }] });
  } })));

  // Scheduled tasks
  page.append(h('div', { class: 'sec' }, h('h2', { text: t('tasks.title') })));
  page.append(h('p', { class: 'note', text: t('tasks.note') }));
  const tasks = s.tasks || [];
  const dayName = (d) => t(`day.${d}`);
  if (!tasks.length) page.append(h('p', { class: 'empty', text: t('tasks.none') }));
  page.append(h('div', { class: 'rows' }, tasks.map((x) => h('div', { class: 'mrow' },
    h('div', {}, h('div', { class: 'nm' }, h('span', { dir: 'auto', text: x.title }), h('span', { class: 'tag n', text: x.time }), x.web ? h('span', { class: 'tag', text: t('tasks.web') }) : null),
      h('div', { class: 'ds', text: x.prompt }),
      h('div', { class: 'mt' }, h('span', { text: x.days.length === 7 ? t('tasks.everyday') : x.days.map(dayName).join('، ') }), x.lastRun ? h('span', { class: 'n', text: t('tasks.last', { d: new Date(x.lastRun).toLocaleString(s.lang === 'en' ? 'en' : 'ar-u-nu-latn') }) }) : null)),
    h('div', { class: 'acts' },
      h('button', { class: 'btn btn-g btn-sm', text: t('tasks.run'), onclick: async (e) => {
        e.target.disabled = true;
        try {
          await invoke('tasks_run', { id: x.id });
        } catch (err) {
          toast(errText(err), true);
        }
        again();
      } }),
      seg([[false, t('settings.off')], [true, t('settings.on')]], Boolean(x.enabled), (v) => save({ tasks: tasks.map((y) => (y.id === x.id ? { ...y, enabled: v } : y)) })),
      h('button', { class: 'icon-btn', title: t('chat.remove'), 'aria-label': t('chat.remove'), onclick: () => save({ tasks: tasks.filter((y) => y.id !== x.id) }) }, svg(ICON.trash)))))));
  const tTitle = h('input', { type: 'text', id: 'task-title', placeholder: t('tasks.name'), 'aria-label': t('tasks.name') });
  const tTime = h('input', { type: 'time', id: 'task-time', value: '08:00', 'aria-label': t('tasks.time') });
  const tPrompt = h('textarea', { id: 'task-prompt', rows: '2', placeholder: t('tasks.prompt'), 'aria-label': t('tasks.prompt') });
  const picked = new Set(DAYS);
  const dayBtns = h('div', { class: 'days' }, DAYS.map((d) => {
    const b = h('button', { class: 'day on', text: dayName(d), 'aria-pressed': 'true', onclick: () => {
      if (picked.has(d)) picked.delete(d);
      else picked.add(d);
      b.classList.toggle('on', picked.has(d));
      b.setAttribute('aria-pressed', String(picked.has(d)));
    } });
    return b;
  }));
  let web = false;
  const webBtn = h('button', { class: 'day', text: t('tasks.web'), 'aria-pressed': 'false', onclick: () => {
    web = !web;
    webBtn.classList.toggle('on', web);
    webBtn.setAttribute('aria-pressed', String(web));
  } });
  page.append(h('div', { class: 'add-task' }, h('div', { class: 'add-row' }, tTitle, tTime), tPrompt, h('div', { class: 'add-row' }, dayBtns, webBtn, h('button', { class: 'btn btn-g', id: 'task-add', text: t('tasks.add'), onclick: () => {
    if (!tTitle.value.trim() || !tPrompt.value.trim() || !picked.size) return toast(t('tasks.need'), true);
    save({ tasks: [...tasks, { id: newId(), title: tTitle.value.trim().slice(0, 80), prompt: tPrompt.value.trim().slice(0, 4000), time: tTime.value || '08:00', days: [...picked].sort(), enabled: true, web }] });
  } }))));
  main.replaceChildren(page);
}
