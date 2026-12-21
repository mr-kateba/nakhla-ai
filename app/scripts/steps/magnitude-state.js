// Onboarding with Magnitude over a `state` folder the import from 1.x left behind (2.0.0 / 2.0.1):
// the app sets it aside and the engine starts. Then an engine that stops at once: a readable reason,
// a retry button, no endless "preparing" bar. Needs Magnitude's program in the test data already.
const fs = require('node:fs');
const path = require('node:path');
const { until, wait } = require('../lib.js');

module.exports = async ({ page, shot, check, ui, ev, log, data }) => {
  const dir = path.join(data || process.env.NAKHLA_AI_DATA || process.env.NAKHLA_AI_TEST_DATA, 'engines', 'magnitude');
  const home = path.join(dir, 'home', '.magnitude');
  if (!fs.existsSync(path.join(dir, 'cli', 'current'))) return log('note: Magnitude is not in the test data, step skipped');
  await ui.call('engine_stop');
  fs.rmSync(home, { recursive: true, force: true });
  fs.mkdirSync(path.join(home, 'state'), { recursive: true });
  fs.writeFileSync(path.join(home, 'state', 'models.json'), '{}');
  await ui.call('engine_start', { engine: 'magnitude', model: '' });
  const s = await until(ui, (x) => x.phase === 'ready' || x.phase === 'error', 300);
  check(s === undefined || s.phase === 'ready', `Magnitude starts over an imported state folder ${s && s.error ? s.error : ''}`);
  check(fs.existsSync(path.join(home, 'state-imported', 'models.json')) && fs.existsSync(path.join(home, 'state', 'application.lock')), 'the old folder was set aside, Magnitude made its own');
  await ui.call('engine_stop');

  // A folder with a lock file the app must not touch: Magnitude really refuses, on the setup page.
  fs.rmSync(path.join(home, 'state'), { recursive: true, force: true });
  fs.mkdirSync(path.join(home, 'state'));
  fs.writeFileSync(path.join(home, 'state', 'application.lock'), '');
  await page.click('#ob-next');
  await wait(400);
  await ev(() => window.nakhla.ob.pickEngine('magnitude'));
  await wait(600);
  await page.click('#ob-next');
  await page.waitForSelector('#ob-engretry', { timeout: 90000 });
  await wait(3000);
  const seen = await ev(() => ({ err: document.querySelector('#ob-engline .err').textContent, bar: Boolean(document.querySelector('#ob-models .bar')) }));
  log('error text:', JSON.stringify(seen.err));
  check(/توقف المحرك|engine stopped/.test(seen.err) && /ownership/.test(seen.err) && !/nakhla-host/.test(seen.err), 'the setup page says what happened, with the engine\'s own reason');
  check(!seen.bar, 'no "preparing" bar beside the error');
  await shot('magnitude-ar-error');

  // The cause gone: "try again" works.
  fs.rmSync(path.join(home, 'state'), { recursive: true, force: true });
  await page.click('#ob-engretry');
  await ui.waitFor(() => window.nakhla.invoke('engine_state').then((x) => x.phase === 'ready'), null, 180000);
  check(true, 'try again starts the engine');
  await page.waitForSelector('#ob-models .choice', { timeout: 120000 }).then(() => check(true, 'its models are listed'), () => check(false, 'its models are listed'));
  await shot('magnitude-ar-models');
  await ui.call('engine_stop');
};
