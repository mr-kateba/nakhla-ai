// Real Magnitude run: the signed CLI downloaded and verified, the server started hidden inside
// its job object, the smallest model that fits pulled with progress, a streamed reply.
const { until, ramOk, ask, wait } = require('../lib.js');

module.exports = async ({ page, shot, check, ui, ev, log }) => {
  await ev(() => window.nakhla.skipSetup());
  await ui.call('set_settings', { patch: { engine: 'magnitude', model: '' } });
  if (!(await ramOk(log, check))) return;
  await ui.call('engine_start', { engine: 'magnitude', model: '' });
  await until(ui, (s) => s.engine === 'magnitude' && s.phase === 'ready', 900);
  check(true, 'Magnitude downloaded, signature-checked and running');
  let list;
  for (let i = 0; i < 120; i++) {
    list = await ui.call('models_overview', { engine: 'magnitude' });
    if (!list.initializing && list.models && list.models.length) break;
    await wait(3000);
  }
  log('magnitude models:', list.models.map((m) => `${m.id} ${(m.size / 1e9).toFixed(1)}GB ${m.fit}${m.installed ? ' (here)' : ''}`).join(' | '));
  const pick = list.models.find((m) => m.installed) || list.models.filter((m) => m.fit === 'gpu' && m.size > 0).sort((a, b) => a.size - b.size)[0];
  check(Boolean(pick), `a model to use: ${pick && pick.id}`);
  if (!pick.installed) {
    await ui.call('magnitude_pull', { id: pick.id });
    let shotTaken = false;
    for (let i = 0; i < 1800; i++) {
      const l = await ui.call('models_overview', { engine: 'magnitude' });
      const m = l.models.find((x) => x.id === pick.id);
      if (m && m.installed && m.state === 'Installed') break;
      if (m && m.progress && !shotTaken && m.progress.done > 0) { await ev(() => window.nakhla.go('models')); await shot('magnitude-ar-pulling'); shotTaken = true; log('pull progress', JSON.stringify(m.progress)); }
      await wait(2000);
    }
  }
  await ui.call('set_settings', { patch: { model: pick.id } });
  await ui.call('engine_start', { engine: 'magnitude', model: pick.id });
  await until(ui, (s) => s.phase === 'ready' && s.connection && s.connection.model === pick.id, 900);
  await ev(() => window.nakhla.go('chat'));
  await ask(page, check, 'Write one short sentence about the desert.', { timeout: 600000 });
  await shot('magnitude-en-reply');
  await ui.call('engine_stop');
};
