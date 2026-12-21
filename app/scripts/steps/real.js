// The real path: onboarding → llama.cpp → a small model (downloaded for real) → streamed reply,
// then a crash of the engine and its automatic restart, then a reply in English.
// The model only runs when more than 8 GB of RAM is free.
const os = require('os');
const MODEL = process.env.NAKHLA_AI_TEST_MODEL || 'qwen3.5-0.8b';

async function until(ui, pred, secs) {
  for (let i = 0; i < secs * 2; i++) {
    const s = await ui.call('engine_state');
    if (pred(s)) return s;
    if (s.phase === 'error') throw new Error('engine error: ' + String(s.error).slice(0, 400));
    await new Promise((r) => setTimeout(r, 500));
  }
  throw new Error('engine state timeout');
}

async function ask(page, ui, check, text) {
  const before = await page.evaluate(() => { const c = window.nakhla.chat(); return c.chat ? c.chat.messages.length : 0; });
  // Count the streamed pieces as the app receives them.
  await page.evaluate(() => { window.__deltas = 0; if (!window.__counting) { window.__counting = true; window.__TAURI__.event.listen('chat-delta', () => (window.__deltas += 1)); } });
  await page.fill('#composer', text);
  await page.click('#send');
  const t0 = Date.now();
  for (;;) {
    const s = await page.evaluate(() => { const c = window.nakhla.chat(); const m = c.chat && c.chat.messages[c.chat.messages.length - 1]; return { streaming: c.streaming, n: c.chat ? c.chat.messages.length : 0, msg: m, deltas: window.__deltas }; });
    if (!s.streaming && s.n >= before + 2 && s.msg && s.msg.role === 'assistant' && (s.msg.content || s.msg.error || s.msg.timings)) {
      check(!s.msg.error, `reply without error ${s.msg.error || ''}`);
      check(s.msg.content.trim().length > 0, `reply has text (${s.msg.content.length} chars, ${s.msg.timings && s.msg.timings.predicted_per_second && s.msg.timings.predicted_per_second.toFixed(1)} tok/s)`);
      check(s.deltas >= 3, `reply streamed in ${s.deltas} pieces`);
      console.log('reply:', s.msg.content.slice(0, 400).replace(/\n/g, ' / '));
      return s.msg;
    }
    if (Date.now() - t0 > 180000) throw new Error('no reply in 3 min');
    await new Promise((r) => setTimeout(r, 150));
  }
}

module.exports = async ({ page, shot, check, ui, ev, wait, log }) => {
  await page.click('.lang-choice .choice:nth-child(1)');
  await page.click('#ob-next');
  await page.waitForSelector('.ob-pane .choice');
  check((await ev(() => window.nakhla.onboarding().engine)) === 'llamacpp', 'llama.cpp chosen by default');
  await page.click('#ob-next');
  await page.waitForSelector('#ob-models .choice', { timeout: 60000 });
  await ev((m) => window.nakhla.ob.pickModel(m), MODEL);
  await wait(800);
  const installed = await ev((m) => (window.nakhla.onboarding(), [...document.querySelectorAll('#ob-models .choice.sel .side-r')].some((x) => x.textContent.trim())), MODEL);
  if (!installed) {
    await page.click('#ob-models .choice.sel .act button');
    await ui.waitFor(() => { const o = window.nakhla.onboarding(); return o.dl[o.model] && o.dl[o.model].done > 20e6; }, null, 300000);
    check(true, 'model download running with progress');
    await ui.waitFor(() => { const e = window.nakhla.onboarding().eng; return e && e.phase === 'installing' && e.done > 10e6; }, null, 120000).catch(() => {});
    await shot('real-ar-3-downloading');
    // Stop half-way and resume: the part file is kept and the rest comes with Range.
    const before = await ev(() => { const o = window.nakhla.onboarding(); return o.dl[o.model].done; });
    await page.click('#ob-models .choice.sel .act .prog button');
    await ui.waitFor(() => { const o = window.nakhla.onboarding(); return o.dl[o.model] && o.dl[o.model].state === 'paused'; }, null, 30000);
    check(true, `download paused at ${(before / 1e6).toFixed(0)} MB`);
    await shot('real-ar-3-paused');
    await page.click('#ob-models .choice.sel .act button');
    await ui.waitFor((b) => { const o = window.nakhla.onboarding(); return o.dl[o.model] && o.dl[o.model].state === 'downloading' && o.dl[o.model].done >= b; }, before, 60000);
    check(true, 'download resumed from the kept bytes');
  }
  check(!(await ev(() => document.getElementById('ob-next').disabled)), 'continue allowed while downloading');
  await page.click('#ob-next');
  await page.waitForSelector('.tour');
  await shot('real-ar-4-welcome');
  // Wait for the model file and the engine before letting the app start the model.
  for (let i = 0; ; i++) {
    const r = await ui.call('models_overview', { engine: 'llamacpp' });
    if (r.models.some((m) => m.id === MODEL && m.installed)) break;
    if (i > 1200) throw new Error('model download did not finish');
    await wait(1000);
  }
  check(true, 'model on disk (size + SHA-256 checked)');
  await until(ui, (s) => s.phase !== 'installing', 1200);
  const cur = await ui.call('engines_overview');
  check(cur.engines.find((e) => e.info.id === 'llamacpp').installed, 'llama.cpp downloaded, checked and tested');
  // Wait up to 10 minutes for more than 8 GB (8192 MB) of free RAM.
  let freeMb = os.freemem() / 2 ** 20;
  for (let i = 0; i < 600 && freeMb <= 8192; i++) { await wait(1000); freeMb = os.freemem() / 2 ** 20; }
  log(`free RAM ${freeMb.toFixed(0)} MB`);
  if (freeMb < 8192) { check(false, 'free RAM over 8 GB to run the model (skipped the real chat)'); return; }
  await page.click('#ob-next'); // Start chatting → the engine starts with the model
  await page.waitForSelector('.chat');
  await until(ui, (s) => s.phase === 'ready', 600);
  const st = await ui.call('engine_state');
  check(st.connection && st.connection.engine === 'llamacpp', `engine ready: ${st.connection && st.connection.model}`);
  await shot('real-ar-5-ready');
  await ask(page, ui, check, 'اكتب ثلاث جمل قصيرة عن النخلة.');
  await shot('real-ar-6-reply');
  // Crash: the watch starts it again.
  const crash = await ui.call('engine_crash_test');
  check(crash.killed, `engine process ${crash.pid} killed`);
  await until(ui, (s) => s.restarts >= 1 && s.phase === 'ready', 300);
  check(true, 'engine restarted itself and is ready again');
  await ui.call('set_settings', { patch: { lang: 'en' } });
  await ev(() => window.nakhla.relabel());
  await ev(() => window.nakhla.go('chat'));
  await wait(500);
  await ask(page, ui, check, 'Write two short sentences about palm trees.');
  await shot('real-en-6-reply');
  const chats = await ui.call('chats_list');
  check(chats.length >= 1, `chats saved (${chats.length})`);
};
