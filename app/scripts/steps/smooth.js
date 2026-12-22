// The Engines and Models pages never hold up the window, and what they say is true:
// while each slow command runs, a quick one (get_settings) must still answer at once.
// Magnitude parts need its program in the test data (NAKHLA_AI_TEST_DATA=D:/Tests/nakhla-ai/magdata).
const fs = require('node:fs');
const path = require('node:path');
const { until } = require('../lib.js');

// A stand-in for Ollama that can be closed, as a user would close the program.
let ollama;
module.exports = async ({ page, shot, check, ui, ev, log, data, wait }) => {
  await ev(() => window.nakhla.skipSetup());
  // Runs `cmd`; meanwhile the longest wait for a quick command.
  const timed = (cmd, args) => ev(async ([c, a]) => {
    const inv = window.nakhla.invoke;
    const t0 = performance.now();
    let done = false;
    const slow = inv(c, a).then((r) => r, (e) => ({ failed: String(e) })).then((r) => { done = true; return r; });
    let worst = 0;
    do {
      const q = performance.now();
      await inv('get_settings');
      worst = Math.max(worst, performance.now() - q);
      await new Promise((r) => setTimeout(r, 20));
    } while (!done);
    const result = await slow;
    return { total: Math.round(performance.now() - t0), worst: Math.round(worst), result };
  }, [cmd, args || {}]);
  const smooth = async (cmd, args, label = cmd) => {
    const r = await timed(cmd, args);
    log(`${label}: ${r.total} ms, window held up ${r.worst} ms`);
    check(r.worst < 250, `${label} does not hold up the window (${r.worst} ms)`);
    return r.result;
  };
  const engine = (id) => page.textContent(`[data-eng="${id}"] .acts`);
  const status = () => page.textContent('#eng-status');
  await ui.call('set_settings', { patch: { lang: 'ar', engine: 'llamacpp', model: 'gemma-4-12b' } });
  await ev(() => window.nakhla.relabel());

  // Chosen in the settings, but not on this computer: the page must not call it running.
  await ev(() => window.nakhla.go('engines'));
  if (!fs.existsSync(path.join(data, 'engines', 'llamacpp', 'current.json'))) {
    const a = await engine('llamacpp');
    check(/تنزيل وتشغيل/.test(a) && /غير منزّل/.test(await page.textContent('[data-eng="llamacpp"]')) && !/يعمل/.test(a), `an engine that is not here says so: ${a}`);
    await shot('smooth-ar-engines-none');
  }
  await ev(() => window.nakhla.go('models'));
  const m = await page.textContent('#row-gemma-4-12b');
  check(/غير منزّل/.test(m) && !/يعمل الآن|على جهازك/.test(m), 'a chosen model that is not here says so');
  await shot('smooth-ar-models-none');

  // A slow page that answers late must not replace the page opened after it.
  await ev(() => { window.nakhla.go('engines'); window.nakhla.go('models'); return window.nakhla.go('settings'); });
  await wait(2500);
  check(await ev(() => Boolean(document.querySelector('.page.settings')) && !document.querySelector('.page.engines, .page.models')), 'the last page asked for stays');

  // Ollama closed while in use: "ready" must end.
  await ui.call('set_settings', { patch: { engine: 'ollama', model: 'fake' } });
  await ui.call('engine_start', { engine: 'ollama', model: 'fake' });
  await until(ui, (x) => x.phase === 'ready', 10);
  await ev(() => window.nakhla.go('engines'));
  check(/يعمل الآن/.test(await engine('ollama')), 'a running program is shown running');
  ollama.closeAllConnections(); ollama.close();
  for (let i = 0; i < 40 && (await ui.call('engine_state')).phase === 'ready'; i++) await wait(500);
  await wait(800);
  check(!/يعمل الآن/.test(await engine('ollama')) && !/جاهز/.test(await status()), 'closed by the user: no longer "running"');
  await ui.call('engine_stop');

  await smooth('hardware', { refresh: true });
  await smooth('engines_overview');
  for (const e of ['llamacpp', 'ollama', 'lmstudio']) await smooth('models_overview', { engine: e }, `models ${e}`);

  const dir = path.join(data || process.env.NAKHLA_AI_TEST_DATA, 'engines', 'magnitude');
  if (!fs.existsSync(path.join(dir, 'cli', 'current'))) return log('note: Magnitude is not in the test data, its part is skipped');
  await ui.call('set_settings', { patch: { engine: 'magnitude', model: '' } });
  await smooth('engine_start', { engine: 'magnitude', model: '' }, 'start magnitude');
  await until(ui, (x) => x.phase === 'idle' || x.phase === 'ready', 300);
  await ev(() => window.nakhla.go('engines'));
  await wait(500);
  check(/يعمل، بلا موديل/.test(await engine('magnitude')) && !/جاهز/.test(await status()), `running without a model is not "ready": ${await status()}`);
  await shot('smooth-ar-engines');
  await ev(() => window.nakhla.go('models'));
  await wait(1500);
  let r = await smooth('models_overview', { engine: 'magnitude' }, 'models magnitude');
  log('preparing', JSON.stringify(r.preparing), 'models', r.models.length);
  if (r.preparing) {
    check(await ev(() => Boolean(document.querySelector('.page.models .prog'))), 'an empty list explains itself while the card is measured');
    await shot('smooth-ar-models-preparing');
    for (let i = 0; i < 100 && (r.preparing || !r.models.length); i++) { await wait(4000); r = await ui.call('models_overview', { engine: 'magnitude' }); }
    log('measured:', JSON.stringify(r.preparing), 'models', r.models.length);
    await wait(3000);
  }
  await shot('smooth-ar-models');
  check(r.models.every((x) => x.id && x.name), 'every model has a name');
  const small = r.models.filter((x) => !x.installed && x.size).sort((a, b) => a.size - b.size)[0];
  if (small) {
    log('raw', JSON.stringify(small));
    const id = `#acts-${small.id.replace(/[^a-zA-Z0-9_-]/g, '_')}`;
    check(/تنزيل/.test(await page.textContent(id)), "Magnitude's models have a download button");
    await page.click(`${id} button`);
    await page.waitForSelector(`#row-${small.id.replace(/[^a-zA-Z0-9_-]/g, '_')} .prog`, { timeout: 30000 }).then(() => check(true, 'its download shows progress'), () => check(false, 'its download shows progress'));
    await shot('smooth-ar-models-pull');
    await ui.call('magnitude_cancel', { id: small.id });
  } else check(false, 'Magnitude lists models to download');
  await smooth('engine_stop', {}, 'stop');
};
module.exports.before = async (ctx) => {
  ollama = require('node:http').createServer((q, res) => { res.setHeader('content-type', 'application/json'); res.end(JSON.stringify({ data: [{ id: 'fake' }] })); });
  await new Promise((ok) => ollama.listen(0, '127.0.0.1', ok));
  ctx.env.NAKHLA_AI_OLLAMA_URL = `http://127.0.0.1:${ollama.address().port}`;
};
