// Shared helpers for the step files (not a step itself).
const os = require('os');
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

async function until(ui, pred, secs) {
  for (let i = 0; i < secs * 2; i++) {
    const s = await ui.call('engine_state');
    if (pred(s)) return s;
    if (s.phase === 'error') throw new Error('engine error: ' + String(s.error).slice(0, 600));
    await wait(500);
  }
  throw new Error('engine state timeout');
}

// Waits (up to 10 min) for more than 8 GB of free RAM before a model is loaded.
async function ramOk(log, check) {
  let free = os.freemem() / 2 ** 20;
  for (let i = 0; i < 600 && free <= 8192; i++) { await wait(1000); free = os.freemem() / 2 ** 20; }
  log(`free RAM ${free.toFixed(0)} MB`);
  check(free > 8192, 'free RAM over 8 GB before loading a model');
  return free > 8192;
}

// Sends a message through the composer; returns the finished assistant message.
async function ask(page, check, text, { minPieces = 3, timeout = 240000 } = {}) {
  const before = await page.evaluate(() => { const c = window.nakhla.chat(); return c.chat ? c.chat.messages.length : 0; });
  await page.evaluate(() => { window.__deltas = 0; if (!window.__counting) { window.__counting = true; window.__TAURI__.event.listen('chat-delta', () => (window.__deltas += 1)); } });
  await page.fill('#composer', text);
  await page.click('#send');
  const t0 = Date.now();
  for (;;) {
    const s = await page.evaluate(() => { const c = window.nakhla.chat(); const m = c.chat && c.chat.messages[c.chat.messages.length - 1]; return { streaming: c.streaming, n: c.chat ? c.chat.messages.length : 0, msg: m, deltas: window.__deltas }; });
    if (!s.streaming && s.n >= before + 2 && s.msg && s.msg.role === 'assistant' && (s.msg.content || s.msg.error || s.msg.timings)) {
      check(!s.msg.error, `reply without error ${s.msg.error || ''}`);
      check(s.msg.content.trim().length > 0, `reply has text (${s.msg.content.length} chars, ${s.msg.timings && s.msg.timings.predicted_per_second && s.msg.timings.predicted_per_second.toFixed(1)} tok/s)`);
      if (minPieces) check(s.deltas >= minPieces, `reply streamed in ${s.deltas} pieces`);
      console.log('reply:', s.msg.content.slice(0, 400).replace(/\n/g, ' / '));
      return s.msg;
    }
    if (Date.now() - t0 > timeout) throw new Error('no reply in time');
    await wait(150);
  }
}

module.exports = { until, ramOk, ask, wait };
