// Models, Engines and Settings pages.
import { updateSetting } from './update.js';
import { invoke, listen, h, progress, toast } from './api.js';
import { t, size, errText, setLang } from './i18n.js';
import { deviceSettings } from './device.js';
import { applyTheme } from './theme.js';
import './prefs-i18n.js';

const $ = (id) => document.getElementById(id);
const P = { dl: {}, eng: null, poll: 0 };
const NAMES = { llamacpp: 'llama.cpp', magnitude: 'Magnitude', koboldcpp: 'KoboldCpp', ollama: 'Ollama', lmstudio: 'LM Studio' };
const GGUF = ['llamacpp', 'koboldcpp']; // these two run the same model files
const BUSY = ['installing', 'starting'];
listen('model-progress', (s) => {
  P.dl[s.id] = s;
  if (document.querySelector('.page.models')) {
    if (s.state === 'done') showModels($('main'));
    else paintRow(s.id);
  }
});
listen('engine-state', async (s) => {
  const before = P.eng || {};
  P.eng = { ...s, connection: before.connection };
  const changed = before.phase !== s.phase || before.engine !== s.engine || before.model_id !== s.model_id;
  // The event has no connection: ask for it, so "running" names the model that really runs.
  if (changed) P.eng = await invoke('engine_state').catch(() => s);
  if (document.querySelector('.page.engines')) changed ? showEngines($('main')) : paintEngineState();
  if (changed && document.querySelector('.page.models')) showModels($('main'));
});

const cssId = (id) => String(id).replace(/[^a-zA-Z0-9_-]/g, '_');
const onPage = (p) => window.nakhla.page() === p;
const start = (args = {}) => invoke('engine_start', args).catch((e) => toast(errText(e), true));

/// The page's title at once, while its content is being read.
function opening(main, cls, title, sub) {
  if (document.querySelector(`.page.${cls}`)) return;
  main.replaceChildren(h('div', { class: `page ${cls}` }, h('div', { class: 'ph' }, h('h1', { text: title }), h('p', { text: sub })), progress(0, 0, t('page.reading'))));
}

let modelsRun = 0;
export async function showModels(main) {
  const run = ++modelsRun;
  clearTimeout(P.poll);
  opening(main, 'models', t('models.title'), t('models.sub'));
  let s, r;
  try {
    [s, r, P.eng] = await Promise.all([invoke('get_settings'), invoke('models_overview', {}), invoke('engine_state')]);
  } catch (e) {
    toast(errText(e), true);
    return;
  }
  // Another page was opened meanwhile, or this one was asked for again.
  if (run !== modelsRun || !onPage('models')) return;
  for (const d of r.downloads || []) P.dl[d.id] = d;
  const old = document.querySelector('.page.models');
  const scroll = old ? old.scrollTop : 0;
  const page = h('div', { class: 'page models' });
  page.append(h('div', { class: 'ph' }, h('h1', { text: t('models.title') }), h('p', { text: `${t('models.sub')} ${t('models.engine', { e: NAMES[s.engine] || s.engine })}` })));
  const rows = h('div', { class: 'rows' });
  const models = (r.models || []).slice().sort((a, b) => Number(b.installed) - Number(a.installed) || Number(b.recommended) - Number(a.recommended));
  for (const m of models) {
    const meta = [m.size ? size(m.size) : null, m.fit ? t(`fit.${m.fit}`) : null, m.license, m.maker].filter(Boolean);
    const tags = [];
    if (m.recommended) tags.push(h('span', { class: 'tag strong', text: t('ob.model.rec') }));
    if (m.vision) tags.push(h('span', { class: 'tag', text: t('m.vision') }));
    const where = m.installed ? h('span', { class: 'here', text: t('m.ready') }) : h('span', { class: 'where', text: t('m.nothere') });
    const acts = h('div', { class: 'acts', id: `acts-${cssId(m.id)}` });
    const row = h('div', { class: 'mrow', id: `row-${cssId(m.id)}` }, h('div', {}, h('div', { class: 'nm' }, m.name, ...tags), m.note ? h('div', { class: 'ds', text: m.note }) : null, h('div', { class: 'mt' }, where, ...meta.map((x) => h('span', { text: x })))), acts);
    rows.append(row);
    row._m = m;
    row._s = s;
  }
  const eng = P.eng || {};
  if (r.not_running) rows.append(h('p', { class: 'ds', text: t('ob.model.external.off') }));
  if (r.needs_engine) {
    // Magnitude lists its models only while it runs.
    if (BUSY.includes(eng.phase)) rows.append(progress(eng.done || 0, eng.total || 0, t('ob.model.engineprep')));
    else rows.append(h('p', { class: 'ds', text: eng.phase === 'error' ? errText(eng.error) : t('models.needsengine', { e: NAMES[s.engine] }) }), h('button', { class: 'btn btn-p', id: 'models-start', style: 'margin-top:14px', text: t('engines.start'), onclick: () => start({ engine: s.engine, model: '' }) }));
  }
  if (r.preparing) rows.prepend(progress(r.preparing.done, r.preparing.total, t('models.preparing')));
  else if (r.error) rows.append(h('p', { class: 'err', text: errText(r.error) }));
  page.append(rows);
  if ((r.files || []).length) {
    page.append(h('div', { class: 'sec' }, h('h2', { text: t('models.files') })));
    page.append(h('div', { class: 'rows' }, r.files.map((f) => h('div', { class: 'mrow' }, h('div', {}, h('div', { class: 'nm ltr', text: f.name }), h('div', { class: 'mt' }, h('span', { text: size(f.size) }), h('span', { class: 'ltr', text: f.path }))), h('div', { class: 'acts' }, useBtn(`file:${f.path}`, s))))));
  }
  main.replaceChildren(page);
  page.scrollTop = scroll;
  for (const m of models) paintRow(m.id);
  // Magnitude tells nothing by itself: look again while it measures the card or downloads.
  if (r.preparing || models.some((m) => pulling(m))) P.poll = setTimeout(() => onPage('models') && showModels(main), 2500);
}

const pulling = (m) => (!m.installed && (m.state === 'Downloading' || m.state === 'Acquiring' || m.progress) ? { done: m.progress?.done || 0, total: m.progress?.total || m.size || 0 } : null);

function useBtn(id, s) {
  const e = P.eng || {};
  const chosen = s.model === id;
  // "Running" only for the model the engine has in memory now, not for a choice in the settings.
  if (chosen && e.phase === 'ready' && e.connection && e.connection.model_id === id) return h('span', { class: 'tag strong', text: t('m.running') });
  if (chosen && BUSY.includes(e.phase) && e.model_id === id) return h('span', { class: 'tag', text: t(`st.${e.phase}`) });
  return h('button', { class: `btn ${chosen ? 'btn-p' : 'btn-g'} btn-sm`, text: chosen ? t('engines.start') : t('m.use'), onclick: async () => {
    await invoke('set_settings', { patch: { model: id } });
    await start({ model: id });
    showModels($('main'));
  } });
}

function paintRow(id) {
  const row = $(`row-${cssId(id)}`);
  if (!row || !row._m) return;
  const m = row._m;
  const s = row._s;
  const acts = $(`acts-${cssId(id)}`);
  acts.replaceChildren();
  row.querySelector('.prog')?.remove();
  if (m.installed) {
    acts.append(useBtn(m.id, s));
    return;
  }
  const own = s.engine === 'magnitude';
  if (!own && !GGUF.includes(s.engine)) return;
  const d = own ? null : P.dl[m.id];
  const now = own ? pulling(m) : d && d.state === 'downloading' ? d : null;
  if (row.querySelector('.where')) row.querySelector('.where').textContent = t(now ? 'm.getting' : 'm.nothere');
  if (now) {
    row.append(progress(now.done, now.total, t('prog.of', { a: size(now.done), b: size(now.total) }), async () => {
      await invoke(own ? 'magnitude_cancel' : 'model_cancel', { id: m.id }).catch((e) => toast(errText(e), true));
      if (own) showModels($('main'));
    }, t('m.cancel')));
    return;
  }
  const btn = h('button', { class: 'btn btn-g btn-sm', text: d && d.state === 'paused' ? t('m.resume') : t('m.download'), onclick: async () => {
    btn.disabled = true;
    await invoke(own ? 'magnitude_pull' : 'model_download', { id: m.id }).catch((e) => toast(errText(e), true));
    if (own) showModels($('main'));
  } });
  acts.append(btn);
  if (d && d.state === 'error') acts.prepend(h('span', { class: 'err', text: errText(d.error) }));
}

/// Changes the engine. A model of the old engine means nothing to one with its own list; coming
/// back to the shared files, a model that is on this computer is taken.
async function useEngine(id, s) {
  let model = GGUF.includes(id) && GGUF.includes(s.engine) ? s.model : '';
  if (!model && GGUF.includes(id)) {
    const r = await invoke('models_overview', { engine: id });
    const here = (r.models || []).filter((m) => m.installed);
    model = (here.find((m) => m.recommended) || here.sort((a, b) => b.size - a.size)[0] || {}).id || '';
  }
  await invoke('set_settings', { patch: { engine: id, model } });
  await start({ engine: id, model });
  if (onPage('engines')) showEngines($('main'));
}

/// What the engine in use is really doing, and the one button that fits it.
function engineActs(e, s, st) {
  const i = e.info;
  if (s.engine !== i.id) return [h('button', { class: 'btn btn-g btn-sm', text: t(i.managed && !e.installed ? 'engines.getuse' : 'engines.use'), onclick: (ev) => ((ev.target.disabled = true), useEngine(i.id, s).catch((err) => toast(errText(err), true))) })];
  const mine = st.engine === i.id ? st.phase : 'stopped';
  const stop = h('button', { class: 'btn btn-g btn-sm', text: t('engines.stop'), onclick: () => invoke('engine_stop') });
  if (mine === 'ready' || mine === 'idle') return [h('span', { class: 'tag strong', text: t(mine === 'ready' ? 'engines.running' : 'engines.nomodel') }), stop];
  if (BUSY.includes(mine)) return [h('span', { class: 'tag', text: t(`st.${mine}`) })];
  const here = !i.managed || e.installed;
  return [here ? h('span', { class: 'mt', text: t('engines.off') }) : null, h('button', { class: 'btn btn-p btn-sm', id: 'eng-go', text: t(here ? 'engines.start' : 'engines.install'), onclick: () => start() })];
}

let enginesRun = 0;
export async function showEngines(main) {
  const run = ++enginesRun;
  opening(main, 'engines', t('engines.title'), t('engines.sub'));
  let r, s, st;
  try {
    [r, s, st] = await Promise.all([invoke('engines_overview'), invoke('get_settings'), invoke('engine_state')]);
  } catch (e) {
    toast(errText(e), true);
    return;
  }
  if (run !== enginesRun || !onPage('engines')) return;
  P.eng = st;
  const old = document.querySelector('.page.engines');
  const scroll = old ? old.scrollTop : 0;
  const page = h('div', { class: 'page engines' });
  page.append(h('div', { class: 'ph' }, h('h1', { text: t('engines.title') }), h('p', { text: t('engines.sub') })));
  const rows = h('div', { class: 'rows' });
  for (const e of r.engines) {
    const i = e.info;
    const where = i.managed ? t(e.installed ? 'eng.installed' : 'engines.notinstalled') : t(e.installed ? 'eng.found' : 'eng.notfound');
    const meta = [where, `${t('engines.license')}: ${i.license}`, i.managed && !e.installed ? `${t('engines.size')}: ${size(i.download_mb * 2 ** 20)}` : null].filter(Boolean);
    rows.append(h('div', { class: `mrow${s.engine === i.id ? ' chosen' : ''}`, 'data-eng': i.id }, h('div', {}, h('div', { class: 'nm' }, i.name, s.engine === i.id ? h('span', { class: 'tag strong', text: t('engines.chosen') }) : null, e.recommended ? h('span', { class: 'tag', text: t('eng.recommended') }) : null), h('div', { class: 'ds', text: t(`eng.${i.id}.desc`) }), h('div', { class: 'mt' }, ...meta.map((x) => h('span', { text: x })))), h('div', { class: 'acts' }, engineActs(e, s, st))));
  }
  page.append(rows, h('div', { id: 'eng-live' }));
  if (s.mode === 'advanced') page.append(h('div', { class: 'sec' }, h('h2', { text: t('engines.log') })), h('div', { class: 'logbox', id: 'eng-log', text: r.log || '—' }));
  main.replaceChildren(page);
  page.scrollTop = scroll;
  paintEngineState();
}

function paintEngineState() {
  const box = $('eng-live');
  if (!box) return;
  const s = P.eng || {};
  box.replaceChildren();
  if (!BUSY.includes(s.phase) && s.phase !== 'error') return;
  const label = `${NAMES[s.engine] || s.engine} · ${t(`st.${s.phase}`)}${s.total ? ` · ${t('prog.of', { a: size(s.done), b: size(s.total) })}` : ''}`;
  const kids = [h('div', { class: 'mt', text: label })];
  if (BUSY.includes(s.phase)) kids.push(progress(s.done || 0, s.total || 0, '', () => invoke('engine_stop'), t('engines.stop')));
  if (s.phase === 'error') kids.push(h('div', { class: 'err', text: errText(s.error) }));
  box.append(h('div', { style: 'margin-top:20px' }, kids));
}

// Other modules add their own sections to the settings page (memory, personas, backup…).
const settingsSections = [];
export const addSettingsSection = (f) => settingsSections.push(f);

export function setting(label, note, control) {
  return h('div', { class: 'set' }, h('div', {}, h('div', { class: 'lbl', text: label }), note ? h('div', { class: 'note', text: note }) : null), h('div', {}, control));
}

function seg(options, value, onpick) {
  const box = h('div', { class: 'seg' });
  for (const [v, label] of options) box.append(h('button', { class: v === value ? 'on' : '', text: label, onclick: () => onpick(v) }));
  return box;
}

export async function showSettings(main, { reopenOnboarding, applyMode }) {
  const s = await invoke('get_settings');
  const info = await invoke('app_info');
  const mig = await invoke('migrate_status');
  const page = h('div', { class: 'page settings' });
  page.append(h('div', { class: 'ph' }, h('h1', { text: t('settings.title') }), h('p', { text: t('settings.version', { v: `\u2066${info.version}\u2069` }) })));
  const set = async (patch) => {
    await invoke('set_settings', { patch });
    showSettings(main, { reopenOnboarding, applyMode });
  };
  page.append(
    setting(t('settings.lang'), null, seg([['ar', 'العربية'], ['en', 'English']], s.lang, async (v) => {
      setLang(v);
      await set({ lang: v });
      window.nakhla.relabel();
    })),
    setting(t('settings.mode'), t('settings.mode.note'), seg([['simple', t('mode.simple')], ['advanced', t('mode.advanced')]], s.mode, async (v) => {
      await set({ mode: v });
      applyMode(v);
    })),
    h('div', { id: 'set-theme' }, setting(t('theme.title'), t('theme.note'), seg([['dark', t('theme.dark')], ['light', t('theme.light')], ['system', t('theme.system')]], s.theme, async (v) => {
      applyTheme(v);
      await set({ theme: v });
    }))),
  );
  page.append(setting(t('settings.thinking'), t('settings.thinking.note'), seg([[false, t('settings.off')], [true, t('settings.on')]], s.thinking, (v) => set({ thinking: v }))));
  // Voice: the spoken language for the microphone, its model, and who reads replies aloud.
  page.append(setting(t('settings.voiceLang'), t('settings.voiceLang.note'), seg([['ui', t('settings.voiceLang.ui')], ['ar', 'العربية'], ['en', 'English'], ['auto', t('settings.voiceLang.auto')]], s.voice_lang, (v) => set({ voice_lang: v }))));
  if (s.mode === 'advanced') page.append(setting(t('settings.voiceModel'), t('settings.voiceModel.note'), seg([['small', t('settings.voiceModel.small')], ['turbo', t('settings.voiceModel.turbo')]], s.voice_model, (v) => set({ voice_model: v }))));
  page.append(setting(t('settings.tts'), t('settings.tts.note'), seg([['auto', t('settings.tts.auto')], ['nakhla', t('settings.tts.nakhla')], ['windows', t('settings.tts.windows')]], s.tts_engine, (v) => set({ tts_engine: v }))));
  const prompt = h('textarea', {}, s.system_prompt);
  prompt.addEventListener('change', () => invoke('set_settings', { patch: { system_prompt: prompt.value } }));
  page.append(setting(t('settings.prompt'), t('settings.prompt.note'), prompt));
  if (s.mode === 'advanced') {
    const ctx = h('select', { onchange: (e) => set({ context_size: Number(e.target.value) }) }, ...[4096, 8192, 16384, 32768, 65536, 131072].map((n) => h('option', { value: n, selected: n === s.context_size ? true : null, text: n.toLocaleString('en') })));
    const kv = h('select', { onchange: (e) => set({ kv_cache: e.target.value }) }, ...['f16', 'q8_0', 'q4_0'].map((n) => h('option', { value: n, selected: n === s.kv_cache ? true : null, text: n })));
    const temp = h('select', { onchange: (e) => set({ temperature: e.target.value === '' ? null : Number(e.target.value) }) }, h('option', { value: '', text: t('settings.temp.auto') }), ...[0.2, 0.5, 0.7, 1.0, 1.3].map((n) => h('option', { value: n, selected: s.temperature != null && Math.abs(s.temperature - n) < 0.01 ? true : null, text: String(n) })));
    page.append(setting(t('settings.ctx'), null, ctx), setting(t('settings.kv'), null, kv), setting(t('settings.temp'), null, temp));
    // Engine start options (llama.cpp): applied by restarting a running engine.
    const engineSet = async (patch) => {
      await invoke('set_settings', { patch });
      const st = await invoke('engine_state');
      if (st.phase === 'ready' && st.engine === 'llamacpp') {
        toast(t('perf.restart'));
        invoke('engine_start', {}).catch((e) => toast(errText(e), true));
      } else toast(t('perf.later'));
      showSettings(main, { reopenOnboarding, applyMode });
    };
    const idle = h('select', { id: 'set-idle', onchange: (e) => engineSet({ idle_unload_min: Number(e.target.value) }) }, ...[0, 5, 15, 30, 60].map((n) => h('option', { value: n, selected: n === s.idle_unload_min ? true : null, text: n === 0 ? t('perf.idle.never') : n === 5 ? t('perf.idle.after5') : t('perf.idle.after', { n }) })));
    page.append(
      h('div', { id: 'set-spec' }, setting(t('perf.spec'), t('perf.spec.note'), seg([['off', t('perf.spec.off')], ['ngram', t('perf.spec.ngram')]], s.speculative, (v) => engineSet({ speculative: v })))),
      setting(t('perf.idle'), t('perf.idle.note'), idle),
    );
  }
  page.append(setting(t('settings.tour'), null, h('button', { class: 'btn btn-g', text: t('settings.tour.open'), onclick: reopenOnboarding })));
  const sum = mig.summary || {};
  const migText = mig.done ? t('settings.migrate.done', { c: sum.chats ?? 0, m: sum.models ?? 0, from: sum.from || '' }) : mig.source ? '' : t('settings.migrate.none');
  page.append(setting(t('settings.migrate'), migText, mig.source && !mig.done ? h('button', { class: 'btn btn-g', text: t('settings.migrate.run'), onclick: async () => {
    try {
      await invoke('migrate_run');
      showSettings(main, { reopenOnboarding, applyMode });
      window.nakhla.refreshChats();
    } catch (e) {
      toast(errText(e), true);
    }
  } }) : h('span')));
  page.append(setting(t('settings.update'), null, updateSetting()));
  page.append(h('div', { id: 'set-autoup' }, setting(t('up.auto'), t('up.auto.note'), seg([[false, t('settings.off')], [true, t('settings.on')]], s.auto_update_check, (v) => set({ auto_update_check: v })))));
  for (const f of settingsSections) page.append(...[].concat(await f(s)));
  page.append(await deviceSettings());
  main.replaceChildren(page);
}
