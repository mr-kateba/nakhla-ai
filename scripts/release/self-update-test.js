// The in-app update for real, on a clean Windows (build server only): the app with an older version
// number is installed, opened, finds the new version, "Update now" is clicked; then the new version
// must be installed and open, with the settings and chats kept.
//   node scripts/release/self-update-test.js <older installer.exe> <new version> <url of latest.json>
const { execFileSync, spawn } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
if (process.env.GITHUB_ACTIONS !== 'true') { console.error('Build server only.'); process.exit(1); }
const { chromium } = require('playwright-core');

const [from, version, url] = process.argv.slice(2);
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const exe = path.join(process.env.LOCALAPPDATA, 'Nakhla AI', 'nakhla-ai.exe');
const data = path.join(process.env.LOCALAPPDATA, 'com.blazma.ai');
const ps = (c) => execFileSync('powershell', ['-NoProfile', '-Command', c], { encoding: 'utf8' }).trim();
const installed = () => ps("(Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Nakhla AI').DisplayVersion");
const pids = () => ps("(Get-Process nakhla-ai -ErrorAction SilentlyContinue).Id -join ','");
let bad = 0;
const check = (ok, what) => { console.log(ok ? 'ok  ' : 'FAIL', what); if (!ok) bad++; };

(async () => {
  execFileSync(from, ['/S']);
  const before = installed();
  check(before !== version && fs.existsSync(exe), `installed ${before}`);
  // The build server's user is elevated, where WebView2 may ignore debugging arguments from the
  // environment; then the app is started with a normal user's rights, as people run it.
  const env = { NAKHLA_AI_UPDATE_URL: url, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=9351', WEBVIEW2_USER_DATA_FOLDER: path.join(process.env.RUNNER_TEMP, 'wv') };
  let why = '';
  const connect = async (secs) => {
    for (let k = 0; k < secs; k++) {
      await wait(1000);
      const b = await chromium.connectOverCDP('http://127.0.0.1:9351').catch((e) => { why = e.message.split('\n').slice(0, 6).join(' | '); return null; });
      if (b) return b;
    }
    console.log('cdp:', why);
    console.log('http:', await fetch('http://127.0.0.1:9351/json/version').then((r) => r.text(), (e) => String(e.cause || e)));
    console.log('listening:', ps("Get-NetTCPConnection -State Listen | ? LocalPort -gt 9000 | % { \"$($_.LocalAddress):$($_.LocalPort) $((Get-Process -Id $_.OwningProcess).Name)\" }"));
    console.log('args:', ps("(Get-CimInstance Win32_Process -Filter \"Name='msedgewebview2.exe'\" | ? { $_.CommandLine -notmatch '--type=' }).CommandLine").match(/--[a-z-]*(debug|port)[^ ]*/g));
    return null;
  };
  spawn(exe, [], { detached: true, stdio: 'ignore', env: { ...process.env, ...env } }).unref();
  let browser = await connect(40);
  if (!browser) {
    console.log('note: no debugging port with elevated rights, starting as a normal user');
    ps('Stop-Process -Name nakhla-ai -Force -ErrorAction SilentlyContinue');
    await wait(2000);
    const cmd = path.join(process.env.RUNNER_TEMP, 'start-app.cmd');
    fs.writeFileSync(cmd, ['@echo off', ...Object.entries(env).map(([k, v]) => `set "${k}=${v}"`), `start "" "${exe}"`, ''].join('\r\n'));
    execFileSync('runas', ['/trustlevel:0x20000', cmd], { stdio: 'inherit' });
    browser = await connect(60);
  }
  if (!browser) throw new Error('the app did not open');
  const page = browser.contexts()[0].pages()[0];
  await page.waitForFunction(() => window.nakhla && window.nakhla.ready, null, { timeout: 60000 });
  await page.evaluate(() => window.nakhla.skipSetup());
  await page.evaluate(() => window.nakhla.invoke('chat_save', { chat: { id: 'aaaaaaaa-0001', title: 'keep', messages: [{ role: 'user', content: 'x' }] } }));
  await page.waitForSelector('#upd .btn-p', { timeout: 60000 }); // shown by itself, no click needed
  check((await page.textContent('#upd')).includes(version), `the app shows ${version} by itself`);
  const old = pids();
  await page.click('#upd .btn-p');
  let ok = false;
  for (let i = 0; i < 90 && !ok; i++) { await wait(2000); ok = installed() === version && pids() !== '' && pids() !== old; }
  check(installed() === version, `installed version is ${installed()}`);
  check(pids() !== '' && pids() !== old, 'the app opened again by itself');
  check(ps(`(Get-Item '${exe}').VersionInfo.ProductVersion`).startsWith(version), 'the program file is the new one');
  check(fs.existsSync(path.join(data, 'chats', 'aaaaaaaa-0001.json')) && JSON.parse(fs.readFileSync(path.join(data, 'settings.json'), 'utf8')).onboarded === true, 'chats and settings kept');
  process.exit(bad ? 1 : 0);
})().catch((e) => { console.error('FAIL', e.message); process.exit(1); });
