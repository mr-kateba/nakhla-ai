// Models, Engines and Settings pages.
import { invoke, listen, h, progress, toast } from './api.js';
import { t, size, errText, setLang } from './i18n.js';
import { deviceSettings } from './device.js';
import { applyTheme } from './theme.js';
import './prefs-i18n.js';

const $ = (id) => document.getElementById(id);
const P = { dl: {}, eng: null };
listen('model-progress', (s) => {
  P.dl[s.id] = s;
  if (document.querySelector('.page.models')) {
    if (s.state === 'done') showModels($('main'));
    else paintRow(s.id);
  }
});
listen('engine-state', (s) => {
  P.eng = s;
  if (document.querySelector('.page.engines')) paintEngineState();
});

const cssId = (id) => String(id).replace(/[^a-zA-Z0-9_-]/g, '_');

export async function showModels(main) {
  const s = await invoke('get_settings');
  const r = await invoke('models_overview', {});
  for (const d of r.downloads || []) P.dl[d.id] = d;
  const page = h('div', { class: 'page models' });
  const engName = { llamacpp: 'llama.cpp', magnitude: 'Magnitude', koboldcpp: 'KoboldCpp', ollama: 'Ollama', lmstudio: 'LM Studio' }[s.engine] || s.engine;
  page.append(h('div', { class: 'ph' }, h('h1', { text: t('models.title') }), h('p', { text: `${t('models.sub')} ${t('models.engine', { e: engName })}` })));
  const rows = h('div', { class: 'rows' });
  const models = (r.models || []).slice().sort((a, b) => Number(b.installed) - Number(a.installed) || Number(b.recommended) - Number(a.recommended));
  for (const m of models) {
    const meta = [m.size ? size(m.size) : null, m.fit ? t(`fit.${m.fit}`) : null, m.license, m.maker].filter(Boolean);
    const tags = [];
    if (m.recommended) tags.push(h('span', { class: 'tag strong', text: t('ob.model.rec') }));
    if (m.vision) tags.push(h('span', { class: 'tag', text: t('m.vision') }));
    const acts = h('div', { class: 'acts', id: `acts-${cssId(m.id)}` });
    const row = h('div', { class: 'mrow', id: `row-${cssId(m.id)}` }, h('div', {}, h('div', { class: 'nm' }, m.name, ...tags), m.note ? h('div', { class: 'ds', text: m.note }) : null, h('div', { class: 'mt' }, ...meta.map((x) => h('span', { text: x })))), acts);
    rows.append(row);
    row._m = m;
    row._s = s;
  }
  if (r.not_running) rows.append(h('p', { class: 'ds', text: t('ob.model.external.off') }));
  if (r.needs_engine) rows.append(h('p', { class: 'ds', text: t('chat.notready') }));
  page.append(rows);
  if ((r.files || []).length) {
    page.append(h('div', { class: 'sec' }, h('h2', { text: t('models.files') })));
    page.append(h('div', { class: 'rows' }, r.files.map((f) => h('div', { class: 'mrow' }, h('div', {}, h('div', { class: 'nm ltr', text: f.name }), h('div', { class: 'mt' }, h('span', { text: size(f.size) }), h('span', { class: 'ltr', text: f.path }))), h('div', { class: 'acts' }, useBtn(`file:${f.path}`, s))))));
  }
  main.replaceChildren(page);
  for (const m of models) paintRow(m.id);
}

function useBtn(id, s) {
  if (s.model === id) return h('span', { class: 'tag strong', text: t('m.inuse') });
  return h('button', { class: 'btn btn-g btn-sm', text: t('m.use'), onclick: async () => {
    await invoke('set_settings', { patch: { model: id } });
    invoke('engine_start', { model: id }).catch((e) => toast(errText(e), true));
    showModels($('main'));
  } });
}

function paintRow(id) {
  const row = $(`row-${cssId(id)}`);
  if (!row || !row._m) return;
  const m = row._m;
  const acts = $(`acts-${cssId(id)}`);
  acts.replaceChildren();
  row.querySelector('.prog')?.remove();
  if (m.installed) {
    acts.append(useBtn(m.id, row._s));
    return;
  }
  const d = P.dl[m.id];
  if (d && d.state === 'downloading') {
    row.append(progress(d.done, d.total, t('prog.of', { a: size(d.done), b: size(d.total) }), () => invoke('model_cancel', { id: m.id }), t('m.cancel')));
    return;
  }
  const s = row._s;
  if (s.engine === 'magnitude' || s.engine === 'ollama' || s.engine === 'lmstudio') return;
  acts.append(h('button', { class: 'btn btn-g btn-sm', text: d && d.state === 'paused' ? t('m.resume') : t('m.download'), onclick: () => invoke('model_download', { id: m.id }).catch((e) => toast(errText(e), true)) }));
  if (d && d.state === 'error') acts.prepend(h('span', { class: 'err', text: errText(d.error) }));
}

export async function showEngines(main) {
  const r = await invoke('engines_overview');
  const s = await invoke('get_settings');
  P.eng = r.state;
  const page = h('div', { class: 'page engines' });
  page.append(h('div', { class: 'ph' }, h('h1', { text: t('engines.title') }), h('p', { text: t('engines.sub') })));
  const rows = h('div', { class: 'rows' });
  for (const e of r.engines) {
    const i = e.info;
    const inUse = s.engine === i.id;
    const meta = [`${t('engines.license')}: ${i.license}`, i.managed ? `${t('engines.size')}: ${size(i.download_mb * 2 ** 20)}` : null, e.installed ? (i.managed ? t('eng.installed') : t('eng.found')) : i.managed ? null : t('eng.notfound')].filter(Boolean);
    const acts = h('div', { class: 'acts' });
    if (inUse) acts.append(h('span', { class: 'tag strong', text: t('engines.inuse') }));
    else
      acts.append(h('button', { class: 'btn btn-g btn-sm', text: t('engines.use'), onclick: async () => {
        await invoke('set_settings', { patch: { engine: i.id } });
        const st = await invoke('get_settings');
        if (i.id === 'magnitude' || i.id === 'ollama' || i.id === 'lmstudio') invoke('engine_start', { engine: i.id, model: '' });
        else if (st.model && !st.model.includes(':')) invoke('engine_start', {}).catch((err) => toast(errText(err), true));
        showEngines($('main'));
      } }));
    rows.append(h('div', { class: 'mrow' }, h('div', {}, h('div', { class: 'nm' }, i.name, e.recommended ? h('span', { class: 'tag', text: t('eng.recommended') }) : null), h('div', { class: 'ds', text: t(`eng.${i.id}.desc`) }), h('div', { class: 'mt' }, ...meta.map((x) => h('span', { text: x })))), acts));
  }
  page.append(rows, h('div', { id: 'eng-live' }));
  if (s.mode === 'advanced') page.append(h('div', { class: 'sec' }, h('h2', { text: t('engines.log') })), h('div', { class: 'logbox', id: 'eng-log', text: r.log || '—' }));
  main.replaceChildren(page);
  paintEngineState();
}

function paintEngineState() {
  const box = $('eng-live');
  if (!box) return;
  const s = P.eng || {};
  box.replaceChildren();
  if (!s.phase || s.phase === 'stopped') return;
  const label = `${s.engine} · ${t(`st.${s.phase}`)}${s.total ? ` · ${t('prog.of', { a: size(s.done), b: size(s.total) })}` : ''}`;
  const kids = [h('div', { class: 'mt', text: label })];
  if (s.phase === 'installing' || s.phase === 'starting') kids.push(progress(s.done || 0, s.total || 0, '', () => invoke('engine_stop'), t('engines.stop')));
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
  const upOut = h('span', { class: 'note', style: 'margin-inline-start:12px' });
  page.append(setting(t('settings.update'), null, h('div', {}, h('button', { class: 'btn btn-g', text: t('settings.update.check'), onclick: async () => {
    try {
      const u = await invoke('update_check');
      upOut.textContent = !u.enabled ? t('settings.update.off') : u.update ? t('settings.update.found', { v: u.update.version }) : t('settings.update.none');
    } catch (e) {
      upOut.textContent = errText(e);
    }
  } }), upOut)));
  page.append(h('div', { id: 'set-autoup' }, setting(t('up.auto'), t('up.auto.note'), seg([[false, t('settings.off')], [true, t('settings.on')]], s.auto_update_check, (v) => set({ auto_update_check: v })))));
  for (const f of settingsSections) page.append(...[].concat(await f(s)));
  page.append(await deviceSettings());
  main.replaceChildren(page);
}
