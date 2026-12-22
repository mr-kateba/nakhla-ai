// First run, in this order: language → engine → model → welcome with a short tour.
// Skippable, and opened again from Settings.
import { invoke, listen, h, svg, progress, toast } from './api.js';
import { t, setLang, getLang, size, errText } from './i18n.js';

const STEPS = ['lang', 'engine', 'model', 'start'];
const ob = { step: 0, engine: 'llamacpp', model: '', models: null, engines: null, hw: null, dl: {}, eng: null, showMore: false, tour: 0, poll: null, done: null };
const $ = (id) => document.getElementById(id);

export function openOnboarding(settings, onDone) {
  ob.done = onDone;
  ob.step = 0;
  ob.engine = settings.engine || 'llamacpp';
  ob.model = settings.model || '';
  $('shell').hidden = true;
  $('ob').hidden = false;
  render();
}

export const onboardingState = () => ({ step: STEPS[ob.step], engine: ob.engine, model: ob.model, dl: ob.dl, eng: ob.eng });

listen('model-progress', (s) => {
  ob.dl[s.id] = s;
  if (!$('ob').hidden && STEPS[ob.step] === 'model') paintModelProgress();
});
listen('engine-state', (s) => {
  ob.eng = s;
  if (!$('ob').hidden && STEPS[ob.step] === 'model') paintEngineLine();
});

function stepRail() {
  document.querySelectorAll('#ob-steps li').forEach((li, i) => {
    li.classList.toggle('on', i === ob.step);
    li.classList.toggle('done', i < ob.step);
  });
}

async function render() {
  clearInterval(ob.poll);
  stepRail();
  const body = $('ob-body');
  body.replaceChildren();
  $('ob-back').hidden = ob.step === 0;
  $('ob-next').textContent = STEPS[ob.step] === 'start' ? t('ob.start') : t('ob.next');
  $('ob-note').textContent = '';
  $('ob-skip').hidden = STEPS[ob.step] === 'start';
  const pane = h('div', { class: 'ob-pane' });
  body.append(pane);
  await ({ lang: paneLang, engine: paneEngine, model: paneModel, start: paneStart })[STEPS[ob.step]](pane);
  updateNext();
}

function choice({ sel, name, nameClass, desc, meta = [], tags = [], side, onclick, extra, disabled }) {
  return h(
    'button',
    { class: `choice${sel ? ' sel' : ''}`, onclick, disabled, 'aria-pressed': sel ? 'true' : 'false' },
    h('span', { class: 'radio' }),
    h('span', { class: 'ct' }, h('span', { class: `nm ${nameClass || ''}` }, name, ...tags, side ? h('span', { class: 'side-r' }, side) : null), desc ? h('span', { class: 'ds', text: desc }) : null, meta.length ? h('span', { class: 'mt' }, ...meta.map((m) => h('span', {}, m))) : null, extra || null),
  );
}

function paneLang(p) {
  p.append(h('h1', { 'data-t': 'ob.lang.title', text: t('ob.lang.title') }), h('p', { text: t('ob.lang.sub') }));
  const list = h('div', { class: 'choices lang-choice' });
  for (const [code, name, cls] of [['ar', 'العربية', ''], ['en', 'English', 'en']]) {
    list.append(
      choice({
        sel: getLang() === code,
        name,
        nameClass: cls,
        desc: code === 'ar' ? 'من اليمين إلى اليسار' : 'Left to right',
        onclick: async () => {
          setLang(code);
          await invoke('set_settings', { patch: { lang: code } });
          render();
        },
      }),
    );
  }
  p.append(list);
}

async function paneEngine(p) {
  p.append(h('h1', { text: t('ob.engine.title') }), h('p', { text: t('ob.engine.sub') }));
  ob.engines = await invoke('engines_overview');
  const row = (e) => {
    const i = e.info;
    const tags = [];
    if (e.recommended) tags.push(h('span', { class: 'tag strong', text: t('eng.recommended') }));
    let side = '';
    if (i.managed) side = e.installed ? t('eng.installed') : t('eng.download', { size: size(i.download_mb * 2 ** 20) });
    else side = e.installed ? t('eng.found') : t('eng.notfound');
    return choice({
      sel: ob.engine === i.id,
      name: i.name,
      desc: t(`eng.${i.id}.desc`),
      meta: [`${t('engines.license')}: ${i.license}`],
      tags,
      side,
      onclick: () => {
        if (ob.engine !== i.id) ob.model = '';
        ob.engine = i.id;
        render();
      },
    });
  };
  const managed = ob.engines.engines.filter((e) => e.info.managed);
  const other = ob.engines.engines.filter((e) => !e.info.managed);
  p.append(h('div', { class: 'choices' }, managed.map(row)));
  p.append(h('div', { class: 'group-h', text: t('ob.engine.other') }), h('div', { class: 'group-s', text: t('ob.engine.other.sub') }), h('div', { class: 'choices' }, other.map(row)));
}

function hwLine(hw) {
  const cell = (k, v) => h('div', {}, h('span', { text: t(k) }), h('b', { class: 'n' }, v));
  const gb = (mb) => size(mb * 2 ** 20);
  return h(
    'div',
    { class: 'hwline' },
    cell('hw.gpu', hw.gpu ? hw.gpu.name.replace(/^NVIDIA\s+/, '') : t('hw.nogpu')),
    hw.gpu ? cell('hw.vram', gb(hw.gpu.vram_mb)) : null,
    cell('hw.ram', gb(hw.ram_mb)),
    cell('hw.disk', gb(hw.disk_free_mb)),
  );
}

async function paneModel(p) {
  p.append(h('h1', { text: t('ob.model.title') }), h('p', { text: t('ob.model.sub') }));
  ob.hw = ob.hw || (await invoke('hardware'));
  p.append(hwLine(ob.hw), h('div', { id: 'ob-engline' }));
  const list = h('div', { id: 'ob-models' });
  p.append(list);
  if (ob.engine === 'magnitude') {
    // Magnitude chooses from its own list, so it starts first.
    const st = await invoke('engine_state');
    if (!(st.engine === 'magnitude' && ['ready', 'idle', 'starting', 'installing'].includes(st.phase))) await invoke('engine_start', { engine: 'magnitude', model: '' });
  }
  await loadModels();
  if (ob.engine === 'magnitude') ob.poll = setInterval(() => loadModels(true), 2500);
  paintEngineLine();
}

let loading = 0;
async function loadModels(polled = false) {
  // The timer never piles up questions on a slow engine; a click always gets the newest answer.
  if (polled === true && loading) return;
  if (!$('ob-models')) return;
  const engine = ob.engine;
  loading += 1;
  const r = await invoke('models_overview', { engine }).finally(() => (loading -= 1));
  const list = $('ob-models');
  if (!list || engine !== ob.engine) return;
  ob.models = r;
  for (const d of r.downloads || []) ob.dl[d.id] = ob.dl[d.id] || d;
  list.replaceChildren();
  if (r.needs_engine) {
    // Stopped with an error: the reason and a retry are above (paintEngineLine), nothing is being prepared.
    if (ob.eng && ob.eng.engine === ob.engine && ob.eng.phase === 'error') return;
    list.append(progress(0, 0, t('ob.model.engineprep')));
    return;
  }
  if (r.not_running) {
    list.append(h('p', { class: 'ds', text: t('ob.model.external.off') }), h('button', { class: 'btn btn-g', onclick: loadModels, text: t('ob.model.refresh') }));
    return;
  }
  if (r.preparing) list.append(h('div', { style: 'margin-bottom:18px' }, progress(r.preparing.done, r.preparing.total, t('models.preparing'))));
  const models = r.models || [];
  if (!ob.model || !models.some((m) => m.id === ob.model)) ob.model = models.find((m) => m.installed && m.id === r.recommended)?.id || r.recommended || models.find((m) => m.installed)?.id || models[0]?.id || '';
  const rec = models.find((m) => m.id === r.recommended);
  const rest = models.filter((m) => m !== rec && m.fit !== 'no');
  if (rec) list.append(h('div', { class: 'group-h', text: t('ob.model.rec') }), h('div', { class: 'choices' }, modelRow(rec)));
  const chosenElsewhere = rest.find((m) => m.id === ob.model);
  if (rest.length) {
    const more = ob.showMore || chosenElsewhere;
    if (more) list.append(h('div', { class: 'group-h', text: t('ob.model.more') }), h('div', { class: 'choices' }, rest.slice(0, 14).map(modelRow)));
    list.append(h('button', { class: 'btn-ghost more', onclick: () => ((ob.showMore = !more), loadModels()) }, svg(more ? '<path d="M6 15l6-6 6 6"/>' : '<path d="M6 9l6 6 6-6"/>'), h('span', { text: more ? t('ob.model.less') : t('ob.model.more') })));
  }
  updateNext();
}

function modelRow(m) {
  const sel = ob.model === m.id;
  const tags = [];
  if (m.vision) tags.push(h('span', { class: 'tag', text: t('m.vision') }));
  if (m.thinking) tags.push(h('span', { class: 'tag', text: t('m.thinking') }));
  const meta = [];
  if (m.size) meta.push(size(m.size));
  if (m.fit) meta.push(t(`fit.${m.fit}`));
  if (m.speed) meta.push(`~${m.speed} tok/s`);
  if (m.maker) meta.push(m.maker);
  const extra = sel ? h('div', { class: 'act', id: `act-${cssId(m.id)}` }) : null;
  const row = choice({ sel, name: m.name, desc: m.note || '', meta, tags, side: m.installed ? t('m.ready') : '', extra, onclick: (e) => {
    if (e.target.closest('.act')) return;
    ob.model = m.id;
    loadModels();
  } });
  if (sel) queueMicrotask(() => paintAction(m));
  return row;
}

const cssId = (id) => String(id).replace(/[^a-zA-Z0-9_-]/g, '_');

function magnitudeDl(m) {
  if (m.state === 'Downloading' || m.state === 'Acquiring' || (m.progress && !m.installed)) return { state: 'downloading', done: m.progress?.done || 0, total: m.progress?.total || m.size || 0 };
  return null;
}

function paintAction(m) {
  const box = document.getElementById(`act-${cssId(m.id)}`);
  if (!box) return;
  box.replaceChildren();
  if (m.installed) return;
  const d = ob.engine === 'magnitude' ? magnitudeDl(m) : ob.dl[m.id];
  if (d && d.state === 'downloading') {
    box.append(progress(d.done, d.total, t('prog.of', { a: size(d.done), b: size(d.total || m.size) }), (e) => {
      e.stopPropagation();
      invoke(ob.engine === 'magnitude' ? 'magnitude_cancel' : 'model_cancel', { id: m.id });
    }, t('m.cancel')));
    return;
  }
  if (d && d.state === 'done') return;
  const label = d && d.state === 'paused' ? t('m.resume') : t('m.download');
  const btn = h('button', { class: 'btn btn-g btn-sm', style: 'margin-top:12px', text: label, onclick: (e) => {
    e.stopPropagation();
    startDownload(m);
  } });
  box.append(btn);
  if (d && d.state === 'error') box.append(h('div', { class: 'err', text: t('m.err', { e: errText(d.error) }) }));
}

async function startDownload(m) {
  try {
    if (ob.engine === 'magnitude') {
      await invoke('magnitude_pull', { id: m.id });
      setTimeout(loadModels, 800);
    } else {
      ob.dl[m.id] = { id: m.id, state: 'downloading', done: 0, total: m.size };
      paintAction(m);
      await invoke('model_download', { id: m.id });
      // The engine downloads at the same time as the model.
      const st = await invoke('engine_state');
      if (st.phase !== 'installing') invoke('engine_install', { id: ob.engine });
    }
  } catch (e) {
    toast(errText(e), true);
  }
  updateNext();
}

function paintModelProgress() {
  const m = (ob.models?.models || []).find((x) => x.id === ob.model);
  const d = ob.dl[ob.model];
  if (m && d && d.state === 'done' && !m.installed) {
    loadModels();
    return;
  }
  if (m) paintAction(m);
  updateNext();
}

function paintEngineLine() {
  const box = document.getElementById('ob-engline');
  if (!box) return;
  box.replaceChildren();
  const s = ob.eng;
  if (s && s.engine === ob.engine && s.phase === 'installing' && ob.engine !== 'magnitude') {
    const name = (ob.engines?.engines || []).find((e) => e.info.id === ob.engine)?.info.name || ob.engine;
    box.append(h('div', { style: 'margin-bottom:18px' }, progress(s.done, s.total, `${name} · ${s.total ? t('prog.of', { a: size(s.done), b: size(s.total) }) : t('st.installing')}`)));
  } else if (s && s.engine === ob.engine && s.phase === 'error') {
    const again = h('button', { class: 'btn btn-g', id: 'ob-engretry', text: t('ob.engine.retry') });
    again.onclick = async () => {
      again.disabled = true;
      await invoke('engine_start', { engine: ob.engine, model: ob.engine === 'magnitude' ? '' : ob.model || '' }).catch((e) => toast(errText(e), true));
      if (ob.engine === 'magnitude') loadModels();
    };
    box.append(h('div', { class: 'err', style: 'margin-bottom:12px', text: errText(s.error) }), h('div', { style: 'margin-bottom:18px' }, again));
  }
}

function canContinue() {
  const step = STEPS[ob.step];
  if (step === 'model') {
    const m = (ob.models?.models || []).find((x) => x.id === ob.model);
    if (!m) return false;
    if (m.installed) return true;
    const d = ob.dl[m.id];
    return Boolean(d && (d.state === 'downloading' || d.state === 'done')) || (ob.engine === 'magnitude' && Boolean(magnitudeDl(m)));
  }
  return true;
}

function updateNext() {
  $('ob-next').disabled = !canContinue();
  const m = (ob.models?.models || []).find((x) => x.id === ob.model);
  $('ob-note').textContent = STEPS[ob.step] !== 'model' || !m || m.installed ? '' : canContinue() ? t('ob.bg') : t('ob.model.need');
}

const TOUR = [1, 2, 3, 4];
function tourArt(n) {
  const art = h('div', { class: 'tour-art' });
  if (n === 1) art.append(h('div', { class: 'ln m' }), h('div', { class: 'ln s' }), h('div', { class: 'box' }, h('span', { text: t('chat.ph') }), h('span', { class: 'k', text: 'Enter' })));
  if (n === 2) art.append(h('div', { class: 'ln m' }), h('div', { class: 'ln' }), h('div', {}, h('div', { class: 'ln s', style: 'display:inline-block;width:30%' }), h('span', { class: 'caret' })), h('div', { class: 'box' }, h('span', { text: t('chat.ph') }), h('span', { class: 'k', text: t('chat.stop') })));
  if (n === 3) art.append(...[t('nav.new'), t('chat.sug.2'), t('chat.sug.3')].map((x, i) => h('div', { class: i === 1 ? 'row on' : 'row' }, h('i'), h('span', { text: x }))));
  if (n === 4) art.append(...[t('nav.models'), t('nav.engines'), t('mode.advanced')].map((x, i) => h('div', { class: i === 0 ? 'row on' : 'row' }, h('i'), h('span', { text: x }))));
  return art;
}

function paneStart(p) {
  p.append(h('h1', { text: t('ob.welcome.title') }), h('p', { text: t('ob.welcome.sub') }));
  const list = h('div', { class: 'tour-list' });
  const view = h('div', { class: 'tour-view' });
  const paint = () => {
    list.replaceChildren(
      ...TOUR.map((n, i) => h('button', { class: i === ob.tour ? 'on' : '', onclick: () => ((ob.tour = i), paint()) }, h('b', { class: 'n', text: String(n) }), h('span', { text: t(`ob.tour.${n}.t`) }))),
    );
    const n = TOUR[ob.tour];
    const nav = h(
      'div',
      { style: 'display:flex;gap:8px' },
      ob.tour < TOUR.length - 1 ? h('button', { class: 'btn btn-g btn-sm', onclick: () => ((ob.tour += 1), paint()), text: t('ob.tour.next') }) : null,
    );
    view.replaceChildren(h('h2', { text: t(`ob.tour.${n}.t`) }), h('p', { text: t(`ob.tour.${n}.b`) }), tourArt(n), nav);
  };
  paint();
  p.append(h('div', { class: 'tour' }, list, view));
}

async function finish() {
  await invoke('set_settings', { patch: { onboarded: true, engine: ob.engine, model: ob.model } });
  clearInterval(ob.poll);
  $('ob').hidden = true;
  $('shell').hidden = false;
  // Start now when the model is on disk; otherwise main.js starts it when its download ends.
  const st = await invoke('engine_state');
  if (ob.model && !(st.phase === 'ready' && st.connection && st.connection.model_id === ob.model)) {
    await invoke('engine_start', { engine: ob.engine, model: ob.model }).catch((e) => {
      if (!String(e).includes('model-missing')) toast(errText(e), true);
    });
  }
  ob.done && ob.done();
}

export function wireOnboarding() {
  $('ob-next').addEventListener('click', async () => {
    const step = STEPS[ob.step];
    if (step === 'engine') await invoke('set_settings', { patch: { engine: ob.engine } });
    if (step === 'model') await invoke('set_settings', { patch: { engine: ob.engine, model: ob.model } });
    if (step === 'start') return finish();
    ob.step += 1;
    ob.tour = 0;
    render();
  });
  $('ob-back').addEventListener('click', () => {
    ob.step = Math.max(0, ob.step - 1);
    render();
  });
  $('ob-skip').addEventListener('click', finish);
}

// Test hooks (drive.js).
export const obTest = {
  pickEngine: (id) => ((ob.engine = id), (ob.model = ''), render()),
  pickModel: (id) => ((ob.model = id), loadModels()),
  next: () => $('ob-next').click(),
  toStart: () => (($('shell').hidden = true), ($('ob').hidden = false), (ob.step = 3), (ob.tour = 0), render()),
  download: () => {
    const m = (ob.models?.models || []).find((x) => x.id === ob.model);
    return m && startDownload(m);
  },
};
