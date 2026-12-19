// Real KoboldCpp run: the official exe downloaded and checked, the same GGUF as llama.cpp
// (from the `real` step's folder), started hidden, a streamed reply. Use with
// NAKHLA_AI_TEST_DATA=D:/Tests/nakhla-ai/real so the model is already there.
const { until, ramOk, ask } = require('../lib.js');
const MODEL = process.env.NAKHLA_AI_TEST_MODEL || 'qwen3.5-0.8b';

module.exports = async ({ page, shot, check, ui, ev, log }) => {
  await ev(() => window.nakhla.skipSetup());
  await ui.call('set_settings', { patch: { engine: 'koboldcpp', model: MODEL } });
  await ui.call('engine_install', { id: 'koboldcpp' });
  await until(ui, (s) => s.engine === 'koboldcpp' && s.phase === 'installed', 1500);
  const ov = await ui.call('engines_overview');
  check(ov.engines.find((e) => e.info.id === 'koboldcpp').installed, 'KoboldCpp downloaded and checked (SHA-256)');
  await ev(() => window.nakhla.go('engines'));
  await shot('kobold-ar-engines');
  if (!(await ramOk(log, check))) return;
  await ui.call('engine_start', {});
  const st = await until(ui, (s) => s.phase === 'ready', 600);
  const conn = (await ui.call('engine_state')).connection;
  check(conn && conn.engine === 'koboldcpp', `KoboldCpp ready with ${conn && conn.model} (same file as llama.cpp)`);
  await ev(() => window.nakhla.go('chat'));
  await ask(page, check, 'اكتب جملتين قصيرتين عن البحر.');
  await shot('kobold-ar-reply');
  await ui.call('engine_stop');
};
