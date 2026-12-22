// First-run import from a COPY of an Electron data folder (the owner's real folder is only read to
// make the copy: settings.json and chats/; the GB-sized models are replaced by tiny stand-ins).
const fs = require('fs');
const path = require('path');

module.exports = async ({ page, shot, check, ui, ev, wait, log }) => {
  const s = await ui.call('get_settings');
  const sum = await ui.call('migrate_status');
  log('migration summary', JSON.stringify(sum.summary));
  check(sum.done, 'migration ran on first start');
  check(sum.summary.chats >= 1, `chats imported (${sum.summary.chats})`);
  check(sum.summary.model_ids.includes('qwen3.5-0.8b'), 'model found in place in the old HF cache');
  check(s.model_dirs.some((d) => /electron-copy/.test(d)), 'old models folder scanned in place');
  check(!JSON.stringify(s).includes('apiKey'), 'no old keys carried over');
  const chats = await ui.call('chats_list');
  check(chats.length === sum.summary.chats, 'imported chats are listed');
  // Onboarding opens with the imported choices preselected.
  check((await ui.step()) === 'lang', 'onboarding still opens once');
  await page.click('#ob-next');
  await page.click('#ob-next');
  await page.waitForSelector('#ob-models .choice', { timeout: 60000 });
  await shot(`migrate-${s.lang}-3-model`);
  await ev(() => window.nakhla.ob.toStart());
  await page.waitForSelector('.tour');
  await page.click('#ob-next');
  await page.waitForSelector('.chat');
  await wait(800);
  await shot(`migrate-${s.lang}-5-chats`);
  if (chats[0]) {
    await ev((id) => document.querySelector('.ci') && document.querySelector('.ci').click(), chats[0].id);
    await wait(1200);
    const n = await ev(() => document.querySelectorAll('.msg').length);
    check(n > 0, `an imported chat opens (${n} messages)`);
    await shot(`migrate-${s.lang}-6-old-chat`);
  }
};

module.exports.before = async (ctx) => {
  const real = path.join(process.env.APPDATA, 'Blazma AI');
  const fallback = path.join(process.env.APPDATA, 'Nakhla AI');
  const src = fs.existsSync(path.join(real, 'settings.json')) ? real : fallback;
  const copy = 'D:/Tests/nakhla-ai/electron-copy';
  fs.rmSync(copy, { recursive: true, force: true });
  fs.mkdirSync(path.join(copy, 'chats'), { recursive: true });
  fs.copyFileSync(path.join(src, 'settings.json'), path.join(copy, 'settings.json'));
  for (const f of fs.readdirSync(path.join(src, 'chats'))) fs.copyFileSync(path.join(src, 'chats', f), path.join(copy, 'chats', f));
  const snap = path.join(copy, 'models/models--unsloth--Qwen3.5-0.8B-GGUF/snapshots/test');
  fs.mkdirSync(snap, { recursive: true });
  fs.writeFileSync(path.join(snap, 'Qwen3.5-0.8B-Q4_K_M.gguf'), 'GGUF stand-in');
  fs.writeFileSync(path.join(snap, 'mmproj-BF16.gguf'), 'stand-in');
  ctx.env.NAKHLA_AI_MIGRATE_FROM = copy;
  ctx.env.NAKHLA_AI_NO_MIGRATE = null;
  ctx.env.NAKHLA_AI_NO_AUTOSTART = '1';
};
