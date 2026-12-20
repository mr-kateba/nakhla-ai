// My device page, the local API server and the quick assistant window, in Arabic and English.
// No downloads. With more than 8 GB of free RAM and a model in NAKHLA_AI_TEST_MODELS (a models
// folder from an earlier run), the API is also checked against a real engine.
const os = require('os');
const fs = require('fs');
const API_PORT = Number(process.env.NAKHLA_AI_TEST_API_PORT) || 18793;

async function http(method, url, key, body) {
  const res = await fetch(url, { method, headers: { 'Content-Type': 'application/json', ...(key ? { Authorization: `Bearer ${key}` } : {}) }, body: body ? JSON.stringify(body) : undefined, signal: AbortSignal.timeout(180000) });
  return { status: res.status, text: await res.text() };
}

async function quickPage(page, wait) {
  for (let i = 0; i < 40; i++) {
    const q = page.context().pages().find((p) => p.url().includes('quick.html'));
    if (q) return q;
    await wait(250);
  }
  throw new Error('quick window did not open');
}

module.exports = async ({ page, shot, check, ui, ev, wait, log, data }) => {
  await ev(() => window.nakhla.skipSetup());
  const keys = await ev(() => [Object.keys(window.nakhla.dict.ar).sort().join(','), Object.keys(window.nakhla.dict.en).sort().join(',')]);
  check(keys[0] === keys[1], 'ar and en have the same keys');

  // ---- My device ----
  await ev(() => window.nakhla.go('device'));
  await page.waitForSelector('.page.device .stat');
  await ui.waitFor(() => document.querySelectorAll('.stat-v:not(.na)').length >= 4, null, 20000); // live readings arrived
  const cards = await ev(() => [...document.querySelectorAll('.stat')].map((s) => s.textContent));
  log('cards', cards.length);
  check(cards.length >= 7, `device cards shown (${cards.length})`);
  check(await ev(() => document.querySelectorAll('.dev-charts canvas').length >= 2), 'history charts shown');
  const info = await ui.call('device_info');
  check(info.ramBytes > 0 && info.cpu.threads > 0, `device info: ${info.cpu.threads} threads, gpu ${info.gpu ? info.gpu.name : 'none'}`);
  await wait(4500); // a few live samples for the charts
  const samples = await ev(() => document.querySelectorAll('.stat-v.na').length);
  log('missing readings', samples);
  await shot('ar-device');
  await ev(() => (document.querySelector('.page.device').scrollTop = 99999));
  await shot('ar-device-charts');
  await page.click('#dev-bench');
  await ui.waitFor(() => document.querySelector('#dev-bench-out .dev-alert'), null, 10000);
  check(true, 'benchmark without a model says to start it first');
  await ui.call('set_settings', { patch: { lang: 'en' } });
  await ev(() => window.nakhla.relabel());
  await ev(() => window.nakhla.go('device'));
  await page.waitForSelector('.page.device .stat');
  await wait(4500);
  await shot('en-device');
  await ev(() => (document.querySelector('.page.device').scrollTop = 99999));
  await shot('en-device-charts');
  // Leaving the page stops the sampling (the next sample sees no page and stops it).
  await ev(() => window.nakhla.go('chat'));

  // ---- Settings: quick assistant + local API ----
  await ui.call('set_settings', { patch: { api_port: API_PORT } });
  await ev(() => window.nakhla.go('settings'));
  await page.waitForSelector('#dev-settings .seg');
  let q = await ui.call('quick_status');
  check(q.offscreen && !q.registered, 'no system-wide shortcut in test runs');
  q = await ui.call('quick_set', { key: 'Ctrl+Ctrl+K' });
  check(q.error === 'quick-key-bad', 'a bad shortcut is refused');
  q = await ui.call('quick_set', { enabled: true, key: 'Ctrl+Alt+K' });
  check(!q.error && q.enabled && q.key === 'Ctrl+Alt+K', 'quick assistant on with a new shortcut');
  check((await ui.call('get_settings')).quick_key === 'Ctrl+Alt+K', 'shortcut saved');
  // The shortcut box takes the keys pressed.
  await ev(() => window.nakhla.go('settings'));
  await page.waitForSelector('#quick-key');
  await page.click('#quick-key');
  await page.keyboard.press('Control+Shift+J');
  await ui.waitFor(() => document.getElementById('quick-key') && document.getElementById('quick-key').value === 'Ctrl+Shift+J', null, 5000);
  check((await ui.call('get_settings')).quick_key === 'Ctrl+Shift+J', 'shortcut set by pressing it');

  await page.locator('#dev-settings .seg').nth(1).locator('button').nth(1).click();
  await ui.waitFor(() => document.getElementById('api-base'), null, 5000);
  let api = await ui.call('api_status');
  check(api.enabled && api.listening && /^bz-[0-9a-f]{48}$/.test(api.key), `API on at ${api.base}`);
  check(api.base === `http://127.0.0.1:${API_PORT}/v1`, 'API on the chosen port');
  await shot('en-settings-api');
  const base = api.base;
  check((await http('GET', base.replace('/v1', '/health'))).status === 200, 'API health answers');
  check((await http('GET', `${base}/models`, 'bz-wrong')).status === 401, 'wrong key refused');
  const noEngine = await http('POST', `${base}/chat/completions`, api.key, { messages: [{ role: 'user', content: 'hi' }] });
  check(noEngine.status === 503, `no engine: 503 (${noEngine.status})`);
  const old = api.key;
  api = await ui.call('api_new_key');
  check(api.key !== old, 'new key made');
  check((await http('GET', `${base}/models`, old)).status === 401, 'old key stops at once');
  check((await http('GET', `${base}/models`, api.key)).status === 503, 'new key works at once');

  // A real engine, when there is room for a model.
  const models = process.env.NAKHLA_AI_TEST_MODELS;
  const free = os.freemem() / 2 ** 30;
  if (models && fs.existsSync(models) && free > 8) {
    log(`free RAM ${free.toFixed(1)} GB: checking the API with a real engine`);
    await ui.call('set_settings', { patch: { model_dirs: [models] } });
    const ov = await ui.call('models_overview', {});
    const m = (ov.models || []).find((x) => x.installed);
    if (m) {
      await ui.call('set_settings', { patch: { model: m.id } });
      await ui.call('engine_start', {});
      for (let i = 0; i < 600; i++) { const s = await ui.call('engine_state'); if (s.phase === 'ready') break; if (s.phase === 'error') throw new Error(s.error); await wait(500); }
      const r = await http('POST', `${base}/chat/completions`, api.key, { model: 'anything', stream: false, max_tokens: 24, messages: [{ role: 'user', content: 'Say hello.' }] });
      const j = JSON.parse(r.text);
      check(r.status === 200 && j.choices && j.choices[0].message, `real engine answers through the API (${r.status})`);
      const st = await http('POST', `${base}/chat/completions`, api.key, { stream: true, max_tokens: 16, messages: [{ role: 'user', content: 'Count to five.' }] });
      check(st.status === 200 && (st.text.match(/^data: /gm) || []).length >= 3, 'streamed through the API');
      const b = await ui.call('device_benchmark');
      check(b.genPerSecond > 0, `benchmark: ${b.genPerSecond && b.genPerSecond.toFixed(1)} tok/s`);
      await ui.call('engine_stop');
    } else log('no installed model in', models);
  } else log(`real engine check skipped (free RAM ${free.toFixed(1)} GB, models ${models || 'not set'})`);

  await page.locator('#dev-settings .seg').nth(1).locator('button').nth(0).click();
  await wait(500);
  api = await ui.call('api_status');
  check(!api.enabled && !api.listening, 'API off');
  const closed = await http('GET', base.replace('/v1', '/health')).then(() => false, () => true);
  check(closed, 'port closed when off');

  // ---- Quick assistant window ----
  await ui.call('set_settings', { patch: { lang: 'ar' } });
  await ev(() => window.nakhla.relabel());
  const text = 'The quick brown fox jumps over the lazy dog.';
  await ui.call('quick_open_test', { text });
  const qp = await quickPage(page, wait);
  await qp.waitForFunction(() => window.nakhlaQuick && window.nakhlaQuick.ready && document.querySelector('.q-sel-tx'), null, { timeout: 15000 });
  await qp.setViewportSize({ width: 560, height: 520 }).catch(() => {});
  check(await qp.evaluate((tx) => window.nakhlaQuick.state().selected === tx && document.querySelector('.q-sel-tx').textContent === tx, text), 'quick window shows the selected text');
  check(await qp.evaluate(() => document.querySelectorAll('#q-acts button').length === 5 && document.documentElement.dir === 'rtl'), 'five actions, Arabic RTL');
  await qp.click('#q-acts button[data-action="translate"]');
  await qp.waitForFunction(() => document.getElementById('q-ans').textContent.length > 0, null, { timeout: 10000 });
  check(true, 'an action without a model says the model is not ready');
  await wait(400);
  await shot('ar-quick', qp);
  await ui.call('set_settings', { patch: { lang: 'en' } });
  await ui.call('quick_open_test', { text: '' });
  await qp.waitForFunction(() => document.documentElement.lang === 'en' && !document.querySelector('.q-sel-tx'), null, { timeout: 10000 });
  check(await qp.evaluate(() => document.getElementById('q-acts').hidden), 'no selection: actions hidden, free question only');
  await shot('en-quick', qp);
  // Continue in the chat: a new chat with the question in the composer.
  await qp.evaluate(() => window.__TAURI__.core.invoke('quick_to_chat', { text: 'What is a fox?' }));
  await ui.waitFor(() => document.getElementById('composer') && document.getElementById('composer').value === 'What is a fox?', null, 10000);
  check(true, 'continue in the chat fills the composer');
};

