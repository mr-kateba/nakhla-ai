// Drives the real Nakhla AI window (debug build) over WebView2 CDP, off-screen.
// Usage: node scripts/drive.js <out-dir> <step> [step...]      (needs: cargo build in src-tauri)
// The window sits at -6000,-6000 with no taskbar button; test data lives in its own folder on D:.
// Env: NAKHLA_AI_TEST_DATA (default D:/Tests/nakhla-ai/<first step>), KEEP=1 keeps engines/models.
const { chromium } = require('playwright-core');
const { spawn } = require('child_process');
const fs = require('fs');
const path = require('path');
const out = path.resolve(process.argv[2] || 'D:/Tests/nakhla-ai/shots');
const steps = process.argv.slice(3);
const root = path.resolve(__dirname, '..');
const exe = process.env.NAKHLA_AI_EXE || path.join(process.env.CARGO_TARGET_DIR || path.join(root, 'src-tauri/target'), 'debug/nakhla-ai.exe');
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
// Each copy of the repo (worktree) drives its own test app on its own port (NAKHLA_AI_CDP_PORT).
const PORT = Number(process.env.NAKHLA_AI_CDP_PORT) || 9341;

(async () => {
  const data = path.resolve(process.env.NAKHLA_AI_TEST_DATA || `D:/Tests/nakhla-ai/${steps[0] || 'run'}`);
  fs.mkdirSync(data, { recursive: true });
  // Every run starts as a first run; downloaded engines and models are kept between runs.
  for (const d of ["knowledge"]) fs.rmSync(path.join(data, d), { recursive: true, force: true });
  for (const f of ['settings.json', 'migration.json']) fs.rmSync(path.join(data, f), { force: true });
  for (const d of ['chats', 'imported']) fs.rmSync(path.join(data, d), { recursive: true, force: true });
  const ctx = { data, root, wait, env: {} };
  const mods = steps.map((s) => require(`./steps/${s}.js`));
  for (const m of mods) if (m.before) await m.before(ctx);
  const env = {
    ...process.env, NAKHLA_AI_OFFSCREEN: '1', NAKHLA_AI_DATA: data, NAKHLA_AI_NO_MIGRATE: '1', ...ctx.env,
    WEBVIEW2_USER_DATA_FOLDER: path.join(data, 'webview'), WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: [`--remote-debugging-port=${PORT}`, ...(ctx.browserArgs || [])].join(' '),
  };
  for (const k of Object.keys(env)) if (env[k] == null) delete env[k];
  // Another test app (another copy of the repo) on the same port would be driven instead of ours.
  const busy = await new Promise((r) => { const s = require('net').connect(PORT, '127.0.0.1'); s.on('connect', () => { s.destroy(); r(true); }); s.on('error', () => r(false)); });
  if (busy) { console.log(`port ${PORT} is in use by another program; set NAKHLA_AI_CDP_PORT`); process.exit(1); }
  const proc = spawn(exe, [], { env, stdio: 'ignore', windowsHide: true });
  let browser;
  for (let i = 0; i < 60 && !browser; i++) { await wait(500); try { browser = await chromium.connectOverCDP(`http://127.0.0.1:${PORT}`); } catch {} }
  if (!browser) { console.log('no cdp'); spawn('taskkill', ['/F', '/T', '/PID', String(proc.pid)], { windowsHide: true }); process.exit(1); }
  const page = browser.contexts()[0].pages()[0];
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
  await page.setViewportSize({ width: 1280, height: 820 }).catch(() => {});
  fs.mkdirSync(out, { recursive: true });
  const shot = async (name, p = page) => { await wait(600); await p.screenshot({ path: `${out}/${name}.png` }); console.log('shot', name); };
  const log = (...a) => console.log(...a);
  const check = (ok, what) => { console.log(ok ? 'ok  ' : 'FAIL', what); if (!ok) errors.push('check failed: ' + what); };
  const ev = (fn, arg) => page.evaluate(fn, arg);
  const ui = {
    ready: () => page.waitForFunction(() => window.nakhla && window.nakhla.ready, null, { timeout: 30000 }),
    call: (cmd, args) => page.evaluate(([c, a]) => window.nakhla.invoke(c, a), [cmd, args || {}]),
    step: () => page.evaluate(() => window.nakhla.onboarding().step),
    click: (sel) => page.click(sel),
    waitFor: (fn, arg, timeout = 60000) => page.waitForFunction(fn, arg, { timeout, polling: 500 }),
  };
  await ui.ready();
  for (let i = 0; i < steps.length; i++) {
    const s = steps[i];
    try { await mods[i]({ ...ctx, page, shot, log, check, ui, ev }); } catch (e) { console.log('STEP FAIL', s, e.message); errors.push('step ' + s + ': ' + e.message); await shot('fail-' + s).catch(() => {}); }
  }
  console.log('errors', JSON.stringify(errors));
  await browser.close().catch(() => {});
  spawn('taskkill', ['/F', '/T', '/PID', String(proc.pid)], { windowsHide: true });
  await wait(1500);
  process.exit(errors.length ? 1 : 0);
})();
