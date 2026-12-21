// Does the update check of Nakhla AI 1.2.0 (electron-updater, same settings as src/main/updates.js)
// accept the new release? Reports itself as 1.2.0, reads latest.yml from UPDATE_URL, downloads the
// installer (sha512 checked by electron-updater) and checks the ed25519 signature with the public
// key built into 1.2.0. Nothing is installed. Exit code 0 = accepted.
//   UPDATE_URL=http://127.0.0.1:8123 npx electron scripts/release/updater-check
//   UPDATE_URL=github                npx electron scripts/release/updater-check   (the public release)
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { app, net } = require('electron');

app.setPath('userData', fs.mkdtempSync(path.join(os.tmpdir(), 'nakhla-updater-check-')));
app.disableHardwareAcceleration();

const URL_ = process.env.UPDATE_URL || 'github';
const cfg = URL_ === 'github'
  ? 'provider: github\nowner: mr-kateba\nrepo: blazma-ai\nupdaterCacheDirName: nakhla-updater-check\n'
  : `provider: generic\nurl: ${URL_}\nupdaterCacheDirName: nakhla-updater-check\n`;

async function run() {
  const { autoUpdater: u } = require('electron-updater');
  const file = path.join(app.getPath('userData'), 'app-update.yml');
  fs.writeFileSync(file, cfg);
  u.forceDevUpdateConfig = true;
  u.updateConfigPath = file;
  u.autoDownload = false;
  u.autoInstallOnAppQuit = false;
  const check = await u.checkForUpdates();
  if (!check || !check.isUpdateAvailable) throw new Error(`no update offered to ${app.getVersion()}`);
  const { version } = check.updateInfo;
  const exe = ((await u.downloadUpdate()) || []).find((f) => /\.exe$/i.test(f));
  if (!exe) throw new Error('no installer downloaded');
  const name = encodeURIComponent(path.basename(check.updateInfo.path || exe));
  const base = URL_ === 'github' ? `https://github.com/mr-kateba/blazma-ai/releases/download/v${version}` : URL_;
  const res = await net.fetch(`${base}/${name}.sig`);
  if (!res.ok) throw new Error(`signature HTTP ${res.status}`);
  const src = fs.readFileSync(path.join(__dirname, '..', '..', '..', 'src', 'main', 'updates.js'), 'utf8');
  const key = src.match(/-----BEGIN PUBLIC KEY-----[\s\S]+?-----END PUBLIC KEY-----/)[0];
  const ok = require('node:crypto').verify(null, fs.readFileSync(exe), key, Buffer.from((await res.text()).trim(), 'base64'));
  if (!ok) throw new Error('bad signature');
  console.log(`ok: ${app.getVersion()} -> ${version}, ${fs.statSync(exe).size} bytes, sha512 and signature accepted`);
}

app.whenReady().then(run).then(() => app.exit(0), (e) => {
  console.error('FAIL', e && e.message);
  app.exit(1);
});
