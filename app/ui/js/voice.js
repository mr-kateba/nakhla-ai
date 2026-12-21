// Voice in the chat (ported from the Electron app):
// - microphone button: records, whisper.cpp on this computer turns it into text in the box;
// - "read aloud" under each reply: the app's own Arabic voice (Piper) or a Windows voice;
// - translate button: a Word or PDF file translated whole by the running model into a new Word file.
import { invoke, listen, h, svg, ICON, toast } from './api.js';
import { t, errText } from './i18n.js';
import { onChatShown, addMessageAction } from './chat.js';
import { pdfText } from './docs.js';

const V = { rec: null, busy: false, speaking: null, session: null, job: null };
const $ = (id) => document.getElementById(id);

// ---- a panel above the composer for consent, progress and choices ----
function panel(...kids) {
  let box = $('speech-panel');
  if (!box) return;
  box.replaceChildren();
  if (kids.length) box.append(h('div', { class: 'banner sp' }, ...kids));
}
const iso = (s) => `\u2068${s}\u2069`; // a file name keeps its own direction inside the sentence
const note = (text) => h('span', { class: 'grow', text });
// A thin bar (moving when the total is unknown).
const progress = (done, total) => h('div', { class: total > 0 ? 'bar' : 'bar ind' }, h('i', { style: total > 0 ? `width:${Math.min(100, (done / total) * 100).toFixed(1)}%` : null }));

function ask(text, okText) {
  return new Promise((resolve) => {
    panel(note(text), h('button', { class: 'btn btn-g btn-sm', id: 'sp-no', text: t('sp.cancel'), onclick: () => (panel(), resolve(false)) }), h('button', { class: 'btn btn-p btn-sm', id: 'sp-ok', text: okText, onclick: () => (panel(), resolve(true)) }));
  });
}

const mb = (n) => Math.max(1, Math.round(n / 2 ** 20));

async function install(cmd, event, cancelCmd, label) {
  const off = await listen(event, (p) => panel(note(label(p)), progress(p.done, p.total), h('button', { class: 'btn btn-g btn-sm', text: t('sp.cancel'), onclick: () => invoke(cancelCmd) })));
  panel(note(label({ stage: '', done: 0, total: 0 })), progress(0, 0));
  try {
    await invoke(cmd);
    panel();
    return true;
  } catch (e) {
    panel();
    if (!/cancel/i.test(String(e))) toast(errText(e), true);
    return false;
  } finally {
    off();
  }
}

// ---- microphone ----
async function startRecording() {
  const stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } });
  const recorder = new MediaRecorder(stream);
  const chunks = [];
  recorder.ondataavailable = (e) => e.data.size && chunks.push(e.data);
  recorder.start();
  return {
    async stop() {
      const done = new Promise((resolve) => (recorder.onstop = resolve));
      recorder.stop();
      await done;
      stream.getTracks().forEach((x) => x.stop());
      return toWav(await new Blob(chunks).arrayBuffer());
    },
  };
}

// Any audio the page can decode -> 16 kHz mono 16-bit WAV (what whisper.cpp reads without ffmpeg).
export async function toWav(encoded) {
  const ctx = new AudioContext();
  const decoded = await ctx.decodeAudioData(encoded);
  ctx.close();
  const rate = 16000;
  const offline = new OfflineAudioContext(1, Math.max(1, Math.ceil(decoded.duration * rate)), rate);
  const src = offline.createBufferSource();
  src.buffer = decoded;
  src.connect(offline.destination);
  src.start();
  const pcm = (await offline.startRendering()).getChannelData(0);
  const out = new DataView(new ArrayBuffer(44 + pcm.length * 2));
  const str = (o, s) => [...s].forEach((c, i) => out.setUint8(o + i, c.charCodeAt(0)));
  str(0, 'RIFF');
  out.setUint32(4, 36 + pcm.length * 2, true);
  str(8, 'WAVE');
  str(12, 'fmt ');
  out.setUint32(16, 16, true);
  out.setUint16(20, 1, true);
  out.setUint16(22, 1, true);
  out.setUint32(24, rate, true);
  out.setUint32(28, rate * 2, true);
  out.setUint16(32, 2, true);
  out.setUint16(34, 16, true);
  str(36, 'data');
  out.setUint32(40, pcm.length * 2, true);
  for (let i = 0; i < pcm.length; i++) out.setInt16(44 + i * 2, Math.max(-1, Math.min(1, pcm[i])) * 0x7fff, true);
  return { wav: new Uint8Array(out.buffer), seconds: decoded.duration };
}

export const transcribe = (wav, opts = {}) => invoke('voice_transcribe', wav, { headers: opts.segments ? { 'x-segments': '1' } : {} });

function insertText(text) {
  const ta = $('composer');
  if (!ta) return;
  const at = ta.selectionStart ?? ta.value.length;
  const before = ta.value.slice(0, at);
  ta.value = `${before}${before && !/\s$/.test(before) ? ' ' : ''}${text}${ta.value.slice(at)}`;
  ta.dispatchEvent(new Event('input'));
  ta.focus();
}

function paintMic() {
  const b = $('btn-mic');
  if (!b) return;
  const on = Boolean(V.rec);
  b.classList.toggle('rec', on);
  b.setAttribute('aria-pressed', String(on));
  b.title = on ? t('mic.stop') : t('mic.start');
  b.setAttribute('aria-label', b.title);
}

async function micClick() {
  if (V.busy) return;
  if (V.rec) {
    const rec = V.rec;
    V.rec = null;
    paintMic();
    V.busy = true;
    panel(note(t('mic.converting')), progress(0, 0));
    try {
      const { wav, seconds } = await rec.stop();
      if (seconds < 0.4) return panel();
      const text = await transcribe(wav);
      panel();
      if (!text) toast(t('mic.nothing'));
      else insertText(text);
    } catch (e) {
      panel();
      toast(errText(e), true);
    } finally {
      V.busy = false;
    }
    return;
  }
  const st = await invoke('voice_status');
  if (!st.program || !st.model) {
    if (!(await ask(t(st.modelKind === 'turbo' ? 'mic.install.turbo' : 'mic.install'), t('sp.download')))) return;
    V.busy = true;
    const ok = await install('voice_install', 'voice-progress', 'voice_cancel', (p) => t(p.stage === 'model' ? 'mic.dl.model' : 'mic.dl.program', { a: mb(p.done || 0), b: mb(p.total || 0) }));
    V.busy = false;
    if (!ok) return;
  }
  try {
    V.rec = await startRecording();
  } catch {
    return toast(t('mic.denied'), true);
  }
  paintMic();
  panel(h('span', { class: 'rec-dot' }), note(t('mic.recording')));
}

// ---- reading aloud ----
function plain(markdown) {
  return String(markdown || '')
    .replace(/<think>[\s\S]*?<\/think>/g, ' ')
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/`([^`]*)`/g, '$1')
    .replace(/!\[[^\]]*\]\([^)]*\)/g, ' ')
    .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/^#{1,6}\s+/gm, '')
    .replace(/[*_~>|#]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

// Pieces of about `max` characters, cut after a sentence where possible, so the first piece is
// spoken while the next one is being made.
export function pieces(text, max = 350) {
  const out = [];
  let rest = text;
  while (rest.length > max) {
    const part = rest.slice(0, max);
    const cut = Math.max(part.lastIndexOf('. '), part.lastIndexOf('؟ '), part.lastIndexOf('? '), part.lastIndexOf('! '), part.lastIndexOf('، '), part.lastIndexOf('؛ '));
    const at = cut > max * 0.4 ? cut + 1 : part.lastIndexOf(' ') > 0 ? part.lastIndexOf(' ') : max;
    out.push(rest.slice(0, at).trim());
    rest = rest.slice(at).trim();
  }
  if (rest) out.push(rest);
  return out;
}

const isArabic = (s) => (s.match(/[\u0600-\u06FF]/g) || []).length > (s.match(/[A-Za-z]/g) || []).length;

function windowsVoices() {
  return new Promise((resolve) => {
    const list = speechSynthesis.getVoices();
    if (list.length) return resolve(list);
    const done = () => resolve(speechSynthesis.getVoices());
    speechSynthesis.addEventListener('voiceschanged', done, { once: true });
    setTimeout(done, 1500);
  });
}

function paintSpeak(b, on) {
  if (!b) return;
  b.classList.toggle('on', on);
  b.title = on ? t('tts.stop') : t('tts.read');
  b.setAttribute('aria-label', b.title);
}

export function stopSpeaking() {
  speechSynthesis.cancel();
  if (V.session) {
    V.session.stopped = true;
    try {
      if (V.session.source) V.session.source.stop();
    } catch {}
    V.session.ctx.close().catch(() => {});
    V.session = null;
  }
  paintSpeak(V.speaking, false);
  V.speaking = null;
}

const ended = (b) => {
  if (V.speaking === b) {
    V.speaking = null;
    paintSpeak(b, false);
  }
};

async function speakWindows(clean, arabic, b) {
  const list = await windowsVoices();
  const voice = arabic ? list.find((v) => /^ar\b/i.test(v.lang)) : list.find((v) => v.default) || list[0];
  if (!voice) return false;
  const u = new SpeechSynthesisUtterance(clean);
  u.voice = voice;
  u.lang = voice.lang;
  u.onend = u.onerror = () => ended(b);
  V.speaking = b;
  paintSpeak(b, true);
  speechSynthesis.speak(u);
  return true;
}

// The app's voice: each piece is made in Rust (WAV) and played with Web Audio, one after another.
async function speakOwn(clean, b) {
  const ctx = new AudioContext();
  const me = { ctx, source: null, stopped: false, played: 0 };
  V.session = me;
  V.speaking = b;
  paintSpeak(b, true);
  const parts = pieces(clean);
  let next = invoke('tts_synth', { text: parts[0] });
  try {
    for (let i = 0; i < parts.length; i++) {
      const buf = await next;
      if (me.stopped) return;
      if (i + 1 < parts.length) next = invoke('tts_synth', { text: parts[i + 1] });
      if (!buf || !buf.byteLength) continue;
      const audio = await ctx.decodeAudioData(buf.slice(0));
      if (me.stopped) return;
      await new Promise((resolve) => {
        const source = ctx.createBufferSource();
        source.buffer = audio;
        source.connect(ctx.destination);
        source.onended = resolve;
        me.source = source;
        me.played += 1;
        source.start();
      });
      if (me.stopped) return;
    }
  } catch (e) {
    toast(errText(e), true);
  }
  if (V.session === me) {
    V.session = null;
    ctx.close().catch(() => {});
  }
  ended(b);
}

export async function speak(text, b) {
  if (V.speaking === b) return stopSpeaking();
  stopSpeaking();
  const clean = plain(text);
  if (!clean) return;
  const arabic = isArabic(clean);
  const [s, tts] = await Promise.all([invoke('get_settings'), invoke('tts_status')]);
  const engine = s.tts_engine || 'auto';
  if (engine !== 'windows' && tts.installed && (engine === 'nakhla' || arabic)) return speakOwn(clean, b);
  if (engine !== 'nakhla' && (await speakWindows(clean, arabic, b))) return;
  if (engine === 'windows') return toast(t(arabic ? 'tts.noArabic' : 'tts.noVoice'), true);
  // Offer the app's own voice (downloaded once).
  let size = '';
  try {
    size = String(mb((await invoke('tts_plan')).bytes));
  } catch {}
  if (!(await ask(t('tts.offer', { n: size || '~80' }), t('sp.download')))) return;
  if (await install('tts_install', 'tts-progress', 'tts_cancel', (p) => t('tts.dl', { a: mb(p.done || 0), b: mb(p.total || 0) }))) speakOwn(clean, b);
}

addMessageAction((m) => {
  const b = h('button', { class: 'msg-act speak', title: t('tts.read'), 'aria-label': t('tts.read') }, svg(ICON.speaker));
  b.onclick = () => speak(m.content, b);
  return b;
});

// ---- translating a whole file ----
export const LANGS = [
  ['ar', 'العربية', 'Arabic'], ['en', 'English', 'English'], ['fr', 'Français', 'French'], ['es', 'Español', 'Spanish'],
  ['de', 'Deutsch', 'German'], ['it', 'Italiano', 'Italian'], ['tr', 'Türkçe', 'Turkish'], ['ru', 'Русский', 'Russian'],
  ['zh', '中文', 'Chinese (Simplified)'], ['fa', 'فارسی', 'Persian'], ['ur', 'اردو', 'Urdu'],
];
const BATCH_CHARS = 1800;
const BATCH_UNITS = 25;

function batches(units) {
  const out = [];
  let cur = [];
  let n = 0;
  units.forEach((text, i) => {
    if (cur.length && (n + text.length > BATCH_CHARS || cur.length >= BATCH_UNITS)) {
      out.push(cur);
      cur = [];
      n = 0;
    }
    cur.push(i);
    n += text.length;
  });
  if (cur.length) out.push(cur);
  return out;
}

// A small model sometimes gives the text back in its own language: Arabic left in an answer for
// another language, or no Arabic at all in an answer for Arabic.
const arabicShare = (s) => { const l = s.match(/\p{L}/gu) || []; return l.length ? l.filter((c) => /[\u0600-\u06FF]/.test(c)).length / l.length : null; };
export function untranslated(src, res, lang) {
  if (!res || !res.trim()) return true;
  const a = arabicShare(res);
  if (a == null || arabicShare(src) == null) return false;
  return lang === 'Arabic' ? isArabic(src) ? false : a < 0.2 : isArabic(src) && a > 0.5;
}

// Pieces sent in batches, each marked ⟦n⟧; a piece missing from the answer, or left untranslated,
// is translated alone (twice at most).
export async function translateUnits(units, lang, onProgress = () => {}, job = { stopped: false }) {
  const out = new Array(units.length).fill('');
  const system = `You are a professional translator. Translate every segment into ${lang}. Each segment starts with a marker such as ⟦3⟧. Write every marker exactly once, in the same order, each followed only by the translation of its segment. Keep numbers, names, links, code and line structure. Do not add notes or explanations.`;
  let done = 0;
  for (const group of batches(units)) {
    if (job.stopped) throw new Error('cancelled');
    const size = group.reduce((s, i) => s + units[i].length, 0);
    let answer = '';
    try {
      answer = await invoke('llm_complete', { messages: [{ role: 'system', content: system }, { role: 'user', content: group.map((i) => `⟦${i + 1}⟧ ${units[i]}`).join('\n') }], maxTokens: Math.min(6000, 400 + size * 2) });
    } catch (e) {
      if (job.stopped || /engine-not-ready/.test(String(e))) throw e;
    }
    // Small models sometimes close a marker wrongly (⟦2⟨, ⟦2]): it still splits. Only ⟦ opens one,
    // so the document's own [2] stays text.
    const MARK = '⟦\\s*(\\d+)\\s*(?:⟧|⟨|〛|\\]|\\))';
    for (const m of answer.matchAll(new RegExp(`${MARK}([\\s\\S]*?)(?=${MARK.replace('(\\d+)', '\\d+')}|$)`, 'g'))) {
      const i = Number(m[1]) - 1;
      if (group.includes(i) && !out[i]) out[i] = m[2].trim();
    }
    // A small model can also shift the markers (one piece's translation under the next marker): if
    // two different pieces got the same text, the whole batch goes piece by piece; a piece whose
    // length is far from its own goes alone.
    const seen = new Map();
    for (const i of group) if (out[i]) seen.set(out[i], [...(seen.get(out[i]) || []), i]);
    const shifted = group.filter((i) => out[i]).length < group.length
      || group.some((i) => out[i] && seen.get(out[i]).some((j) => j !== i && units[j].trim() !== units[i].trim()));
    for (const i of group) {
      if (!out[i]) continue;
      const r = out[i].length / Math.max(1, units[i].length);
      if (shifted || (units[i].length >= 8 && (r > 3 || r < 0.25))) out[i] = '';
    }
    for (const i of group) {
      for (let k = 0; k < 2 && untranslated(units[i], out[i], lang); k++) {
        if (job.stopped) throw new Error('cancelled');
        try {
          const ask = k === 0 ? units[i] : `Translate into ${lang}:\n\n${units[i]}`;
          out[i] = await invoke('llm_complete', { messages: [{ role: 'system', content: `You are a professional translator. Translate the user's text into ${lang}. Output only the ${lang} translation, never the original text.` }, { role: 'user', content: ask }], maxTokens: Math.min(4000, 300 + units[i].length * 2) });
        } catch (e) {
          if (job.stopped) throw e;
          break;
        }
      }
      if (!out[i] || !out[i].trim()) out[i] = units[i];
    }
    done += group.length;
    onProgress(done, units.length);
  }
  return out;
}

export function defaultTarget(units) {
  return isArabic(units.slice(0, 40).join(' ')) ? 'en' : 'ar';
}

async function parseFile(file) {
  const name = String(file.name || '').slice(0, 200);
  const lower = name.toLowerCase();
  if (!file.size) throw new Error('file-empty');
  if (file.size > 50 * 1024 * 1024) throw new Error('file-too-big');
  const buf = await file.arrayBuffer();
  if (lower.endsWith('.docx')) return invoke('translate_parse_docx', new Uint8Array(buf), { headers: { 'x-name': encodeURIComponent(name) } });
  if (lower.endsWith('.pdf')) return invoke('translate_parse_pdf', { name, pages: (await pdfText(buf)).pageTexts });
  throw new Error('file-unsupported');
}

export async function translateFile(file, pick = null) {
  if (V.job) return;
  const job = { stopped: false };
  V.job = job;
  try {
    panel(note(t('tr.reading', { f: iso(file.name) })), progress(0, 0));
    const parsed = await parseFile(file);
    const target = pick || (await chooseLang(parsed, file.name));
    if (!target) return panel();
    const conn = await invoke('engine_state');
    if (conn.phase !== 'ready') throw new Error('engine-not-ready');
    const lang = LANGS.find((x) => x[0] === target);
    const stop = h('button', { class: 'btn btn-g btn-sm', text: t('tr.stop'), onclick: () => ((job.stopped = true), invoke('llm_cancel')) });
    const show = (d, n) => panel(note(t('tr.progress', { f: iso(file.name), p: Math.floor((d / n) * 100) })), progress(d, n), stop);
    show(0, parsed.units.length);
    const list = await translateUnits(parsed.units, lang[2], show, job);
    panel(note(t('tr.saving')), progress(0, 0));
    const r = await invoke('translate_build', { id: parsed.id, translations: list, lang: target, suffix: lang[1] });
    panel();
    if (r.saved) {
      // The result stays above the box (file name + "show in folder"); nothing opens by itself.
      const name = String(r.path).split(/[\\/]/).pop();
      const shown = h('button', { class: 'btn btn-p btn-sm', id: 'tr-reveal', text: t('tr.show'), onclick: () => invoke('translate_reveal', { path: r.path }).catch((e) => toast(errText(e), true)) });
      const close = h('button', { class: 'btn btn-g btn-sm', text: t('tr.close'), onclick: () => panel() });
      panel(note(t('tr.done', { f: iso(name) })), shown, close);
    }
    return r;
  } catch (e) {
    panel();
    toast(job.stopped ? t('tr.stopped') : errText(e.message || e), !job.stopped);
  } finally {
    V.job = null;
  }
}

function chooseLang(parsed, name) {
  return new Promise((resolve) => {
    const sel = h('select', { id: 'tr-lang', class: 'sp-sel' }, ...LANGS.map(([v, label]) => h('option', { value: v, text: label, selected: v === defaultTarget(parsed.units) ? true : null })));
    const text = t(parsed.kind === 'docx' ? 'tr.docx' : 'tr.pdf', { f: iso(name), n: parsed.units.length });
    panel(note(text), sel, h('button', { class: 'btn btn-g btn-sm', text: t('sp.cancel'), onclick: () => resolve(null) }), h('button', { class: 'btn btn-p btn-sm', id: 'tr-start', text: t('tr.start'), onclick: () => resolve(sel.value) }));
  });
}

onChatShown((tools) => {
  const comp = tools.closest('.composer');
  if (comp && !$('speech-panel')) comp.prepend(h('div', { id: 'speech-panel', class: 'speech-panel' }));
  const mic = h('button', { class: 'icon-btn', id: 'btn-mic', onclick: micClick }, svg(ICON.mic));
  const input = h('input', { type: 'file', id: 'tr-input', hidden: true, accept: '.docx,.pdf' });
  input.addEventListener('change', () => {
    if (input.files[0]) translateFile(input.files[0]);
    input.value = '';
  });
  const tr = h('button', { class: 'icon-btn', id: 'btn-translate', title: t('tr.button'), 'aria-label': t('tr.button'), onclick: () => input.click() }, svg(ICON.translate));
  tools.append(mic, tr, input);
  V.rec = null;
  paintMic();
});

// Test hooks (scripts/steps/voice.js).
window.nakhlaSpeech = { transcribe, toWav, speak, stopSpeaking, translateFile, translateUnits, pieces, state: () => ({ speaking: Boolean(V.speaking), played: V.session ? V.session.played : 0, recording: Boolean(V.rec), busy: V.busy }) };
