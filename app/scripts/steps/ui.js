// Onboarding and every page in Arabic and English, no downloads. Checks both dictionaries match.
module.exports = async ({ page, shot, check, ui, ev, wait }) => {
  const keys = await ev(() => [Object.keys(window.nakhla.dict.ar).sort().join(','), Object.keys(window.nakhla.dict.en).sort().join(',')]);
  check(keys[0] === keys[1], 'ar and en have the same keys');
  check(await ev(() => !document.getElementById('ob').hidden), 'first run opens onboarding');
  check((await ui.step()) === 'lang', 'step 1 is language');
  check(await ev(() => document.documentElement.dir === 'rtl'), 'Arabic is RTL by default');
  for (const lang of ['ar', 'en']) {
    await page.click(`.lang-choice .choice:nth-child(${lang === 'ar' ? 1 : 2})`);
    await wait(400);
    check(await ev((l) => document.documentElement.lang === l, lang), `language ${lang} applied`);
    await shot(`${lang}-1-language`);
    await page.click('#ob-next');
    await page.waitForSelector('.ob-pane .choice');
    check((await ui.step()) === 'engine', 'step 2 is engine');
    await shot(`${lang}-2-engine`);
    await page.click('#ob-next');
    await page.waitForSelector('#ob-models .choice', { timeout: 60000 });
    check((await ui.step()) === 'model', 'step 3 is model');
    const rec = await ev(() => document.querySelector('#ob-models .group-h')?.textContent);
    check(Boolean(rec), 'a recommended model is shown');
    await shot(`${lang}-3-model`);
    check(await ev(() => document.getElementById('ob-next').disabled), 'continue waits for a model download');
    if (lang === 'ar') {
      await page.click('#ob-back');
      await page.click('#ob-back');
      await page.waitForSelector('.lang-choice');
    }
  }
  // Welcome + tour, reached by skipping the model with the test hook.
  await ev(() => window.nakhla.ob.toStart());
  await page.waitForSelector('.tour');
  check((await ui.step()) === 'start', 'step 4 is welcome + tour');
  await shot('en-4-welcome');
  await page.click('.tour-list button:nth-child(2)');
  await shot('en-4-tour-2');
  await ui.call('set_settings', { patch: { lang: 'ar' } });
  await ev(() => window.nakhla.relabel());
  await ev(() => window.nakhla.ob.toStart());
  await page.waitForSelector('.tour');
  await shot('ar-4-welcome');
  await page.click('#ob-next'); // Start chatting
  await page.waitForSelector('.chat');
  check(await ev(() => document.getElementById('ob').hidden), 'onboarding closes into the chat');
  await shot('ar-5-chat-empty');
  for (const p of ['models', 'engines', 'settings']) { await ev((p) => window.nakhla.go(p), p); await wait(800); await shot(`ar-6-${p}`); }
  await ui.call('set_settings', { patch: { lang: 'en', mode: 'advanced' } });
  await ev(() => window.nakhla.relabel());
  for (const p of ['chat', 'models', 'engines', 'settings']) { await ev((p) => window.nakhla.go(p), p); await wait(800); await shot(`en-6-${p}`); }
  // Settings → open the tour again.
  const reopened = await ev(async () => { await window.nakhla.go('settings'); [...document.querySelectorAll('.settings button')].find((b) => /tour|الشرح/i.test(b.textContent)).click(); await new Promise((r) => setTimeout(r, 500)); return !document.getElementById('ob').hidden; });
  check(reopened, 'onboarding re-opens from Settings');
};
