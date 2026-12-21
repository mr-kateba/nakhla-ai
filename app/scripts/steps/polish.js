// Polish features without a model: light theme (ar/en shots of the main pages), speculative
// decoding + idle unload settings, the five later settings through backup/restore, learning
// memory (llm_complete / chat_send stubbed in the page), "my device in the chat", the device
// report file, and "عقل جهازك" on a test folder (names list, library folders, find_files from the
// list, idle pass event, off again).
const fs = require('fs');
const path = require('path');
const os = require('os');

module.exports = async ({ page, shot, check, ui, ev, wait, data }) => {
  await ui.call('set_settings', { patch: { lang: 'ar', theme: 'dark', mode: 'simple', agent_mode: false, agent_folder: '', kb_in_chat: false, web_search: false, mcp_servers: [] } });
  await ev(() => window.nakhla.skipSetup());
  const set = (patch) => ui.call('set_settings', { patch });
  const theme = () => ev(() => document.documentElement.dataset.theme);
  const scrollTo = (sel) => ev((s) => document.querySelector(s).scrollIntoView({ block: 'start' }), sel);

  // ---- light theme ----
  check((await theme()) === 'dark', 'dark theme by default');
  await ev(() => window.nakhla.go('settings'));
  await page.waitForSelector('#set-theme');
  await page.click('#set-theme .seg button:nth-child(2)');
  await wait(500);
  check((await theme()) === 'light' && (await ui.call('get_settings')).theme === 'light', 'light theme picked in Settings and saved');
  const bg = await ev(() => getComputedStyle(document.body).backgroundColor);
  check(bg === 'rgb(243, 243, 240)', `light background (${bg})`);
  await shot('ar-light-settings');
  for (const p of ['chat', 'models', 'engines', 'library', 'tools', 'device']) {
    await ev((x) => window.nakhla.go(x), p);
    await wait(p === 'device' ? 1500 : 500);
    await shot(`ar-light-${p}`);
  }
  await ev(() => window.nakhla.go('chat'));
  await page.click('#btn-memory');
  await page.waitForSelector('#mem-panel');
  await shot('ar-light-memory-panel');
  await ev(() => document.body.dispatchEvent(new MouseEvent('mousedown', { bubbles: true })));
  // "system" follows Windows (whatever it is now).
  await set({ theme: 'system' });
  await ev(() => window.nakhla.relabel());
  await wait(400);
  const sysTheme = require('child_process').execSync('reg query "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize" /v AppsUseLightTheme', { encoding: 'utf8' }).includes('0x1') ? 'light' : 'dark';
  check((await theme()) === sysTheme, `"like Windows" follows the Windows app colour (${sysTheme})`);
  await set({ theme: 'light', lang: 'en' });
  await ev(() => window.nakhla.relabel());
  for (const p of ['chat', 'settings', 'device']) {
    await ev((x) => window.nakhla.go(x), p);
    await wait(p === 'device' ? 1500 : 500);
    await shot(`en-light-${p}`);
  }
  await set({ theme: 'dark', lang: 'ar' });
  await ev(() => window.nakhla.relabel());
  check((await theme()) === 'dark', 'back to dark');

  // ---- speculative decoding + idle unload (advanced mode) ----
  await set({ mode: 'advanced' });
  await ev(() => window.nakhla.relabel());
  await ev(() => window.nakhla.go('settings'));
  await page.waitForSelector('#set-spec');
  await page.click('#set-spec .seg button:nth-child(2)');
  await wait(600);
  check((await ui.call('get_settings')).speculative === 'ngram', 'faster writing (ngram) saved');
  await page.selectOption('#set-idle', '15');
  await wait(600);
  check((await ui.call('get_settings')).idle_unload_min === 15, 'idle unload 15 min saved');
  check(await ev(() => document.getElementById('set-idle').value === '15' && document.querySelector('#set-spec .seg button.on').textContent === 'من النص المكتوب'), 'settings show the chosen values');
  await scrollTo('#set-spec');
  await shot('ar-settings-performance');
  await set({ mode: 'simple' });
  await ev(() => window.nakhla.relabel());

  // ---- the five later settings through backup and restore ----
  const five = { memory_auto: false, share_device_info: true, quick_screen_key: 'Ctrl+Alt+P', brain_folders: ['D:\\Tests\\nakhla-ai\\polish'], auto_update_check: false };
  await set(five);
  const bk = path.join(data, 'backup-five.json');
  fs.rmSync(bk, { force: true });
  await ui.call('chats_backup', { path: bk });
  const saved = JSON.parse(fs.readFileSync(bk, 'utf8')).settings;
  check(saved.memoryAuto === false && saved.shareDeviceInfo === true && saved.quickScreenKey === 'Ctrl+Alt+P' && saved.brainFolders.length === 1 && saved.autoUpdateCheck === false, 'backup carries memoryAuto, shareDeviceInfo, quickScreenKey, brainFolders, autoUpdateCheck');
  await set({ memory_auto: true, share_device_info: false, quick_screen_key: 'Alt+Shift+Space', brain_folders: [], auto_update_check: true });
  await ui.call('chats_restore', { path: bk });
  const r5 = await ui.call('get_settings');
  check(r5.memory_auto === false && r5.share_device_info === true && r5.quick_screen_key === 'Ctrl+Alt+P' && r5.brain_folders.length === 1 && r5.auto_update_check === false, 'restore brings the five settings back');
  await set({ brain_folders: [], quick_screen_key: 'Alt+Shift+Space', auto_update_check: true });

  // ---- learning memory + device info in the chat (model calls stubbed in the page) ----
  await set({ memory: [], memory_enabled: true, memory_auto: true, share_device_info: true });
  await ev(() => {
    const T = window.__TAURI__;
    window.__stub = { sends: [], learns: 0 };
    window.__nakhlaStub = (cmd, args) => {
      if (cmd === 'engine_state') return Promise.resolve({ phase: 'ready', engine: 'llamacpp', connection: { engine: 'llamacpp', model: 'stub-model', vision: false } });
      if (cmd === 'chat_send') {
        window.__stub.sends.push(args);
        setTimeout(() => T.event.emit('chat-delta', { id: args.id, content: 'أهلاً سالم، سأساعدك في مشروعك.' }), 50);
        setTimeout(() => T.event.emit('chat-done', { id: args.id, stats: { tps: 10, tokens: 8 }, model: 'stub-model', engine: 'llamacpp' }), 150);
        return Promise.resolve(null);
      }
      if (cmd === 'llm_complete') {
        window.__stub.learns += 1;
        return Promise.resolve('```json\n{"facts": ["اسمه سالم ويعمل مهندساً في طرابلس"]}\n```');
      }
      return undefined;
    };
  });
  await ev(() => window.nakhla.go('chat'));
  await page.click('#new-chat');
  await page.fill('#composer', 'مرحبا، اسمي سالم وأعمل مهندساً في طرابلس على مشروع تطبيق');
  await page.click('#send');
  await ui.waitFor(() => document.querySelector('.learned'), null, 15000).catch(() => {});
  const mem = (await ui.call('get_settings')).memory;
  check(mem.length === 1 && mem[0].auto === true && /سالم/.test(mem[0].text), 'a fact learned from the exchange, marked auto');
  check(await ev(() => /حفظتُ في الذاكرة/.test(document.querySelector('.learned')?.textContent || '')), 'the reply shows what was learned');
  const sent = await ev(() => window.__stub.sends[0]);
  check(/This is the user's computer/.test(sent.system), 'device summary in the instructions when "my device in the chat" is on');
  await shot('ar-chat-learned');
  await page.click('.learned-x');
  await wait(500);
  check((await ui.call('get_settings')).memory.length === 0 && !(await ev(() => document.querySelector('.learned'))), '"forget it" removes the fact');
  await set({ memory_auto: false, share_device_info: false });
  await page.fill('#composer', 'أعمل الآن على مشروع جديد بلغة رست للمكتب');
  await page.click('#send');
  await wait(1500);
  check((await ev(() => window.__stub.learns)) === 1 && (await ui.call('get_settings')).memory.length === 0, 'learning off: no call, nothing saved');
  check(!/This is the user's computer/.test(await ev(() => window.__stub.sends[1].system)), 'device summary not sent when off');
  await set({ memory_auto: true });
  await ev(() => window.nakhla.go('settings'));
  await page.waitForSelector('#mem-auto');
  await scrollTo('#mem-auto');
  await shot('ar-settings-memory-auto');

  // ---- device report ----
  const rep = path.join(data, 'device-report.json');
  fs.rmSync(rep, { force: true });
  const rr = await ui.call('device_report', { path: rep });
  const text = fs.readFileSync(rep, 'utf8');
  const j = JSON.parse(text);
  check(rr && rr.saved && j.specs && j.specs.cpu && j.specs.cpu.threads > 0 && j.app.name === 'Nakhla AI' && j.latestReading, 'device report written with specs and a reading');
  const user = os.userInfo().username;
  check(!text.includes(user) && !text.toLowerCase().includes(os.hostname().toLowerCase()) && !text.includes('\\\\Users'), 'report has no user name, computer name or paths');
  await ev(() => window.nakhla.go('device'));
  await page.waitForSelector('#dev-report');
  await wait(1200);
  await shot('ar-device-report-button');

  // ---- "عقل جهازك" on a test folder ----
  // Outside the app's data folder (agent tools refuse that one).
  const docs = path.join(path.dirname(data), `${path.basename(data)}-docs`);
  fs.rmSync(docs, { recursive: true, force: true });
  fs.mkdirSync(path.join(docs, 'فواتير'), { recursive: true });
  fs.writeFileSync(path.join(docs, 'عقد أحمد.txt'), 'عقد إيجار بين سالم وأحمد لمدة سنة.');
  fs.writeFileSync(path.join(docs, 'فواتير', 'كهرباء-نوفمبر.txt'), 'فاتورة الكهرباء لشهر نوفمبر: 85 ديناراً.');
  fs.writeFileSync(path.join(docs, 'notes.md'), '# notes');
  await set({ brain_folders: [docs] });
  let st = await ui.call('brain_enable', { on: true });
  check(st.enabled && st.known === 3, `brain on: 3 files known (${st.known})`);
  const kb = await ui.call('kb_status');
  check(kb.folders.some((f) => f.toLowerCase() === st.folders[0].toLowerCase()), 'the folder became a library folder');
  const found = await ui.call('agent_read', { name: 'find_files', args: { query: 'كهرباء', folder: docs } });
  check(found.found === 1 && /كهرباء-نوفمبر/.test(JSON.stringify(found.items)), 'find_files answers from the names list');
  fs.writeFileSync(path.join(docs, 'جديد.txt'), 'x');
  st = await ui.call('brain_refresh');
  check(st.known === 4, 'read now: the new file is known');
  // The idle pass: Rust says the computer is idle, the page hears it.
  await ev(() => { window.__passes = 0; window.__TAURI__.event.listen('brain-pass', () => (window.__passes += 1)); });
  await ui.call('brain_test_idle', { secs: 120 });
  await ui.waitFor(() => window.__passes > 0, null, 10000).catch(() => {});
  check((await ev(() => window.__passes)) > 0, 'idle pass after a minute without input');
  await ui.call('brain_test_idle', { secs: 0 });
  // The chat offers the brain tools with the folder in the instructions.
  await set({ share_device_info: false, memory_auto: false });
  await ev(() => window.nakhla.go('chat'));
  await page.click('#new-chat');
  await page.fill('#composer', 'كم كانت فاتورة الكهرباء في نوفمبر؟');
  await page.click('#send');
  await wait(1200);
  const s3 = await ev(() => window.__stub.sends[window.__stub.sends.length - 1]);
  const names = (s3.tools || []).map((x) => x.function.name);
  check(names.includes('search_my_files') && names.includes('find_files') && s3.system.includes(`${path.basename(data)}-docs`), `brain tools offered (${names.join(', ')})`);
  await ev(() => window.nakhla.go('settings'));
  await page.waitForSelector('#brain-folders');
  await scrollTo('#brain-sec');
  await wait(400);
  // With the reading model present (a voice step before set the real models folder) it may still be reading, or paused by the test's return from idle.
  check(await ev(() => /يعرف 4 ملفاً|يقرأ… \d+ من 4|توقف لأنك عدت|موديل القراءة/.test(document.getElementById('brain-status').textContent)), 'status line in Settings');
  await shot('ar-settings-brain');
  await set({ lang: 'en' });
  await ev(() => window.nakhla.relabel());
  await ev(() => window.nakhla.go('settings'));
  await page.waitForSelector('#brain-folders');
  await scrollTo('#brain-sec');
  await shot('en-settings-brain');
  await set({ theme: 'light' });
  await ev(() => window.nakhla.relabel());
  await scrollTo('#brain-sec');
  await shot('en-light-settings-brain');
  await set({ theme: 'dark', lang: 'ar' });
  await ev(() => window.nakhla.relabel());
  await ev(() => { window.__nakhlaStub = null; });
  st = await ui.call('brain_enable', { on: false });
  const kb2 = await ui.call('kb_status');
  check(!st.enabled && st.known === 0 && !kb2.folders.length, 'brain off: library folder and names gone');
};

module.exports.before = (ctx) => {
  ctx.env.NAKHLA_AI_BRAIN_TICK_MS = '1000';
  ctx.env.NAKHLA_AI_NO_AUTOSTART = '1';
};
