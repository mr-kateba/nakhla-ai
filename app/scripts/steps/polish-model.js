// Polish features with the real engine and the 0.8B model (needs > 8 GB free RAM): faster writing
// and idle unload reach llama-server (its command line), the engine stays ready while the model
// sleeps and answers again after; the memory learns a fact from a real reply; "عقل جهازك" reads a
// folder with the reading model, finds the right file by meaning, and the chat answers from it.
// Uses the engine and models of an earlier test folder (D:/Tests/nakhla-ai/agent), read only.
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');
const { until, ramOk, ask, wait } = require('../lib.js');

const SRC = 'D:/Tests/nakhla-ai/agent';

function serverCommandLine(data) {
  const out = execFileSync('powershell', ['-NoProfile', '-Command', "Get-CimInstance Win32_Process -Filter \"Name='llama-server.exe'\" | ForEach-Object { $_.CommandLine + ' @@ ' + $_.ExecutablePath }"], { encoding: 'utf8', windowsHide: true });
  return out.split(/\r?\n/).find((l) => l.toLowerCase().includes(path.resolve(data).toLowerCase())) || '';
}

module.exports = async ({ page, shot, check, ui, ev, log, data }) => {
  await ev(() => window.nakhla.skipSetup());
  await ui.call('set_settings', { patch: { lang: 'ar', engine: 'llamacpp', model: 'qwen3.5-0.8b', model_dirs: [path.join(SRC, 'models')], memory: [], memory_enabled: true, memory_auto: true, speculative: 'ngram', idle_unload_min: 5, agent_mode: false, kb_in_chat: false } });
  if (!(await ramOk(log, check))) return;
  await ui.call('engine_start', {});
  await until(ui, (x) => x.phase === 'ready', 600);
  const cmd = serverCommandLine(data);
  check(cmd.includes('--spec-default'), 'faster writing reaches llama-server (--spec-default)');
  check(/--sleep-idle-seconds 15\b/.test(cmd), 'idle unload reaches llama-server (--sleep-idle-seconds, 15 s in tests)');
  await ev(() => window.nakhla.go('chat'));

  // Learning memory from a real reply.
  const r1 = await ask(page, check, 'اسمي سالم وأعمل مهندساً في طرابلس. اقترح علي اسماً قصيراً لتطبيق ملاحظات.', { minPieces: 2 });
  log('speed', r1.timings && r1.timings.predicted_per_second);
  let mem = [];
  for (let i = 0; i < 90 && !mem.length; i++) {
    await wait(1000);
    mem = (await ui.call('get_settings')).memory;
  }
  log('learned:', JSON.stringify(mem));
  check(mem.length >= 1 && mem.every((m) => m.auto), `memory learned from the reply (${mem.map((m) => m.text).join(' | ')})`);
  await wait(500);
  await shot('model-ar-learned');

  // Idle unload: the model sleeps, the engine stays ready (no restart), the next message wakes it.
  const before = await ui.call('engine_state');
  await wait(25000);
  const after = await ui.call('engine_state');
  check(after.phase === 'ready' && after.restarts === before.restarts, `engine stays ready while the model sleeps (restarts ${before.restarts} → ${after.restarts})`);
  const r2 = await ask(page, check, 'ما عاصمة ليبيا؟', { minPieces: 1 });
  // What is checked is that the sleeping model answers again; the 0.8B model's facts vary.
  check(/[\u0600-\u06FF]{3}/.test(r2.content), 'the model answers again after sleeping (in Arabic)');
  if (!/طرابلس/.test(r2.content)) log('note: the 0.8B model did not name طرابلس');

  // "عقل جهازك": read a folder, find by meaning, answer in the chat.
  const docs = path.join(path.dirname(data), `${path.basename(data)}-docs`);
  fs.rmSync(docs, { recursive: true, force: true });
  fs.mkdirSync(path.join(docs, 'فواتير'), { recursive: true });
  fs.writeFileSync(path.join(docs, 'عقد أحمد.txt'), 'عقد إيجار شقة بين سالم الورفلي (المؤجر) وأحمد بن علي (المستأجر) لمدة سنة، الإيجار الشهري 900 دينار.');
  fs.writeFileSync(path.join(docs, 'فواتير', 'كهرباء-نوفمبر.txt'), 'الشركة العامة للكهرباء\nفاتورة شهر نوفمبر\nقيمة الفاتورة: 85 ديناراً ليبياً.\nتاريخ الاستحقاق: 15 ديسمبر.');
  fs.writeFileSync(path.join(docs, 'recipes.md'), '# Bread\nMix flour, water, salt and yeast. Bake at 220 degrees for 30 minutes.');
  await ui.call('set_settings', { patch: { brain_folders: [docs] } });
  await ui.call('brain_enable', { on: true });
  await ev(() => window.nakhlaBrain.readFiles(false));
  const st = await ui.call('brain_status');
  check(st.read === 3 && st.passages >= 3, `brain read the folder (${st.read} files, ${st.passages} passages)`);
  const hits = await ui.call('kb_search', { question: 'كم كانت فاتورة الكهرباء الشهر الماضي؟' });
  check(hits.length && hits[0].name.includes('كهرباء'), `search by meaning finds the bill (${hits[0] && hits[0].name}, ${hits[0] && hits[0].score.toFixed(2)})`);
  await ev(() => window.nakhla.go('settings'));
  await page.waitForSelector('#brain-sec');
  await ev(() => document.getElementById('brain-sec').scrollIntoView({ block: 'start' }));
  await shot('model-ar-brain-settings');
  await ev(() => window.nakhla.go('chat'));
  await page.click('#new-chat');
  const r3 = await ask(page, check, 'ابحث في ملفاتي: كم كانت قيمة فاتورة الكهرباء لشهر نوفمبر؟', { minPieces: 1, timeout: 300000 });
  const steps = await ev(() => (window.nakhla.chat().chat.messages.slice(-1)[0].steps || []).map((s) => s.label));
  log('tool steps:', JSON.stringify(steps));
  check(/85/.test(r3.content), `the chat answers from the file (85): ${r3.content.slice(0, 160).replace(/\n/g, ' ')}`);
  await shot('model-ar-brain-answer');
  await ui.call('brain_enable', { on: false });
  await ui.call('engine_stop');
};

module.exports.before = (ctx) => {
  ctx.env.NAKHLA_AI_IDLE_SECONDS = '15';
  ctx.env.NAKHLA_AI_NO_AUTOSTART = '1';
  // The llama.cpp engine from the earlier test folder (copied once; ~800 MB).
  const dst = path.join(ctx.data, 'engines', 'llamacpp');
  if (!fs.existsSync(dst)) fs.cpSync(path.join(SRC, 'engines', 'llamacpp'), dst, { recursive: true });
};
