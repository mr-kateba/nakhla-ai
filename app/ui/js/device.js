// "جهازي" (Device): live readings (card, processor, memory, storage), short history charts,
// temperature alerts, the benchmark, and — for Settings — the local API and quick assistant rows.
import { invoke, listen, h, toast } from './api.js';
import { t, size, errText, getLang } from './i18n.js';
import { cssVar } from './theme.js';
import './prefs-i18n.js';

const $ = (id) => document.getElementById(id);
const GB = 2 ** 30;
const D = { info: null, hist: [], last: null, alerts: [], bench: { running: false, result: null, error: null }, list: [], watching: false };

const isOpen = () => Boolean(document.querySelector('.page.device'));
const nf = (v, d = 0) => (v == null || !Number.isFinite(v) ? null : new Intl.NumberFormat(getLang() === 'ar' ? 'ar-u-nu-latn' : 'en', { maximumFractionDigits: d, minimumFractionDigits: d }).format(v));

listen('device-sample', (s) => {
  if (!isOpen()) {
    if (D.watching) stopWatching();
    return;
  }
  push(s);
  paint();
});
listen('device-alerts', (a) => {
  D.alerts = a || [];
  if (isOpen()) paintAlerts();
});

function push(s) {
  D.last = s;
  D.hist.push(s);
  const cutoff = Date.now() - (D.info ? D.info.historySec : 300) * 1000;
  while (D.hist.length && D.hist[0].t < cutoff) D.hist.shift();
}

function stopWatching() {
  D.watching = false;
  invoke('device_stop', { client: 'device' }).catch(() => {});
  // A gap so the charts do not draw a line across the time nobody watched.
  D.hist.push({ t: Date.now(), gap: true });
}

export async function showDevice(main) {
  if (!D.bench.running) D.bench.error = null;
  D.info = D.info || (await invoke('device_info'));
  const page = h('div', { class: 'page device' });
  page.append(
    h('div', { class: 'ph dev-ph' },
      h('div', {}, h('h1', { text: t('dev.title') }), h('p', { text: t('dev.sub') })),
      h('div', { class: 'dev-ph-acts' },
        h('button', { class: 'btn btn-g', id: 'dev-report', title: t('dev.report.note'), text: t('dev.report'), onclick: exportReport }),
        h('button', { class: 'btn btn-p', id: 'dev-bench', text: t('dev.bench'), onclick: runBench }))),
    h('div', { id: 'dev-alerts' }),
    h('div', { id: 'dev-now', class: 'dev-now' }),
    h('div', { id: 'dev-bench-out' }),
    h('div', { id: 'dev-cards' }),
    h('div', { class: 'sec' }, h('h2', { text: t('dev.charts') })),
    h('div', { class: 'dev-charts', id: 'dev-charts' }),
    h('div', { id: 'dev-bench-list' }),
  );
  main.replaceChildren(page);
  D.watching = true;
  invoke('device_start', { client: 'device', intervalMs: 2000 }).catch(() => {});
  paint();
  paintBench();
  try {
    const r = await invoke('device_sample');
    D.alerts = r.alerts || [];
    if (isOpen()) {
      push(r.sample);
      paint();
    }
  } catch (e) {
    toast(errText(e), true);
  }
  D.list = await invoke('device_benchmarks').catch(() => []);
  if (isOpen()) paintBench();
}

// ---------- cards ----------

function card(label, value, { sub, level, why } = {}) {
  const missing = value == null;
  return h('div', { class: `stat${level ? ` st-${level}` : ''}` },
    h('div', { class: 'stat-l', text: label }),
    h('div', { class: `stat-v${missing ? ' na' : ''}` }, missing ? t('dev.na') : value),
    missing && why ? h('div', { class: 'stat-s', text: why }) : sub ? h('div', { class: 'stat-s' }, sub) : null);
}

const lvl = (v, warn, danger) => (v == null ? null : v >= danger ? 'bad' : v >= warn ? 'warn' : null);
// An Arabic unit (رمز/ث، ث) follows the number in the page's direction; inside the number's LTR
// span it read before the number. Latin units (%, °C, W, GB) stay inside.
const num = (v, unit = '', d = 0) => (nf(v, d) == null ? null
  : /[\u0600-\u06FF]/.test(unit) ? h('span', {}, h('bdi', { class: 'n', text: nf(v, d) }), unit)
  : h('span', { class: 'n', text: `${nf(v, d)}${unit}` }));
const ofGb = (used, total, d = 1) => h('span', {}, h('bdi', { class: 'n', text: `${nf(used / GB, d)} / ${nf(total / GB, d)}` }), ` ${t('size.gb', { n: '' }).trim()}`);

function paint() {
  if (!isOpen()) return;
  paintNow();
  paintCards();
  paintCharts();
  paintAlerts();
}

async function paintNow() {
  const st = await invoke('engine_state').catch(() => ({}));
  const box = $('dev-now');
  if (!box) return;
  const model = st.connection ? st.connection.model : t('dev.none');
  box.replaceChildren(
    h('span', { class: 'mt', text: t('dev.now') }),
    h('span', {}, `${t('dev.model')}: `, h('b', { class: 'ltr', text: model })),
    h('span', { class: 'dev-st' }, h('i', { class: `dot ${st.phase === 'ready' ? 'ok' : st.phase === 'error' ? 'bad' : st.phase && st.phase !== 'stopped' ? 'warn' : ''}` }), h('b', { text: t(`st.${st.phase || 'stopped'}`) })),
  );
  const b = $('dev-bench');
  if (b) b.disabled = D.bench.running;
}

function paintCards() {
  const box = $('dev-cards');
  const info = D.info;
  const s = D.last && !D.last.gap ? D.last : null;
  const why = s ? t('dev.why.card') : t('dev.why.wait');
  const sections = [];
  if (info.gpu) {
    const g = s && s.gpu;
    const th = info.thresholds || {};
    const vramPct = g && g.memUsed != null && g.memTotal ? (g.memUsed / g.memTotal) * 100 : null;
    const slow = g ? Object.entries(g.reasons || {}).filter(([k, v]) => v && k !== 'gpu_idle').map(([k]) => t(`dev.reason.${k}`)) : [];
    const srv = s && s.server;
    sections.push(section(t('dev.gpu'), h('div', { class: 'dev-sub' }, h('bdi', { class: 'ltr', text: info.gpu.name }), ` · ${t('dev.driver')} `, h('bdi', { class: 'n', text: info.gpu.driver }), ' · ', h('bdi', { class: 'ltr', text: `CUDA ${info.gpu.cuda}` })),
      h('div', { class: 'stats' },
        card(t('dev.usage'), g && num(g.util, '%'), { why }),
        card(t('dev.vram'), g && g.memUsed != null && g.memTotal != null ? ofGb(g.memUsed * 2 ** 20, g.memTotal * 2 ** 20) : null, { why, sub: vramPct != null ? t('dev.used', { n: nf(vramPct) }) : null, level: lvl(vramPct, 90, 97) }),
        card(t('dev.temp'), g && num(g.temp, '°C'), { why, level: lvl(g && g.temp, th.gpuTempWarn, th.gpuTempDanger), sub: info.gpu.limits && info.gpu.limits.maxOperating ? t('dev.maxtemp', { n: info.gpu.limits.maxOperating }) : null }),
        card(t('dev.power'), g && num(g.power, ' W'), { why, sub: g && g.powerLimit != null ? h('span', {}, `${t('dev.limit')} `, num(g.powerLimit, ' W')) : null }),
        card(t('dev.fan'), g && num(g.fan, '%'), { why }),
        card(t('dev.pstate'), g && g.pstate ? h('span', { class: 'n', text: g.pstate }) : null, { why }),
        card(t('dev.slowdown'), g ? (slow.length ? slow.join('، ') : t('dev.none')) : null, { why, level: g && Object.entries(g.reasons || {}).some(([k, v]) => v && /thermal/.test(k)) ? 'bad' : null }),
        card(t('dev.modelvram'), srv && srv.vramMB != null ? num(srv.vramMB / 1024, ' GB', 2) : null, { why: !srv ? t('dev.why.wait') : !srv.running ? t('dev.why.off') : t('dev.why.card') }),
      ),
      h('p', { class: 'dev-foot', text: t('dev.powernote') })));
  } else {
    sections.push(section(t('dev.gpu'), h('div', { class: 'dev-note', text: t('dev.nogpu') })));
  }
  const c = s && s.cpu;
  const lhmWhy = !c ? t('dev.why.wait') : t(`dev.lhm.${c.sensor || 'off'}`);
  sections.push(section(t('dev.cpu'), info.cpu.name ? h('div', { class: 'dev-sub' }, h('bdi', { class: 'ltr', text: info.cpu.name })) : null,
    h('div', { class: 'stats' },
      card(t('dev.usage'), c && num(c.total, '%'), { why: t('dev.why.wait') }),
      card(t('dev.threads'), info.cpu.threads ? num(info.cpu.threads) : null),
      card(t('dev.cputemp'), c && num(c.tempC, '°C'), { why: c ? t('dev.why.sensor') : lhmWhy }),
      card(t('dev.cpupower'), c && num(c.powerW, ' W'), { why: c ? t('dev.why.sensor') : lhmWhy }),
    ),
    c && (c.tempC == null || c.powerW == null) ? h('p', { class: 'dev-foot', text: lhmWhy }) : null));
  const r = s && s.ram;
  const ramPct = r ? (r.usedBytes / r.totalBytes) * 100 : null;
  const sto = s && s.storage;
  sections.push(section(t('dev.ram'), h('div', { class: 'stats' },
    card(t('dev.ramused'), r ? ofGb(r.usedBytes, r.totalBytes) : null, { why: t('dev.why.wait'), sub: ramPct != null ? t('dev.used', { n: nf(ramPct) }) : null, level: lvl(ramPct, 85, 95) }),
    card(t('dev.ramfree'), r ? h('span', { class: 'n', text: size(r.freeBytes) }) : null, { why: t('dev.why.wait') }),
    card(t('dev.disk'), sto && sto.freeBytes != null ? h('span', { class: 'n', text: size(sto.freeBytes) }) : null, { why: t('dev.why.wait'), sub: sto && sto.modelsDir ? h('span', { class: 'ltr path', title: sto.modelsDir, text: sto.modelsDir }) : null }),
  )));
  box.replaceChildren(...sections);
}

function section(title, ...kids) {
  return h('section', { class: 'dev-sec' }, h('h2', { text: title }), ...kids);
}

function paintAlerts() {
  const box = $('dev-alerts');
  if (!box) return;
  box.replaceChildren(...D.alerts.map((a) => h('div', { class: `dev-alert ${a.level === 'danger' ? 'bad' : 'warn'}`, text: t(`dev.alert.${a.code}`, { n: a.value != null ? Math.round(a.value) : '' }) })));
}

// ---------- charts ----------

const CH = [
  { key: 'util', label: 'dev.ch.util', max: () => 100, series: [['gpu', (s) => s.gpu && s.gpu.util], ['cpu', (s) => s.cpu && s.cpu.total]] },
  { key: 'temp', label: 'dev.ch.temp', max: () => 100, gpu: true, series: [['gpu', (s) => s.gpu && s.gpu.temp]] },
  { key: 'mem', label: 'dev.ch.mem', max: (i, s) => Math.max(i.gpu ? i.gpu.vramMB / 1024 : 0, s && s.ram ? s.ram.totalBytes / GB : 0) || 16, series: [['gpu', (s) => s.gpu && s.gpu.memUsed != null ? s.gpu.memUsed / 1024 : null], ['cpu', (s) => s.ram && s.ram.usedBytes / GB]] },
];
// Line colours follow the theme (yellow / grey on dark, ochre / grey on light).
const COLOR = { get gpu() { return cssVar('--chart-1') || '#F5C518'; }, get cpu() { return cssVar('--mut') || '#A6A6A0'; } };
window.addEventListener('nakhla:theme', () => {
  const box = $('dev-charts');
  if (!box) return;
  box.replaceChildren();
  paintCharts();
});

// "تصدير تقرير الجهاز": a JSON file the user picks (specifications, latest reading, last benchmark).
async function exportReport() {
  try {
    const r = await invoke('device_report', {});
    if (r) toast(t('dev.report.saved'));
  } catch (e) {
    toast(errText(e), true);
  }
}

function paintCharts() {
  const box = $('dev-charts');
  if (!box) return;
  if (!box.children.length) {
    for (const c of CH) {
      if (c.gpu && !D.info.gpu) continue;
      const legend = c.series.map(([k]) => h('span', { class: 'lg' }, h('i', { style: `background:${COLOR[k]}` }), t(c.key === 'mem' ? (k === 'gpu' ? 'dev.vram' : 'dev.s.ram') : k === 'gpu' ? 'dev.s.gpu' : 'dev.s.cpu')));
      box.append(h('div', { class: 'chart' }, h('div', { class: 'chart-h' }, h('span', { text: t(c.label) }), h('span', { class: 'lgs' }, legend)), h('canvas', { id: `ch-${c.key}` })));
    }
  }
  for (const c of CH) {
    const cv = $(`ch-${c.key}`);
    if (cv) draw(cv, c);
  }
}

function draw(cv, c) {
  const dpr = window.devicePixelRatio || 1;
  const w = cv.clientWidth;
  const hgt = cv.clientHeight;
  if (!w || !hgt) return;
  cv.width = w * dpr;
  cv.height = hgt * dpr;
  const g = cv.getContext('2d');
  g.scale(dpr, dpr);
  g.clearRect(0, 0, w, hgt);
  const max = c.max(D.info, D.last);
  const now = Date.now();
  // The window grows with the data (30 s at first) up to the full history, so a fresh page shows a line.
  const first = D.hist.find((s) => !s.gap);
  const span = Math.min(D.info.historySec * 1000, Math.max(30000, first ? now - first.t : 0));
  g.strokeStyle = cssVar('--line') || '#2B2B2F';
  g.lineWidth = 1;
  for (const f of [0.25, 0.5, 0.75]) {
    g.beginPath();
    g.moveTo(0, Math.round(hgt * f) + 0.5);
    g.lineTo(w, Math.round(hgt * f) + 0.5);
    g.stroke();
  }
  g.fillStyle = cssVar('--faint') || '#7A7A74';
  g.direction = 'ltr';
  g.textAlign = 'left';
  g.font = '10.5px Plex, Segoe UI, sans-serif';
  g.fillText(String(Math.round(max)), 4, 11);
  for (const [k, fn] of c.series) {
    if (k === 'gpu' && !D.info.gpu) continue;
    g.strokeStyle = COLOR[k];
    g.lineWidth = 1.6;
    g.beginPath();
    let pen = false;
    for (const s of D.hist) {
      const v = s.gap ? null : fn(s);
      if (v == null) {
        pen = false;
        continue;
      }
      // Time runs right to left in Arabic, as the page reads.
      const fx = 1 - (now - s.t) / span;
      if (fx < 0) continue;
      const x = getLang() === 'ar' ? w - fx * w : fx * w;
      const y = hgt - (Math.min(v, max) / max) * (hgt - 4) - 2;
      if (pen) g.lineTo(x, y);
      else g.moveTo(x, y);
      pen = true;
    }
    g.stroke();
  }
}

// ---------- benchmark ----------

async function runBench() {
  if (D.bench.running) return;
  const st = await invoke('engine_state');
  if (st.phase !== 'ready') {
    D.bench = { running: false, result: null, error: 'dev.bench.need' };
    return paintBench();
  }
  D.bench = { running: true, result: null, error: null };
  paintBench();
  try {
    D.bench = { running: false, result: await invoke('device_benchmark'), error: null };
    D.list = await invoke('device_benchmarks');
  } catch (e) {
    D.bench = { running: false, result: null, error: 'dev.bench.failed' };
  }
  if (isOpen()) paintBench();
}

function paintBench() {
  const out = $('dev-bench-out');
  if (!out) return;
  const b = $('dev-bench');
  if (b) b.disabled = D.bench.running;
  const r = D.bench.result;
  const item = (label, v) => h('div', { class: 'bench-i' }, h('span', { class: 'mt', text: label }), h('b', {}, v ?? t('dev.na')));
  out.replaceChildren(...[
    D.bench.running ? h('div', { class: 'bench' }, h('div', { class: 'bar ind', style: 'flex:1' }, h('i')), h('span', { text: t('dev.bench.running') })) : null,
    D.bench.error ? h('div', { class: 'dev-alert warn', text: t(D.bench.error) }) : null,
    r ? h('div', { class: 'bench' },
      item(t('dev.bench.gen'), num(r.genPerSecond, ` ${t('dev.tps')}`, 1)),
      item(t('dev.bench.prompt'), num(r.promptPerSecond, ` ${t('dev.tps')}`)),
      item(t('dev.bench.temp'), num(r.maxTempC, '°C')),
      item(t('dev.bench.power'), num(r.maxPowerW, ' W')),
      item(t('dev.bench.time'), num(r.seconds, ` ${t('dev.sec')}`, 1))) : null,
  ].filter(Boolean));
  const list = $('dev-bench-list');
  if (!list) return;
  list.replaceChildren();
  if (!D.list.length) return;
  const fmt = new Intl.DateTimeFormat(getLang() === 'ar' ? 'ar-u-nu-latn' : 'en', { dateStyle: 'medium', timeStyle: 'short' });
  list.append(h('div', { class: 'sec' }, h('h2', { text: t('dev.bench.last') })),
    h('div', { class: 'rows' }, D.list.slice(0, 8).map((x) => h('div', { class: 'mrow' },
      h('div', {}, h('div', { class: 'nm ltr', text: x.model || '—' }), h('div', { class: 'mt' }, h('span', { text: fmt.format(new Date(x.at)) }), h('span', { text: x.engine || '' }))),
      h('div', { class: 'acts' }, num(x.genPerSecond, ` ${t('dev.tps')}`, 1))))));
}

// ---------- Settings rows: local API + quick assistant ----------

function row(label, note, ...control) {
  return h('div', { class: 'set' }, h('div', {}, h('div', { class: 'lbl', text: label }), note ? h('div', { class: 'note', text: note }) : null), h('div', { class: 'set-c' }, ...control));
}

function onOff(value, onpick) {
  const box = h('div', { class: 'seg' });
  for (const [v, label] of [[false, t('settings.off')], [true, t('settings.on')]]) box.append(h('button', { class: v === value ? 'on' : '', text: label, onclick: () => onpick(v) }));
  return box;
}

/// Keys pressed in the shortcut box → "Ctrl+Alt+K" (the format the Rust side checks).
export function keyName(e) {
  const mods = [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', e.metaKey && 'Super'].filter(Boolean);
  let k = null;
  if (e.code === 'Space') k = 'Space';
  else if (/^Key[A-Z]$/.test(e.code)) k = e.code.slice(3);
  else if (/^Digit[0-9]$/.test(e.code)) k = e.code.slice(5);
  else if (/^F([1-9]|1[0-2])$/.test(e.code)) k = e.code;
  return k && mods.length ? [...mods, k].join('+') : null;
}

export async function deviceSettings() {
  const box = h('div', { id: 'dev-settings' });
  await paintDeviceSettings(box);
  return box;
}

async function paintDeviceSettings(box, apiOverride, quickOverride) {
  const api = apiOverride || (await invoke('api_status'));
  const q = quickOverride || (await invoke('quick_status'));
  const again = (a, qq) => paintDeviceSettings(box, a, qq);
  const kids = [h('div', { class: 'sec' }, h('h2', { text: t('quick.title') }))];
  kids.push(row(t('quick.enable'), t('quick.desc'), onOff(q.enabled, async (v) => {
    const r = await invoke('quick_set', { enabled: v });
    if (r.error) toast(errText(r.error), true);
    again(api, r);
  })));
  const keyBox = h('input', { type: 'text', class: 'key-in ltr', id: 'quick-key', value: q.key, readonly: true, 'aria-label': t('quick.key') });
  keyBox.addEventListener('focus', () => (keyBox.value = t('quick.press')));
  keyBox.addEventListener('blur', () => (keyBox.value = q.key));
  keyBox.addEventListener('keydown', async (e) => {
    e.preventDefault();
    if (e.key === 'Escape') return keyBox.blur();
    const k = keyName(e);
    if (!k) return;
    const r = await invoke('quick_set', { key: k });
    if (r.error) toast(errText(r.error), true);
    again(api, r);
  });
  kids.push(row(t('quick.key'), t('quick.keynote'), keyBox, q.enabled && !q.registered && !q.offscreen ? h('div', { class: 'err', text: t('err.quick-key-taken') }) : null));

  kids.push(h('div', { class: 'sec' }, h('h2', { text: t('api.title') })));
  kids.push(row(t('api.enable'), t('api.desc'), onOff(api.enabled, async (v) => again(await invoke('api_set_enabled', { on: v }), q))));
  if (api.error) kids.push(h('div', { class: 'err', text: errText(api.error) }));
  if (api.enabled) {
    const copy = (text) => h('button', { class: 'btn btn-g btn-sm', text: t('api.copy'), onclick: () => navigator.clipboard.writeText(text).then(() => toast(t('api.copied'))) });
    kids.push(row(t('api.url'), t('api.urlnote'), h('div', { class: 'api-line' }, h('code', { class: 'ltr', id: 'api-base', text: api.base }), copy(api.base)),
      h('div', { class: 'note' }, api.model ? h('span', {}, `${t('api.model')}: `, h('bdi', { class: 'ltr', text: api.model })) : t('api.nomodel'))));
    const keyText = h('code', { class: 'ltr', id: 'api-key', text: '•'.repeat(24) });
    let shown = false;
    const showBtn = h('button', { class: 'btn btn-g btn-sm', text: t('api.show'), onclick: () => {
      shown = !shown;
      keyText.textContent = shown ? api.key : '•'.repeat(24);
      showBtn.textContent = shown ? t('api.hide') : t('api.show');
    } });
    kids.push(row(t('api.key'), t('api.keynote'), h('div', { class: 'api-line' }, keyText, showBtn, copy(api.key), h('button', { class: 'btn btn-g btn-sm', text: t('api.newkey'), onclick: async () => {
      if (!confirm(t('api.newkey.confirm'))) return;
      again(await invoke('api_new_key'), q);
    } }))));
    const py = `from openai import OpenAI\nclient = OpenAI(base_url="${api.base}", api_key="YOUR_KEY")\nr = client.chat.completions.create(model="local", messages=[{"role": "user", "content": "${t('api.hello')}"}])\nprint(r.choices[0].message.content)`;
    kids.push(row(t('api.example'), t('api.examplenote'), h('pre', { class: 'logbox api-ex', text: py })));
  }
  box.replaceChildren(...kids);
}
