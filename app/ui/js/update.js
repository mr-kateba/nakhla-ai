// A new version of the app: a card at the bottom of the side bar and a button in Settings, both
// with the same install (download with progress, then the installer replaces the app and opens it).
import { invoke, listen, h, progress } from './api.js';
import { t, size, errText } from './i18n.js';

const U = { found: null, busy: false, done: 0, total: 0, error: '', later: false };
let box = null; // the place in Settings (the page is built anew each time it opens)

listen('update-progress', (p) => {
  U.done = p.done || 0;
  U.total = p.total || 0;
  paint();
});

export async function checkUpdate() {
  const u = await invoke('update_check');
  if (u.enabled) U.found = u.update || null;
  U.later = false;
  paint();
  return u;
}

async function install() {
  if (U.busy) return;
  Object.assign(U, { busy: true, error: '', done: 0, total: 0 });
  paint();
  try {
    await invoke('update_install'); // the app closes here and the new version opens
  } catch (e) {
    U.error = errText(e);
  }
  U.busy = false;
  paint();
}

function content(small) {
  if (U.busy) {
    const downloaded = U.total > 0 && U.done >= U.total;
    return [h('div', { class: 'upd-t', text: t(downloaded ? 'up.installing' : 'up.downloading') }), progress(U.done, downloaded ? 0 : U.total, U.total ? t('prog.of', { a: size(U.done), b: size(U.total) }) : '')];
  }
  const btn = h('button', { class: `btn btn-p${small ? ' btn-sm' : ''}`, text: t(U.error ? 'up.retry' : 'up.now'), onclick: install });
  const later = small ? h('button', { class: 'btn btn-g btn-sm', text: t('up.later'), onclick: () => ((U.later = true), paint()) }) : null;
  return [h('div', { class: 'upd-t', text: t('up.title', { v: U.found.version }) }), U.error ? h('div', { class: 'err', text: U.error }) : null, h('div', { class: 'upd-b' }, btn, later)];
}

function paint() {
  const card = document.getElementById('upd');
  const show = Boolean(U.found) && (U.busy || !U.later);
  card.hidden = !show;
  card.replaceChildren(...(show ? content(true).filter(Boolean) : []));
  if (box) box.replaceChildren(...(U.found ? content(false).filter(Boolean) : []));
}

/// Settings: "check for updates", its answer, and the install button when there is one.
export function updateSetting() {
  const out = h('span', { class: 'note', style: 'margin-inline-start:12px' });
  box = h('div', { class: 'upd-set', id: 'set-upd' });
  const btn = h('button', { class: 'btn btn-g', id: 'set-upcheck', text: t('settings.update.check') });
  btn.onclick = async () => {
    btn.disabled = true;
    out.textContent = '';
    try {
      const u = await checkUpdate();
      out.textContent = !u.enabled ? t('settings.update.off') : u.update ? '' : t('settings.update.none');
    } catch (e) {
      out.textContent = errText(e);
    }
    btn.disabled = false;
  };
  paint();
  return h('div', {}, btn, out, box);
}

export const relabelUpdate = paint;

// At start, then every 6 hours while the app stays open (never in test runs).
async function auto() {
  try {
    const [s, info] = await Promise.all([invoke('get_settings'), invoke('app_info')]);
    if (s.auto_update_check && !info.offscreen && !U.busy) await checkUpdate();
  } catch {
    /* offline or no release yet: nothing to say */
  }
}
setTimeout(auto, 8000);
setInterval(auto, 6 * 3600e3);
window.nakhlaUpdate = { state: () => ({ ...U }), check: checkUpdate };
