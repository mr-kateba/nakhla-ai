// VS Code page, real: VSCodium's web server build is downloaded from GitHub (kept between runs),
// started on 127.0.0.1 with a token, and shown in a second webview over the page. Checks the
// workbench loads with the projects folder, VS Code's webview host files come from the app's own
// server (not vscode-cdn.net) and Continue's panel draws, outside links are refused, the editor hides on other pages, a code
// block from a chat opens as a project, restart, and Continue (the AI extension) is installed from
// Open VSX and pointed at the app's local API. No model is loaded.
// Run: NAKHLA_AI_CDP_PORT=9302 NAKHLA_AI_TEST_DATA=D:/Tests/nakhla-ai/studio node scripts/drive.js <out> studio
const fs = require('fs');
const path = require('path');
const { wait } = require('../lib.js');

// The editor's own page (a second target in the same WebView2 browser).
async function editorPage(page, timeout = 60000) {
  const t0 = Date.now();
  while (Date.now() - t0 < timeout) {
    const p = page.context().pages().find((x) => /^http:\/\/127\.0\.0\.1:\d+\//.test(x.url()));
    if (p) return p;
    await wait(500);
  }
  return null;
}

const step = async ({ page, shot, check, ui, ev, log, data }) => {
  const projects = path.join(data, 'projects');
  await ev(() => window.nakhla.skipSetup());
  await ui.call('set_settings', { patch: { lang: 'ar', api_enabled: false, api_key: '' } });
  await ev(() => window.nakhla.relabel());

  // ---- install (first run) ----
  let st = await ui.call('vscode_status');
  log('status', JSON.stringify(st));
  check(!st.reused, 'the Electron app\'s copy is not used (test: empty old folder)');
  await ev(() => window.nakhla.go('studio'));
  if (!st.installed) {
    await page.waitForSelector('#code-install');
    await page.waitForFunction(() => /\d/.test(document.getElementById('code-size').textContent), null, { timeout: 30000 }).catch(() => {});
    check(/\d+/.test(await ev(() => document.getElementById('code-size').textContent)), 'install card shows the download size and version');
    await shot('studio-ar-1-install');
    await page.click('#code-install');
    await page.waitForSelector('#code-prog:not([hidden])');
    await wait(1500);
    await shot('studio-ar-2-downloading');
    await ui.waitFor(() => Boolean(document.getElementById('code-host')), null, 15 * 60000);
    st = await ui.call('vscode_status');
  }
  check(st.installed && /^\d+\.\d+/.test(st.version || ''), `VSCodium installed (${st.version})`);

  // ---- the editor in the window ----
  const vs = await editorPage(page, 120000);
  check(Boolean(vs), 'the editor webview opened');
  if (!vs) return;
  await vs.waitForSelector('.monaco-workbench', { timeout: 120000 });
  check(true, 'VS Code workbench loaded');
  check(/[?&]folder=/.test(vs.url()) && decodeURIComponent(vs.url().replace(/\+/g, ' ')).includes('projects'), 'the projects folder is opened');
  st = await ui.call('vscode_status');
  check(st.running && st.shown, 'server running, editor shown');
  check(fs.existsSync(projects), 'projects folder created');
  const machine = JSON.parse(fs.readFileSync(path.join(data, 'vscode', 'data', 'data', 'Machine', 'settings.json'), 'utf8'));
  check(machine['workbench.colorTheme'] === 'Dark Modern' && machine['workbench.colorCustomizations']['activityBar.activeBorder'] === '#f5c518', 'editor colors follow the app (ink and yellow)');
  check(!/tkn=/.test(fs.readFileSync(path.join(data, 'vscode', 'connection-token'), 'utf8')) && fs.readFileSync(path.join(data, 'vscode', 'connection-token'), 'utf8').length === 48, 'connection token kept in a file');
  // The box the editor sits in matches the page's box.
  const box = await ev(() => window.nakhlaStudio.bounds());
  const vp = await vs.evaluate(() => ({ w: innerWidth, h: innerHeight }));
  check(Math.abs(vp.w - box.width) <= 2 && Math.abs(vp.h - box.height) <= 2, `editor fills its box (${vp.w}×${vp.h} vs ${Math.round(box.width)}×${Math.round(box.height)})`);
  await wait(3000);
  await shot('studio-ar-3-toolbar');
  await shot('studio-ar-4-editor', vs);

  // VS Code's webview host files come from the app's own server (Markdown preview, Continue's chat
  // use them), not Microsoft's CDN.
  const endpoint = await vs.evaluate(() => JSON.parse(document.getElementById('vscode-workbench-web-configuration').getAttribute('data-settings')).webviewEndpoint || '');
  check(/^http:\/\/\{\{uuid\}\}\.localhost:\d+\/pre\/$/.test(endpoint), `webviews from the app's host server (${endpoint})`);
  const host = `${endpoint.replace('{{uuid}}', '0abcdef')}index.html?id=test`;
  await vs.evaluate((u) => { const f = document.createElement('iframe'); f.id = 'nakhla-pre-test'; f.src = u; f.style.display = 'none'; document.body.append(f); }, host);
  let html = '';
  for (let i = 0; i < 20 && !html; i++) {
    await wait(500);
    const fr = vs.frames().find((f) => f.url().startsWith('http://0abcdef.localhost:'));
    if (fr) html = await fr.evaluate(() => document.documentElement.outerHTML).catch(() => '');
  }
  check(/Content-Security-Policy/.test(html), 'webview host page served from the installed editor (offline)');

  // Outside addresses do not open inside the editor.
  const before = vs.url();
  await vs.evaluate(() => { location.href = 'https://example.com/'; }).catch(() => {});
  await wait(1500);
  check(vs.url().startsWith('http://127.0.0.1:') && vs.url().split('?')[0] === before.split('?')[0], 'outside link refused in the editor');

  // ---- other pages: the editor steps aside ----
  await ev(() => window.nakhla.go('chat'));
  await wait(800);
  st = await ui.call('vscode_status');
  check(!st.shown && st.running, 'editor hidden on the chat page (server kept)');
  check(st.visible === false, 'editor webview is hidden (WebView2 IsVisible)');

  // ---- a code block from a chat opens as a project ----
  const id = 'studio-code-test';
  await ui.call('chat_save', { chat: { id, title: 'كود بايثون', messages: [{ role: 'user', content: 'اكتب برنامج' }, { role: 'assistant', content: 'هذا البرنامج:\n\n```python\nprint("السلام عليكم")\n```\n' }] } });
  await ev(() => window.nakhla.refreshChats());
  await page.click(`.ci[data-id="${id}"]`);
  await page.waitForSelector('.msg.assistant .msg-act.code-open', { timeout: 10000 });
  check(true, '"open in VS Code" under a reply with code');
  await page.click('.msg.assistant .msg-act.code-open');
  await ui.waitFor(() => window.nakhla.page() === 'studio' && window.nakhlaStudio.state().shown, null, 60000);
  await wait(2500);
  const fromChat = path.join(projects, 'من المحادثة');
  const made = fs.existsSync(fromChat) ? fs.readdirSync(fromChat) : [];
  check(made.length >= 1 && fs.readFileSync(path.join(fromChat, made[made.length - 1], 'main.py'), 'utf8').includes('السلام عليكم'), 'code saved as main.py in its own project folder');
  check(decodeURIComponent(vs.url().replace(/\+/g, ' ')).includes('من المحادثة'), 'the editor opened that folder');
  check((await ui.call('vscode_status')).visible === true, 'editor visible again');
  const bar = await ev(() => document.getElementById('code-folder').textContent);
  check(bar.includes('من المحادثة'), 'toolbar shows the open folder');

  // ---- restart ----
  await page.click('#code-restart');
  await ui.waitFor(() => window.nakhlaStudio.state().shown, null, 120000);
  const vs2 = await editorPage(page, 60000);
  await vs2.waitForSelector('.monaco-workbench', { timeout: 120000 });
  check((await ui.call('vscode_status')).running, 'restart: a new server, workbench loaded again');

  // ---- AI: Continue from Open VSX, pointed at the local API ----
  await page.click('#code-ai');
  await page.waitForSelector('#code-ask-ok');
  check(!(await ui.call('vscode_status')).shown, 'the editor steps aside while asking');
  await shot('studio-ar-5-ai-confirm');
  await page.click('#code-ask-ok');
  await ui.waitFor(() => /اسأل|Ask/.test(document.getElementById('code-ai')?.textContent || '') || document.querySelector('.code-note.error'), null, 15 * 60000);
  const err = await ev(() => document.querySelector('.code-note.error')?.textContent || '');
  check(!err, `Continue installed ${err}`);
  const s = await ui.call('get_settings');
  check(s.api_enabled && /^bz-[0-9a-f]{48}$/.test(s.api_key), 'local API turned on with a fixed key');
  const cfgFile = path.join(data, 'vscode', 'continue', 'config.yaml');
  const cfg = fs.existsSync(cfgFile) ? fs.readFileSync(cfgFile, 'utf8') : '';
  check(cfg.includes(`apiBase: "http://127.0.0.1:${s.api_port}/v1"`) && cfg.includes(`apiKey: "${s.api_key}"`) && cfg.includes('rules:'), 'Continue config points at the local API (answers in Arabic)');
  check(Boolean(await ev(() => document.getElementById('code-complete'))), 'code completion switch shown once connected');
  await ui.waitFor(() => window.nakhlaStudio.state().shown, null, 60000);
  const vs3 = await editorPage(page, 60000);
  await vs3.waitForSelector('.monaco-workbench', { timeout: 120000 }).catch(() => {});
  await wait(4000);
  await shot('studio-ar-6-connected');
  await shot('studio-ar-7-editor-connected', vs3);
  // Continue's chat panel draws (its webview loads its script from vscode-resource.vscode-cdn.net).
  const cerr = [];
  const cdn = [];
  // (vscode-resource.vscode-cdn.net addresses never leave: the webview's service worker answers them)
  vs3.on('request', (r) => { const h = new URL(r.url()).hostname; if (h.endsWith('.vscode-cdn.net') && !h.includes('.vscode-resource.')) cdn.push(r.url()); });
  vs3.on('console', (m) => { if (m.type() === 'error' || m.type() === 'warning') cerr.push(m.text().slice(0, 200)); });
  vs3.on('requestfailed', (r) => cerr.push(`requestfailed ${r.url().slice(0, 140)} ${r.failure() && r.failure().errorText}`));
  await ui.call('vscode_ask_ai');
  let panel = null;
  for (let i = 0; i < 40 && !(panel && panel.kids > 0); i++) {
    await wait(1000);
    for (const f of vs3.frames()) {
      if (!/vscode-cdn.net|.localhost:/.test(f.url())) continue;
      const r = await f.evaluate(() => { const root = document.getElementById('root'); return root ? { kids: root.childElementCount, text: (document.body.innerText || '').slice(0, 80) } : null; }).catch(() => null);
      if (r) panel = { ...r, url: f.url().slice(0, 120) };
    }
  }
  if (!(panel && panel.kids > 0)) {
    log('console:', cerr.slice(0, 30).join('\n  '));
    log('frames:', vs3.frames().map((f) => f.url().slice(0, 140)).join('\n  '));
    for (const f of vs3.frames()) {
      if (!/vscode-cdn.net|.localhost:/.test(f.url())) continue;
      const d = await f.evaluate(async () => {
        const srcs = [...document.querySelectorAll('script[src],link[href]')].map((e) => e.src || e.href);
        const res = [];
        for (const u of srcs.slice(0, 4)) res.push(await fetch(u).then((r) => `${r.status} ${u.slice(0, 120)}`, (e) => `ERR ${e} ${u.slice(0, 120)}`));
        return { sw: Boolean(navigator.serviceWorker && navigator.serviceWorker.controller), res, html: document.documentElement.outerHTML.slice(0, 300) };
      }).catch((e) => String(e));
      log('frame', f.url().slice(-60), JSON.stringify(d));
    }
  }
  check(Boolean(panel && panel.kids > 0), `Continue's chat panel draws (${panel ? `${panel.kids} parts: ${panel.text.replace(/\s+/g, ' ').slice(0, 40)}… at ${new URL(panel.url).host}` : 'no panel'})`);
  check(cdn.length === 0, `nothing fetched from Microsoft's CDN (${cdn.length}${cdn[0] ? `: ${cdn[0].slice(0, 100)}` : ''})`);
  await shot('studio-ar-7b-continue-panel', vs3);
  // Completion's confirmation (the model itself is not downloaded in this run).
  await page.click('#code-complete');
  await page.waitForSelector('#code-ask-ok');
  await shot('studio-ar-8-complete-confirm');
  await page.click('#code-ask-no');
  check((await ui.call('vscode_status')).codeComplete === false, 'completion stays off when declined');

  // ---- English ----
  await ui.call('set_settings', { patch: { lang: 'en' } });
  await ev(() => window.nakhla.relabel());
  await ev(() => window.nakhla.go('studio'));
  await ui.waitFor(() => window.nakhlaStudio.state().shown, null, 60000);
  await wait(1500);
  check(await ev(() => document.documentElement.dir === 'ltr' && document.getElementById('code-projects').textContent === 'My projects'), 'English toolbar');
  await shot('studio-en-1-toolbar');
  await shot('studio-en-2-editor', await editorPage(page));
  await ev(() => window.nakhla.go('chat'));
  await ui.call('set_settings', { patch: { lang: 'ar' } });
  await ev(() => window.nakhla.relabel());
};

step.before = (ctx) => {
  // Never the user's Documents or the Electron app's copy: projects and the old folder are test folders.
  ctx.env.NAKHLA_AI_PROJECTS = path.join(ctx.data, 'projects');
  ctx.env.NAKHLA_AI_OLD_DATA = path.join(ctx.data, 'old-empty');
  fs.mkdirSync(ctx.env.NAKHLA_AI_OLD_DATA, { recursive: true });
  fs.rmSync(path.join(ctx.data, 'projects'), { recursive: true, force: true });
  // Continue and its config are installed again each run (the editor itself is kept).
  fs.rmSync(path.join(ctx.data, 'vscode', 'continue'), { recursive: true, force: true });
  fs.rmSync(path.join(ctx.data, 'vscode', 'extensions'), { recursive: true, force: true });
  fs.rmSync(path.join(ctx.data, 'vscode', 'studio.json'), { force: true });
};

module.exports = step;
