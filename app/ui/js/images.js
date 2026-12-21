// "الصور" page: draw a picture from a description with stable-diffusion.cpp + Z-Image Turbo on this
// computer (images.rs), and the gallery of pictures drawn before. The chat's composer gets a button
// that brings its text here and draws it.
import { invoke, listen, h, svg, toast } from './api.js';
import { t, errText, size as fmtSize } from './i18n.js';
import { onChatShown } from './chat.js';
import './studio-i18n.js';

const I = { busy: false, started: 0, tick: null, phase: '', last: null, prompt: '', size: null, translate: true, confirmDel: null };
const $ = (id) => document.getElementById(id);
const ICON_BRUSH = '<path d="M14 4l6 6-8.5 8.5a3 3 0 0 1-2.1.9H6v-3.4a3 3 0 0 1 .9-2.1z"/><path d="M12 6l6 6M4 21h4"/>';
const hasArabic = (s) => /[\u0600-\u06FF]/.test(s);

const took = (sec) => (sec < 60 ? t('img.sec', { n: Math.max(1, sec) }) : t('img.min', { m: Math.floor(sec / 60), s: sec % 60 }));
const clock = (sec) => `${Math.floor(sec / 60)}:${String(sec % 60).padStart(2, '0')}`;

function progress(done, total) {
  return h('div', { class: total > 0 ? 'bar' : 'bar ind' }, h('i', { style: total > 0 ? `width:${Math.min(100, (done / total) * 100).toFixed(1)}%` : null }));
}

// Runs the install with its progress in `prog`; the page is painted again when it is done.
async function runInstall(btn, prog) {
  btn.disabled = true;
  prog.hidden = false;
  prog.replaceChildren(progress(0, 0));
  const off = await listen('images-progress', (p) => {
    const label = `${t(`img.stage.${p.stage}`)} · ${fmtSize(p.done || 0)} / ${fmtSize(p.total || 0)}`;
    prog.replaceChildren(progress(p.done, p.total), h('div', { class: 'pl' }, h('span', { text: label }), h('button', { class: 'btn btn-g btn-sm', text: t('img.cancel'), onclick: () => invoke('images_cancel') })));
  });
  try {
    await invoke('images_install');
    if (document.querySelector('.page.images')) showImages($('main'));
  } catch (e) {
    if (!/cancel/i.test(String(e))) toast(errText(e), true);
    btn.disabled = false;
    prog.hidden = true;
  } finally {
    off();
  }
}

// A graphics card is there but the drawing program only sees the processor (Vulkan driver missing).
function slowCard(st) {
  const card = h('div', { class: 'img-setup', id: 'img-slow' }, h('h2', { text: t('img.slow.title') }), h('p', { class: 'ds', text: t(st.cuda ? 'img.slow.cuda' : 'img.slow.driver') }));
  if (!st.cuda) return card;
  const prog = h('div', { class: 'img-prog', hidden: true });
  const btn = h('button', { class: 'btn btn-g', id: 'img-cuda', text: t('img.slow.get') });
  btn.onclick = () => runInstall(btn, prog);
  card.append(btn, prog);
  return card;
}

// ---- not installed ----
async function setupCard() {
  const text = h('p', { class: 'ds' }, t('img.setup.text', { n: '…' }));
  const card = h('div', { class: 'img-setup' }, h('h2', { text: t('img.setup.title') }), text);
  const prog = h('div', { class: 'img-prog', id: 'img-prog', hidden: true });
  const btn = h('button', { class: 'btn btn-p', id: 'img-install', text: t('img.install') });
  card.append(btn, prog);
  invoke('images_plan').then((p) => (text.textContent = t('img.setup.text', { n: fmtSize(p.bytes || 0) }))).catch(() => (text.textContent = t('img.setup.text', { n: '6.5 GB' })));
  btn.onclick = () => runInstall(btn, prog);
  return card;
}

// ---- drawing ----
function paintWork() {
  const box = $('img-work');
  if (!box) return;
  if (!I.busy) {
    box.replaceChildren();
    box.hidden = true;
    return;
  }
  box.hidden = false;
  const sec = Math.floor((Date.now() - I.started) / 1000);
  box.replaceChildren(
    progress(0, 0),
    h('div', { class: 'pl' }, h('span', { class: 'st', text: I.phase === 'translate' ? t('img.translating') : t('img.drawing') }), h('span', { class: 'n', id: 'img-elapsed', text: t('img.elapsed', { t: clock(sec) }) }), h('button', { class: 'btn btn-g btn-sm', id: 'img-cancel', text: t('img.cancel'), onclick: () => invoke('images_cancel') })),
    I.phase === 'translate' ? null : h('div', { class: 'hint', text: t('img.drawingHint') }),
  );
}

// An Arabic description becomes one English prompt (the drawing model reads English best), when a
// chat model is running.
async function englishPrompt(text) {
  if (!hasArabic(text) || !I.translate) return text;
  const st = await invoke('engine_state').catch(() => null);
  if (!st || st.phase !== 'ready') return text;
  try {
    const out = await invoke('llm_complete', { messages: [
      { role: 'system', content: "Translate the user's image description into one detailed English prompt for an image generator. Reply with the English prompt only." },
      { role: 'user', content: text },
    ], maxTokens: 300 });
    return String(out || '').trim() || text;
  } catch {
    return text;
  }
}

export async function draw(text) {
  text = String(text || '').trim();
  if (!text) return toast(t('img.need'), true);
  if (I.busy) return;
  I.busy = true;
  I.started = Date.now();
  I.phase = 'translate';
  setControls();
  paintWork();
  I.tick = setInterval(() => {
    const e = $('img-elapsed');
    if (e) e.textContent = t('img.elapsed', { t: clock(Math.floor((Date.now() - I.started) / 1000)) });
  }, 1000);
  try {
    const prompt = await englishPrompt(text);
    I.phase = 'draw';
    paintWork();
    const r = await invoke('images_generate', { prompt, size: I.size });
    I.last = r.id;
    toast(t('img.done', { t: took(r.seconds || 0) }));
  } catch (e) {
    if (/image-cancelled/.test(String(e))) toast(t('img.cancelled'));
    else toast(errText(e), true);
  } finally {
    clearInterval(I.tick);
    I.busy = false;
    setControls();
    paintWork();
    if (document.querySelector('.page.images')) paintGallery();
  }
}

function setControls() {
  const b = $('img-draw');
  if (!b) return;
  b.disabled = I.busy;
  b.querySelector('span').textContent = I.busy ? t('img.busy') : t('img.draw');
}

// ---- gallery ----
const thumbs = new Map(); // id → data URL (pictures do not change)

async function thumb(id) {
  if (!thumbs.has(id)) thumbs.set(id, await invoke('images_get', { id }));
  return thumbs.get(id);
}

async function paintGallery() {
  const grid = $('img-grid');
  if (!grid) return;
  const list = await invoke('images_list');
  if (!list.length) {
    grid.replaceChildren(h('p', { class: 'empty', id: 'img-empty', text: t('img.empty') }));
    return;
  }
  grid.replaceChildren(...list.map((m) => {
    const img = h('img', { alt: m.prompt || '', loading: 'lazy' });
    thumb(m.id).then((u) => (img.src = u)).catch(() => {});
    const del = h('button', { class: 'btn-ghost', text: t('img.delete') });
    del.onclick = async () => {
      if (I.confirmDel !== m.id) {
        I.confirmDel = m.id;
        del.textContent = t('img.confirmDelete');
        return;
      }
      I.confirmDel = null;
      await invoke('images_delete', { id: m.id }).catch((e) => toast(errText(e), true));
      thumbs.delete(m.id);
      paintGallery();
    };
    const save = h('button', { class: 'btn btn-g btn-sm', text: t('img.save'), onclick: async () => {
      try {
        const r = await invoke('images_save', { id: m.id });
        if (r.saved) toast(t('img.saved'));
      } catch (e) {
        toast(errText(e), true);
      }
    } });
    const again = h('button', { class: 'btn-ghost', text: t('img.again'), onclick: () => {
      const ta = $('img-prompt');
      if (ta) {
        ta.value = m.prompt || '';
        ta.dispatchEvent(new Event('input'));
        ta.focus();
      }
    } });
    return h('figure', { class: `img-card${m.id === I.last ? ' new' : ''}`, 'data-id': m.id }, img,
      h('figcaption', {}, h('bdi', { class: 'pr', text: m.prompt || '' }), h('div', { class: 'mt' }, h('span', { class: 'n', text: (m.size || '').replace('x', '×') }), m.seconds != null ? h('span', { text: t('img.took', { t: took(m.seconds) }) }) : null)),
      h('div', { class: 'acts' }, save, again, del));
  }));
}

export async function showImages(main) {
  const st = await invoke('images_status');
  if (!I.size || !(st.sizes || []).includes(I.size)) I.size = st.size;
  const page = h('div', { class: 'page images' });
  page.append(h('div', { class: 'ph' }, h('h1', { text: t('img.title') }), h('p', { text: t('img.sub') })));
  if (!st.program || !st.models) {
    page.append(await setupCard());
  } else {
    const ta = h('textarea', { id: 'img-prompt', rows: '3', maxlength: '2000', placeholder: t('img.prompt') });
    // dir=auto on an empty box puts the Arabic hint on the left; the page's direction until something is typed.
    const setDir = () => (ta.value ? (ta.dir = 'auto') : ta.removeAttribute('dir'));
    ta.value = I.prompt;
    setDir();
    ta.oninput = () => {
      I.prompt = ta.value;
      setDir();
    };
    ta.onkeydown = (e) => {
      if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) draw(ta.value);
    };
    const seg = h('div', { class: 'seg', id: 'img-size' }, (st.sizes || []).map((s) => h('button', { class: s === I.size ? 'on' : '', 'data-size': s, title: s === st.size ? t('img.size.rec', { s: s.replace('x', '×') }) : null, onclick: () => {
      I.size = s;
      seg.querySelectorAll('button').forEach((b) => b.classList.toggle('on', b.dataset.size === s));
    } }, h('span', { class: 'n', text: s.replace('x', '×') }))));
    const tr = h('label', { class: 'img-tr' }, h('input', { type: 'checkbox', id: 'img-translate', checked: I.translate ? true : null, onchange: (e) => (I.translate = e.target.checked) }), h('span', { text: t('img.translate') }));
    const drawBtn = h('button', { class: 'btn btn-p', id: 'img-draw', onclick: () => draw(ta.value) }, svg(ICON_BRUSH), h('span', { text: t('img.draw') }));
    page.append(h('div', { class: 'img-compose' }, ta, h('div', { class: 'img-row' }, h('span', { class: 'lbl', text: t('img.size') }), seg, tr, h('span', { class: 'grow' }), drawBtn)));
    if (st.slow) page.append(slowCard(st));
    if (st.reused) page.append(h('p', { class: 'note', text: t('img.setup.reused') }));
    page.append(h('div', { class: 'img-prog', id: 'img-work', hidden: true }));
  }
  page.append(h('div', { class: 'sec' }, h('h2', { text: t('img.gallery') })));
  page.append(h('div', { class: 'img-grid', id: 'img-grid' }));
  main.replaceChildren(page);
  setControls();
  paintWork();
  paintGallery();
}

// The chat's composer: a button that draws what is written there.
onChatShown((tools) => {
  const b = h('button', { class: 'icon-btn', id: 'btn-image-gen', title: t('img.fromChat'), 'aria-label': t('img.fromChat') }, svg(ICON_BRUSH));
  b.onclick = async () => {
    const ta = $('composer');
    const text = ta ? ta.value.trim() : '';
    if (!text) return toast(t('img.need'), true);
    I.prompt = text;
    ta.value = '';
    ta.dispatchEvent(new Event('input'));
    await window.nakhla.go('images');
    const st = await invoke('images_status');
    if (st.program && st.models) draw(text);
  };
  tools.append(b);
});

// Test hooks (scripts/steps/images.js).
window.nakhlaImages = { draw, state: () => ({ busy: I.busy, phase: I.phase, last: I.last, size: I.size }),
  // The install card as a first-time user sees it (the test app has a stand-in drawing server).
  setupPreview: async () => {
    const page = h('div', { class: 'page images' }, h('div', { class: 'ph' }, h('h1', { text: t('img.title') }), h('p', { text: t('img.sub') })), await setupCard());
    $('main').replaceChildren(page);
  } };
