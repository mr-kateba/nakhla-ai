// "VS Code" page: the full VS Code (VSCodium) run on this computer (vscode.rs) and shown in a second
// webview placed over #code-host (studio.rs). This page draws the frame around it: the install card,
// the toolbar, and the box the editor goes in. The editor is a separate layer on top of the page, so
// anything this page asks (a confirmation) hides it first.
import { invoke, listen, h, svg, toast } from './api.js';
import { t, errText } from './i18n.js';
import { addMessageAction } from './chat.js';
import './studio-i18n.js';

const $ = (id) => document.getElementById(id);
const V = { visible: false, shown: false, busy: false, observer: null };

function bounds() {
  const host = $('code-host');
  if (!host) return null;
  const r = host.getBoundingClientRect();
  return { x: r.left, y: r.top, width: r.width, height: r.height };
}

function sendBounds() {
  const b = bounds();
  if (V.shown && V.visible && b) invoke('vscode_bounds', { bounds: b });
}

async function hideView() {
  V.shown = false;
  await invoke('vscode_hide');
}

function note(text, kind = '') {
  const box = $('code-note');
  if (!box) return;
  box.textContent = text || '';
  box.className = `code-note ${kind}`;
  box.hidden = !text;
}

// A question over the editor: the editor steps aside while it is asked.
async function ask(text, okText) {
  const wasShown = V.shown;
  if (wasShown) await hideView();
  const box = $('code-ask');
  const ok = await new Promise((resolve) => {
    box.hidden = false;
    box.replaceChildren(h('div', { class: 'banner' }, h('span', { class: 'grow', text }),
      h('button', { class: 'btn btn-g btn-sm', id: 'code-ask-no', text: t('code.cancel'), onclick: () => resolve(false) }),
      h('button', { class: 'btn btn-p btn-sm', id: 'code-ask-ok', text: okText, onclick: () => resolve(true) })));
  });
  box.hidden = true;
  box.replaceChildren();
  if (wasShown && V.visible) await showView();
  return ok;
}

async function showView() {
  const b = bounds();
  if (!b || !V.visible) return;
  $('code-loading').hidden = false;
  try {
    const r = await invoke('vscode_show', { bounds: bounds() || b });
    V.shown = r.shown && V.visible;
    if (!V.visible) invoke('vscode_hide');
    else sendBounds();
  } catch (e) {
    note(`${errText(e)} ${t('code.retryHint')}`, 'error');
  } finally {
    const l = $('code-loading');
    if (l) l.hidden = true;
  }
}

// ---- not installed yet ----
function installCard() {
  const prog = h('div', { class: 'img-prog', id: 'code-prog', hidden: true });
  const btn = h('button', { class: 'btn btn-p', id: 'code-install', text: t('code.install') });
  const sizeLine = h('p', { class: 'note', id: 'code-size', text: t('code.sizeUnknown') });
  invoke('vscode_plan').then((r) => {
    if (r.bytes) sizeLine.textContent = t('code.size', { mb: Math.round(r.bytes / 1e6), v: r.version });
  }).catch(() => {});
  btn.onclick = async () => {
    if (V.busy) return;
    V.busy = true;
    btn.disabled = true;
    prog.hidden = false;
    prog.replaceChildren(h('div', { class: 'bar ind' }, h('i')));
    const off = await listen('vscode-progress', (p) => {
      const pct = p.total ? Math.floor((p.done / p.total) * 100) : 0;
      const bar = p.stage === 'extract' ? h('div', { class: 'bar ind' }, h('i')) : h('div', { class: 'bar' }, h('i', { style: `width:${pct}%` }));
      prog.replaceChildren(bar, h('div', { class: 'pl' }, h('span', { text: p.stage === 'extract' ? t('code.extracting') : t('code.downloading', { p: pct }) }), p.stage === 'extract' ? null : h('button', { class: 'btn btn-g btn-sm', text: t('code.cancel'), onclick: () => invoke('vscode_cancel') })));
    });
    try {
      await invoke('vscode_install');
      render();
    } catch (e) {
      btn.disabled = false;
      prog.hidden = true;
      if (!/cancel/i.test(String(e))) note(errText(e), 'error');
    } finally {
      off();
      V.busy = false;
    }
  };
  return h('div', { class: 'page code-page' },
    h('div', { class: 'ph' }, h('h1', { text: t('code.title') }), h('p', { text: t('code.intro') })),
    h('ul', { class: 'code-points' }, ['code.p1', 'code.p2', 'code.p3', 'code.p4'].map((k) => h('li', { text: t(k) }))),
    h('div', { class: 'code-warn', role: 'note' }, h('b', { text: t('code.warnTitle') }), h('span', { text: t('code.warn') })),
    h('p', { class: 'note', text: t('code.noMicrosoft') }),
    sizeLine, btn, prog,
    h('div', { id: 'code-note', class: 'code-note', hidden: true }));
}

// ---- installed: toolbar + the editor ----
function toolbar(st) {
  const folder = h('span', { class: 'code-folder', id: 'code-folder', dir: 'ltr', title: st.folder, text: st.folder });
  const btn = (id, text, cls, onclick, title) => h('button', { id, class: `btn ${cls} btn-sm`, text, title, onclick });
  const open = btn('code-open', t('code.openFolder'), 'btn-g', async () => {
    const wasShown = V.shown;
    if (wasShown) await hideView();
    const dir = await invoke('vscode_open_folder').catch(() => null);
    if (dir) folder.textContent = dir;
    if (V.visible && (dir || wasShown)) await showView();
  });
  const projects = btn('code-projects', t('code.projects'), 'btn-g', async () => {
    folder.textContent = await invoke('vscode_open_projects');
    await showView();
  });
  const restart = btn('code-restart', t('code.restart'), 'btn-g', async () => {
    await hideView();
    await invoke('vscode_restart');
    await showView();
  }, t('code.restartHint'));
  let ai;
  let complete = null;
  if (st.aiReady) {
    ai = btn('code-ai', t('code.aiOn'), 'btn-p', () => invoke('vscode_ask_ai'), t('code.aiOnHint'));
    const on0 = Boolean(st.codeComplete);
    complete = btn('code-complete', on0 ? t('code.completeOn') : t('code.complete'), on0 ? 'btn-g on' : 'btn-g', null, t('code.completeHint'));
    complete.setAttribute('aria-pressed', String(on0));
    complete.onclick = async () => {
      const on = complete.getAttribute('aria-pressed') !== 'true';
      if (on && !(await ask(t('code.completeConfirm'), t('code.completeOk')))) return;
      complete.disabled = true;
      complete.textContent = on ? t('code.completeBusy') : t('code.complete');
      try {
        await invoke('vscode_code_complete', { on });
        complete.setAttribute('aria-pressed', String(on));
        complete.classList.toggle('on', on);
        complete.textContent = on ? t('code.completeOn') : t('code.complete');
        note(on ? t('code.completeDone') : t('code.completeOffDone'), 'ok');
      } catch (e) {
        complete.textContent = t('code.complete');
        complete.setAttribute('aria-pressed', 'false');
        note(errText(e), 'error');
      } finally {
        complete.disabled = false;
      }
    };
  } else {
    ai = btn('code-ai', t('code.aiConnect'), 'btn-p', async () => {
      if (!(await ask(t('code.aiConfirm'), t('code.aiConnectOk')))) return;
      ai.disabled = true;
      ai.textContent = t('code.aiConnecting');
      try {
        await invoke('vscode_connect_ai');
        note(t('code.aiDone'), 'ok');
        render();
      } catch (e) {
        ai.disabled = false;
        ai.textContent = t('code.aiConnect');
        note(errText(e), 'error');
      }
    });
  }
  const ver = h('span', { class: 'code-ver n', text: st.version ? `VSCodium ${st.version}${st.reused ? ` · ${t('code.reused')}` : ''}` : '' });
  return h('div', { class: 'code-bar' }, h('span', { class: 'code-bar-title', text: 'VS Code' }), folder, ver, h('span', { class: 'grow' }), ai, complete, open, projects, restart);
}

async function render() {
  const main = $('main');
  if (!V.visible || !main) return;
  const st = await invoke('vscode_status');
  if (!V.visible) return;
  if (!st.installed) {
    V.shown = false;
    invoke('vscode_hide');
    main.replaceChildren(installCard());
    return;
  }
  const host = h('div', { id: 'code-host', class: 'code-host' }, h('div', { id: 'code-loading', class: 'code-loading' }, h('div', { class: 'bar ind' }, h('i')), h('span', { text: t('code.opening') })));
  main.replaceChildren(h('div', { class: 'code-wrap' }, toolbar(st), h('div', { id: 'code-ask', hidden: true }), h('div', { id: 'code-note', class: 'code-note', hidden: true }), host));
  if (V.observer) V.observer.disconnect();
  V.observer = new ResizeObserver(sendBounds);
  V.observer.observe(host);
  await showView();
}

window.addEventListener('resize', sendBounds);

export async function showStudio() {
  V.visible = true;
  await render();
}

// Every page change: the editor only stays on its own page. Always called, also while VS Code is
// still opening, so it is not shown over the page now in front.
export async function setStudioVisible(v) {
  if (v) return;
  V.visible = false;
  if (V.observer) V.observer.disconnect();
  await hideView();
}

// "Open in VS Code" under a reply with code: the first code block becomes a file in its own folder
// under the projects folder, then this page opens it.
const ICON_CODE = '<path d="M8 7l-5 5 5 5M16 7l5 5-5 5M13.5 4l-3 16"/>';
export function codeBlocks(text) {
  const out = [];
  const re = /```([\w+#.-]*)[^\n]*\n([\s\S]*?)```/g;
  let m;
  while ((m = re.exec(String(text || '')))) out.push({ lang: m[1] || '', code: m[2].replace(/\n$/, '') });
  return out;
}

addMessageAction((m) => {
  const blocks = codeBlocks(m.content);
  if (!blocks.length) return null;
  return h('button', { class: 'msg-act code-open', title: t('code.openInStudio'), 'aria-label': t('code.openInStudio'), onclick: async () => {
    try {
      const title = (window.nakhla.chat().chat || {}).title || null;
      await invoke('vscode_snippet', { code: blocks[0].code, lang: blocks[0].lang, title });
      await window.nakhla.go('studio');
    } catch (e) {
      toast(errText(e), true);
    }
  } }, svg(ICON_CODE));
});

// Test hooks (scripts/steps/studio.js).
window.nakhlaStudio = { state: () => ({ visible: V.visible, shown: V.shown }), bounds, codeBlocks };
