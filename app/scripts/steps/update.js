// The update card and the Settings button (answers of the updater given in the page: no release needed).
module.exports = async ({ page, shot, check, ui, ev, wait }) => {
  await ev(() => window.nakhla.skipSetup());
  await ev(() => {
    window.__calls = [];
    window.__nakhlaStub = (cmd) => {
      if (cmd === 'update_check') return Promise.resolve({ enabled: true, version: '2.0.3', update: { version: '9.9.9', notes: '' } });
      if (cmd === 'update_install') { window.__calls.push(cmd); return new Promise((_, no) => { window.__failInstall = () => no('update-install: test'); }); }
      return null;
    };
  });
  await ui.call('set_settings', { patch: { lang: 'ar' } });
  await ev(() => window.nakhla.relabel());
  check(await ev(() => document.getElementById('upd').hidden), 'no card without a new version');
  await ev(() => window.nakhla.go('settings'));
  await page.click('#set-upcheck');
  await page.waitForSelector('#set-upd .btn-p', { timeout: 5000 });
  check(await ev(() => /9\.9\.9/.test(document.getElementById('upd').textContent) && !document.getElementById('upd').hidden), 'the side bar shows the new version');
  await page.locator('#set-upd').scrollIntoViewIfNeeded();
  await shot('update-ar-1-found');
  await page.click('#upd .btn-p');
  await wait(200);
  check(await ev(() => window.__calls.length === 1 && window.nakhlaUpdate.state().busy), 'the button installs the update');
  check(await ev(() => Boolean(document.querySelector('#upd .bar') && document.querySelector('#set-upd .bar'))), 'progress in both places');
  await shot('update-ar-2-installing');
  await ev(() => window.__failInstall());
  await page.waitForSelector('#upd .err', { timeout: 5000 });
  check(/أعد المحاولة/.test(await page.textContent('#upd .btn-p')), 'a failure is said, with a retry');
  await page.click('#upd .btn-g');
  check(await ev(() => document.getElementById('upd').hidden), '"later" hides the card');
  await ui.call('set_settings', { patch: { lang: 'en' } });
  await ev(() => window.nakhla.relabel());
  await ev(() => window.nakhlaUpdate.check());
  await shot('update-en');
  await ev(() => { window.__nakhlaStub = null; });
  await ui.call('set_settings', { patch: { lang: 'ar' } });
  await ev(() => window.nakhla.relabel());
};
