// Knowledge library, real: the reading model downloaded, a folder of documents read and
// embedded, then a chat answer from them with the source shown. Run with NAKHLA_AI_TEST_DATA=…/real.
const fs = require('fs');
const path = require('path');
const { until, ramOk, ask, wait } = require('../lib.js');

module.exports = async ({ page, shot, check, ui, ev, log, data }) => {
  const docs = path.join(data, 'kbdocs');
  fs.mkdirSync(docs, { recursive: true });
  fs.writeFileSync(path.join(docs, 'مشروع-الواحة.txt'), 'مشروع الواحة\nكلمة السر لمشروع الواحة هي زيتونة-74، ومدير المشروع هو سالم الورفلي.\nبدأ المشروع في شهر مارس.\n');
  fs.writeFileSync(path.join(docs, 'recipes.md'), '# Bread\nMix flour, water, salt and yeast. Bake at 220 degrees for 30 minutes.\n');
  await ev(() => window.nakhla.skipSetup());
  await ui.call('set_settings', { patch: { engine: 'llamacpp', model: 'qwen3.5-0.8b', kb_in_chat: true } });
  await ui.call('kb_add_folder', { path: docs });
  await ev(() => window.nakhla.go('library'));
  await shot('kb-ar-library-before');
  await ui.call('kb_model_download');
  for (let i = 0; i < 1800 && !(await ui.call('kb_status')).model; i++) await wait(1000);
  check(Boolean((await ui.call('kb_status')).model), 'reading model downloaded (SHA-256 checked)');
  if (!(await ramOk(log, check))) return;
  await ev(() => window.nakhla.go('library'));
  await page.click('.page.kb .btn-p');
  for (let i = 0; i < 600; i++) {
    const s = await ui.call('kb_status');
    if (s.files >= 2 && !(await ev(() => Boolean(document.querySelector('#kb-live .prog'))))) break;
    await wait(1000);
  }
  const s = await ui.call('kb_status');
  check(s.files === 2 && s.chunks >= 2 && s.failed === 0, `library: ${s.files} files, ${s.chunks} passages`);
  await shot('kb-ar-library-indexed');
  const hits = await ui.call('kb_search', { question: 'ما كلمة السر لمشروع الواحة؟' });
  check(hits.length && hits[0].name.includes('الواحة'), `search finds the right file (${hits[0] && hits[0].name}, ${hits[0] && hits[0].score.toFixed(2)})`);
  await ui.call('engine_start', {});
  await until(ui, (x) => x.phase === 'ready', 600);
  await ev(() => window.nakhla.go('chat'));
  const r = await ask(page, check, 'ما كلمة السر لمشروع الواحة؟', { minPieces: 2 });
  check(/74/.test(r.content), 'the reply comes from the document (74)');
  check((r.sources || []).length >= 1, 'the source is shown under the reply');
  await shot('kb-ar-reply');
  await ui.call('set_settings', { patch: { lang: 'en' } });
  await ev(() => window.nakhla.relabel());
  await ev(() => window.nakhla.go('library'));
  await shot('kb-en-library');
  await ui.call('engine_stop');
};
