import { invoke, listen, win, toast, loadModelNames, modelLabel } from './api.js';
import { t, setLang, DICT, errText } from './i18n.js';
import { openOnboarding, wireOnboarding, onboardingState, obTest } from './onboarding.js';
import { showChat, refreshList, openChat, chatState, send } from './chat.js';
import { showModels, showEngines, showSettings } from './pages.js';
import { showLibrary } from './kb.js';
import { showDevice } from './device.js';
import './web.js';
import './agent.js';
import { showTools } from './tools.js';
import './personas.js';
import './memory.js';
import './voice.js';
import './learn.js';
import './brain.js';
import './prefs.js';
import { relabelUpdate } from './update.js';
import { applyTheme } from './theme.js';
import { showImages } from './images.js';
import { showStudio, setStudioVisible } from './studio.js';

const $ = (id) => document.getElementById(id);
let page = 'chat';

async function go(p) {
  page = p;
  document.querySelectorAll('.nav').forEach((n) => n.classList.toggle('on', n.dataset.page === p));
  if (p !== 'studio') await setStudioVisible(false);
  const main = $('main');
  if (p === 'chat') await showChat(main);
  else if (p === 'models') await showModels(main);
  else if (p === 'engines') await showEngines(main);
  else if (p === 'library') await showLibrary(main);
  else if (p === 'tools') await showTools(main);
  else if (p === 'device') await showDevice(main);
  else if (p === 'images') await showImages(main);
  else if (p === 'studio') await showStudio(main);
  else if (p === 'settings') await showSettings(main, { reopenOnboarding, applyMode });
  refreshList();
}

function applyMode(m) {
  document.querySelectorAll('#mode-seg button').forEach((b) => b.classList.toggle('on', b.dataset.mode === m));
  document.body.dataset.mode = m;
}

async function reopenOnboarding() {
  const s = await invoke('get_settings');
  openOnboarding(s, () => go('chat'));
}

let namesAsked = false;
function paintStatus(s) {
  const el = $('eng-status');
  const dot = el.querySelector('.dot');
  // The chosen engine only counts as ready with a model in it (idle = running, none chosen yet).
  dot.className = `dot ${s.phase === 'ready' ? 'ok' : s.phase === 'error' ? 'bad' : s.phase === 'stopped' || !s.phase ? '' : 'warn'}`;
  // The catalog names load once a model runs (not at start: the scan would hold up the first page).
  if (s.connection && !namesAsked) { namesAsked = true; loadModelNames().then(() => invoke('engine_state')).then(paintStatus, () => {}); }
  const model = s.connection ? ` · ${modelLabel(s.connection)}` : '';
  el.querySelector('span').textContent = `${t(`st.${s.phase || 'stopped'}`)}${model}`;
  el.title = el.querySelector('span').textContent;
}

async function relabel() {
  const s = await invoke('get_settings');
  setLang(s.lang);
  applyTheme(s.theme);
  applyMode(s.mode);
  paintStatus(await invoke('engine_state'));
  relabelUpdate();
}

async function boot() {
  const s = await invoke('get_settings');
  setLang(s.lang);
  applyTheme(s.theme);
  applyMode(s.mode);
  wireOnboarding();
  $('win-min').onclick = () => win().minimize();
  $('win-max').onclick = () => win().toggleMaximize();
  $('win-close').onclick = () => win().close();
  document.querySelectorAll('.nav').forEach((n) => (n.onclick = () => go(n.dataset.page)));
  $('new-chat').onclick = () => openChat(null);
  $('eng-status').onclick = () => go('engines');
  document.querySelectorAll('#mode-seg button').forEach((b) => (b.onclick = async () => {
    await invoke('set_settings', { patch: { mode: b.dataset.mode } });
    applyMode(b.dataset.mode);
    if (page !== 'chat') go(page);
  }));
  listen('engine-state', paintStatus);
  // The quick assistant's "continue in the chat": a new chat with the question ready to send.
  listen('quick-to-chat', async (text) => {
    await go('chat');
    await openChat(null);
    // The chat may paint again just after opening: keep the text until it stays in the box.
    for (let i = 0; i < 10; i++) {
      const ta = $('composer');
      if (ta && ta.value !== text) {
        ta.value = text;
        ta.dispatchEvent(new Event('input'));
        ta.focus();
      }
      await new Promise((r) => setTimeout(r, 100));
    }
  });
  // When the chosen model finishes downloading, start the engine with it.
  listen('model-progress', async (d) => {
    if (d.state === 'done') {
      const cur = await invoke('get_settings');
      const st = await invoke('engine_state');
      if (cur.onboarded && cur.model === d.id && st.phase !== 'ready') invoke('engine_start', {}).catch((e) => toast(errText(e), true));
    }
  });
  paintStatus(await invoke('engine_state'));
  if (!s.onboarded) openOnboarding(s, () => go('chat'));
  else {
    $('shell').hidden = false;
    go('chat');
  }
}

// Hooks for the off-screen test harness (scripts/drive.js).
window.nakhla = { go, relabel, refreshChats: refreshList, onboarding: onboardingState, ob: obTest, chat: chatState, send, dict: DICT, invoke, ready: true, page: () => page,
  // Tests: leave the first-run steps without choosing anything.
  skipSetup: async () => { await invoke('set_settings', { patch: { onboarded: true } }); $('ob').hidden = true; $('shell').hidden = false; await relabel(); await go('chat'); } };

boot().catch((e) => {
  document.body.append(String(e));
});
