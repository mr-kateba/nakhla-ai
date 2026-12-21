// Agent mode, MCP and scheduled tasks. Part 1 needs no model: file tools on a test folder (plan,
// confirm, run, undo, protected places), the confirmation dialog, an MCP server (scripts/fake-mcp.js)
// added from the Tools page, a task added there. Part 2 (more than 8 GB free RAM and the model of
// NAKHLA_AI_TEST_DATA): the model sorts a folder through the chat, and a task runs into a chat.
const fs = require('fs');
const path = require('path');
const zlib = require('zlib');
const { until, ramOk, wait } = require('../lib.js');

// A real (tiny) PNG of w×h red pixels.
function png(w, h) {
  const crc = (b) => {
    let c = ~0;
    for (const x of b) {
      c ^= x;
      for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
    }
    return ~c >>> 0;
  };
  const chunk = (type, data) => {
    const len = Buffer.alloc(4);
    len.writeUInt32BE(data.length);
    const td = Buffer.concat([Buffer.from(type), data]);
    const c = Buffer.alloc(4);
    c.writeUInt32BE(crc(td));
    return Buffer.concat([len, td, c]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  const rows = Buffer.concat(Array.from({ length: h }, () => Buffer.concat([Buffer.from([0]), Buffer.from(Array.from({ length: w }, () => [220, 40, 40]).flat())])));
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk('IHDR', ihdr), chunk('IDAT', zlib.deflateSync(rows)), chunk('IEND', Buffer.alloc(0))]);
}

function fillWork(work) {
  fs.rmSync(work, { recursive: true, force: true });
  fs.mkdirSync(work, { recursive: true });
  fs.writeFileSync(path.join(work, 'صورة-1.png'), png(40, 30));
  fs.writeFileSync(path.join(work, 'photo-2.png'), png(20, 40));
  fs.writeFileSync(path.join(work, 'ملاحظات.txt'), 'اجتماع الأحد الساعة العاشرة.\n');
  fs.writeFileSync(path.join(work, 'report.md'), '# Report\nAll good.\n');
  fs.writeFileSync(path.join(work, 'copy-a.bin'), Buffer.alloc(4096, 7));
  fs.writeFileSync(path.join(work, 'copy-b.bin'), Buffer.alloc(4096, 7));
}

const step = async ({ page, shot, check, ui, ev, log, data, root }) => {
  const keys = await ev(() => [Object.keys(window.nakhla.dict.ar).sort().join(','), Object.keys(window.nakhla.dict.en).sort().join(',')]);
  check(keys[0] === keys[1], 'ar and en have the same keys');
  // Outside the data folder: the agent never touches the app's own data.
  const work = `${data}-work`;
  fillWork(work);
  await ev(() => window.nakhla.skipSetup());
  await ui.call('set_settings', { patch: { agent_folder: work, agent_mode: true, lang: 'ar', mcp_servers: [], tasks: [] } });
  const fail = (p) => p.then(() => 'ok', (e) => String(e));

  // Reading, and the places it may not see.
  const list = await ui.call('agent_read', { name: 'list_folder', args: { path: work } });
  check(list.total === 6 && list.files_by_type.images === 2, `list_folder sees the folder (${list.total} items)`);
  check((await fail(ui.call('agent_read', { name: 'read_file', args: { path: 'C:\\Windows\\win.ini' } }))).includes('agent-denied'), 'Windows is protected');
  check((await fail(ui.call('agent_read', { name: 'list_folder', args: { path: data } }))).includes('agent-denied'), 'nothing outside the allowed folder');
  const txt = await ui.call('agent_read', { name: 'read_file', args: { path: path.join(work, 'ملاحظات.txt') } });
  check(/العاشرة/.test(txt.text), 'read_file reads Arabic text');
  const dup = await ui.call('agent_read', { name: 'find_duplicates', args: { folder: work } });
  check(dup.groups === 1 && dup.wasted_bytes === 4096, 'find_duplicates finds the copy');
  const app = await ui.call('agent_read', { name: 'open_app', args: { name: 'الحاسبة' } });
  check(app.opened === true, 'open_app finds Calculator (not opened in test runs)');

  // A change through the page: the dialog, then run, then undo.
  await ev(() => window.nakhla.go('chat'));
  const pending = ev((w) => import('./js/agent.js').then((m) => { window.__msg = { steps: [] }; return m.runAgentTool('organize_folder', { folder: w }, window.__msg, () => {}); }), work);
  await page.waitForSelector('#dlg-ok', { timeout: 15000 });
  const lines = await ev(() => document.querySelectorAll('.dlg-list li').length);
  check(lines >= 6, `the dialog lists the changes (${lines} lines)`);
  // "صورة-1.png" reads as typed: the Arabic name left of its extension, not "png.1-صورة".
  const order = await ev(() => {
    const li = [...document.querySelectorAll('.dlg-list li')].find((x) => x.textContent.includes('png') && /صورة/.test(x.textContent));
    const node = li && li.querySelector('bdi').firstChild;
    if (!node) return null;
    const at = (i) => { const r = document.createRange(); r.setStart(node, i); r.setEnd(node, i + 1); return r.getBoundingClientRect().x; };
    const s = node.textContent;
    return { name: at(s.indexOf('صورة')), ext: at(s.indexOf('png')) };
  });
  check(order && order.name < order.ext, `Arabic file names keep their order (${JSON.stringify(order)})`);
  await shot('agent-ar-confirm');
  await page.click('#dlg-ok');
  const res = JSON.parse(await pending);
  check(res.files_moved === 6 && fs.existsSync(path.join(work, 'صور', 'صورة-1.png')), 'organize_folder sorted the folder after approval');
  const journal = await ev(() => window.__msg.journal);
  const undo = await ui.call('agent_undo', { journal });
  check(undo.undone >= 6 && fs.existsSync(path.join(work, 'صورة-1.png')) && !fs.existsSync(path.join(work, 'صور')), 'undo put everything back');
  // Refused: nothing changes.
  const refused = ev((w) => import('./js/agent.js').then((m) => m.runAgentTool('delete', { paths: [w + '\\report.md'] }, { steps: [] }, () => {})), work);
  await page.waitForSelector('#dlg-cancel', { timeout: 15000 });
  check(await ev(() => document.querySelector('#dlg-ok').classList.contains('btn-danger')), 'deleting asks with a danger button');
  await page.click('#dlg-cancel');
  check(/refused/.test(await refused) && fs.existsSync(path.join(work, 'report.md')), 'a refused change does nothing');
  // Pictures to PDF.
  const plan = await ui.call('agent_plan', { name: 'images_to_pdf', args: { images: [path.join(work, 'صورة-1.png'), path.join(work, 'photo-2.png')], output: path.join(work, 'album.pdf') } });
  await ui.call('agent_run', { planId: plan.planId, journal: 'harness-pdf' });
  const pdf = fs.existsSync(path.join(work, 'album.pdf')) ? fs.readFileSync(path.join(work, 'album.pdf')).toString('latin1') : '';
  check(pdf.startsWith('%PDF') && /\/Count 2/.test(pdf), 'images_to_pdf made a 2-page PDF');

  // Tools page: an MCP server and a task, added from the page.
  await ev(() => window.nakhla.go('tools'));
  await page.fill('#mcp-name', 'Echo');
  await page.fill('#mcp-cmd', `node ${path.join(root, 'scripts', 'fake-mcp.js')}`);
  await page.click('#mcp-add');
  await wait(400);
  await page.click('#mcp-check');
  await ui.waitFor(() => /1/.test(document.querySelector('.page.tools .mrow .ok')?.textContent || ''), null, 30000).catch(() => {});
  const tools = await ui.call('mcp_tools');
  check(tools.length === 1 && tools[0].spec.function.name === 'mcp_0_echo', 'the MCP server runs and gives its tool');
  const echo = tools.length ? await ui.call('mcp_call', { server: tools[0].server, tool: 'echo', args: { text: 'نخلة' } }) : {};
  check(echo.text === 'echo: نخلة', 'an MCP call answers');
  await page.fill('#task-title', 'ملخص الصباح');
  await page.fill('#task-prompt', 'اكتب جملة واحدة عن النخلة.');
  await page.click('#task-add');
  await wait(400);
  const s = await ui.call('get_settings');
  check(s.tasks.length === 1 && s.tasks[0].days.length === 7 && s.tasks[0].time === '08:00', 'a task is added from the page');
  await shot('tools-ar');
  await ui.call('set_settings', { patch: { lang: 'en' } });
  await ev(() => window.nakhla.relabel());
  await ev(() => window.nakhla.go('tools'));
  await page.click('#mcp-check');
  await wait(1500);
  await shot('tools-en');
  await ev(() => window.nakhla.go('chat'));
  const pendingEn = ev((w) => import('./js/agent.js').then((m) => m.runAgentTool('write_text_file', { path: w + '\\todo.txt', content: 'milk' }, { steps: [] }, () => {})), work);
  await page.waitForSelector('#dlg-ok', { timeout: 15000 });
  await shot('agent-en-confirm');
  await page.click('#dlg-cancel');
  await pendingEn;
  await ui.call('set_settings', { patch: { lang: 'ar' } });
  await ev(() => window.nakhla.relabel());

  // Part 2: the model.
  if (!fs.existsSync(path.join(data, 'models')) || process.env.NO_MODEL) return log('part 2 skipped (no models folder)');
  if (!(await ramOk(log, check))) return;
  fillWork(work);
  await ui.call('set_settings', { patch: { engine: 'llamacpp', model: 'qwen3.5-0.8b', mcp_servers: [] } });
  await ui.call('engine_start', {});
  await until(ui, (x) => x.phase === 'ready', 600);
  await ev(() => window.nakhla.go('chat'));
  // Record what the page asks the engine for (tools offered each round).
  await ev(() => {
    const core = window.__TAURI__.core;
    window.__sends = [];
    if (!core.__rec) {
      const inv = core.invoke.bind(core);
      core.invoke = (c, a) => { if (c === 'chat_send') window.__sends.push({ tools: (a.tools || []).length, system: (a.system || '').length, msgs: a.messages.length }); return inv(c, a); };
      core.__rec = true;
    }
  });
  await page.fill('#composer', `رتّب الملفات في المجلد ${work} حسب النوع.`);
  await page.click('#send');
  let asked = false;
  const t0 = Date.now();
  for (;;) {
    if (await page.$('#dlg-ok')) {
      if (!asked) await shot('agent-ar-chat-confirm');
      asked = true;
      await page.click('#dlg-ok');
    }
    const st = await ev(() => ({ streaming: window.nakhla.chat().streaming }));
    if (!st.streaming && Date.now() - t0 > 3000) break;
    if (Date.now() - t0 > 300000) throw new Error('no reply in time');
    await wait(300);
  }
  const last = await ev(() => { const c = window.nakhla.chat().chat; return c.messages[c.messages.length - 1]; });
  log('steps:', JSON.stringify((last.steps || []).map((x) => x.label)), 'reply:', String(last.content).slice(0, 300).replace(/\n/g, ' / '));
  const sends = await ev(() => window.__sends);
  log('requests:', JSON.stringify(sends));
  check(sends.length >= 1 && sends[0].tools > 0, `the file tools are offered to the model (${sends[0] && sends[0].tools})`);
  check(!last.error, `chat with tools has no error ${last.error || ''}`);
  check((last.steps || []).length >= 1, `the model used the file tools (${(last.steps || []).length} steps, dialog ${asked ? 'shown' : 'not shown'})`);
  await shot('agent-ar-chat');
  const task = (await ui.call('get_settings')).tasks[0];
  const tr = await ui.call('tasks_run', { id: task.id });
  const chat = await ui.call('chat_get', { id: tr.chatId });
  check(chat.folder === 'المهام' && chat.messages[1].content.length > 0, `the task answered into a chat in المهام (${chat.messages[1].content.slice(0, 60)})`);
  check((await ui.call('get_settings')).tasks[0].lastRun > 0, 'the task remembers it ran');
  await ui.call('engine_stop');
};

step.before = (ctx) => {
  ctx.env.NAKHLA_AI_TEST_TRASH = path.join(ctx.data, 'trash');
  fs.mkdirSync(ctx.env.NAKHLA_AI_TEST_TRASH, { recursive: true });
};
module.exports = step;
