// Voice input, read aloud and file translation, real: Nakhla's voice (Piper) is downloaded and speaks
// Arabic, whisper.cpp (the Electron app's program and models, read only) turns that speech back into
// text, the microphone button is fed the same speech through WebView2's fake capture device (from the
// second run on), and a Word file is translated by the small chat model. Sound is muted.
// Run: NAKHLA_AI_CDP_PORT=9247 NAKHLA_AI_TEST_DATA=D:/Tests/nakhla-ai/voice node scripts/drive.js <out> voice
const fs = require('fs');
const path = require('path');
const zlib = require('zlib');
const { until, ramOk, wait } = require('../lib.js');

const REAL = 'D:/Tests/nakhla-ai/real'; // engine and model downloaded by the main test run (copied / read only)
const SENTENCE = 'مرحبا، اسمي سالم وأعيش في مدينة طرابلس.';

// A tiny .docx (stored zip): two paragraphs, a table cell and a header.
function crc32(buf) {
  let c = ~0;
  for (const b of buf) {
    c ^= b;
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return ~c >>> 0;
}
function zip(files) {
  const parts = [];
  const central = [];
  let off = 0;
  for (const [name, text] of files) {
    const n = Buffer.from(name);
    const d = Buffer.from(text);
    const crc = crc32(d);
    const h = Buffer.alloc(30);
    h.writeUInt32LE(0x04034b50, 0); h.writeUInt16LE(20, 4); h.writeUInt32LE(crc, 14); h.writeUInt32LE(d.length, 18); h.writeUInt32LE(d.length, 22); h.writeUInt16LE(n.length, 26);
    parts.push(h, n, d);
    const c = Buffer.alloc(46);
    c.writeUInt32LE(0x02014b50, 0); c.writeUInt16LE(20, 4); c.writeUInt16LE(20, 6); c.writeUInt32LE(crc, 16); c.writeUInt32LE(d.length, 20); c.writeUInt32LE(d.length, 24); c.writeUInt16LE(n.length, 28); c.writeUInt32LE(off, 42);
    central.push(c, n);
    off += 30 + n.length + d.length;
  }
  const cd = Buffer.concat(central);
  const e = Buffer.alloc(22);
  e.writeUInt32LE(0x06054b50, 0); e.writeUInt16LE(files.length, 8); e.writeUInt16LE(files.length, 10); e.writeUInt32LE(cd.length, 12); e.writeUInt32LE(off, 16);
  return Buffer.concat([...parts, cd, e]);
}
function unzipEntry(buf, want) {
  for (let i = buf.length - 22; i >= 0; i--) {
    if (buf.readUInt32LE(i) !== 0x06054b50) continue;
    let p = buf.readUInt32LE(i + 16);
    for (let k = 0; k < buf.readUInt16LE(i + 10); k++) {
      const method = buf.readUInt16LE(p + 10); const size = buf.readUInt32LE(p + 20); const nl = buf.readUInt16LE(p + 28); const el = buf.readUInt16LE(p + 30); const cl = buf.readUInt16LE(p + 32); const lo = buf.readUInt32LE(p + 42);
      const name = buf.toString('utf8', p + 46, p + 46 + nl);
      if (name === want) {
        const start = lo + 30 + buf.readUInt16LE(lo + 26) + buf.readUInt16LE(lo + 28);
        const raw = buf.subarray(start, start + buf.readUInt32LE(p + 20)); // compressed size
        return (method === 8 ? zlib.inflateRawSync(raw) : raw.subarray(0, size)).toString('utf8');
      }
      p += 46 + nl + el + cl;
    }
  }
  return null;
}
const W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"';
const para = (t) => `<w:p><w:r><w:t xml:space="preserve">${t}</w:t></w:r></w:p>`;
const DOCX = zip([
  ['[Content_Types].xml', '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>'],
  ['_rels/.rels', '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>'],
  ['word/document.xml', `<?xml version="1.0" encoding="UTF-8"?><w:document ${W}><w:body>${para('التقرير السنوي')}${para('زرعنا ثلاثين نخلة في المزرعة هذا العام.')}<w:tbl><w:tr><w:tc>${para('الماء')}</w:tc></w:tr></w:tbl><w:sectPr/></w:body></w:document>`],
]);

module.exports = async ({ page, shot, check, ui, ev, log, data }) => {
  const S = (fn, arg) => ev(fn, arg);
  await ev(() => window.nakhla.skipSetup());
  await ui.call('set_settings', { patch: { engine: 'llamacpp', model: 'qwen3.5-0.8b', model_dirs: [path.join(REAL, 'models')] } });
  await ev(() => window.nakhla.go('chat'));
  check(await S(() => Boolean(document.getElementById('btn-mic') && document.getElementById('btn-translate'))), 'microphone and translate buttons in the composer');

  // ---- whisper: the Electron app's program and model are found ----
  const vs = await ui.call('voice_status');
  log('voice_status', JSON.stringify(vs));
  check(vs.program && vs.model, 'whisper program and model present (Electron app folder, read only)');
  check(vs.lang === 'ar', 'spoken language is Arabic with the Arabic interface');

  // ---- read aloud: a saved reply, the offer, the download, the reading ----
  const chatId = 'voice-test-1';
  await ui.call('chat_save', { chat: { id: chatId, title: 'اختبار الصوت', messages: [{ role: 'user', content: 'عرّف بنفسك' }, { role: 'assistant', content: `**${SENTENCE}** أنا نخلة، مساعدك على جهازك.` }] } });
  await ev(() => window.nakhla.refreshChats());
  await page.click('#chat-list .ci');
  await page.waitForSelector('.msg.assistant .msg-act.speak');
  await ui.call('set_settings', { patch: { tts_engine: 'nakhla' } });
  const ttsBefore = await ui.call('tts_status');
  await page.click('.msg.assistant .msg-act.speak');
  if (!ttsBefore.installed) {
    await page.waitForSelector('#sp-ok', { timeout: 30000 });
    await shot('voice-ar-tts-offer');
    await page.click('#sp-ok');
    await wait(3000);
    await shot('voice-ar-tts-downloading');
    for (let i = 0; i < 900 && !(await ui.call('tts_status')).installed; i++) {
      await wait(1000);
      const msg = await S(() => [...document.querySelectorAll('.toast.bad')].map((e) => e.textContent).join(' | '));
      if (msg) { log('install error:', msg); break; }
    }
  }
  check((await ui.call('tts_status')).installed, 'Nakhla voice (Piper + ar_JO voice) installed, SHA-256 checked');
  let played = 0;
  for (let i = 0; i < 120 && !played; i++) { played = (await S(() => window.nakhlaSpeech.state().played)); await wait(500); }
  check(played >= 1, 'reply is read aloud (audio piece played)');
  check(await S(() => document.querySelector('.msg-act.speak').classList.contains('on')), 'read button shows it is reading');
  await shot('voice-ar-reading');
  await S(() => window.nakhlaSpeech.stopSpeaking());
  check(!(await S(() => window.nakhlaSpeech.state().speaking)), 'second press / stop ends the reading');

  // ---- speech -> text, on the voice made above ----
  const synth = await S(async (text) => {
    const buf = await window.nakhla.invoke('tts_synth', { text });
    const bytes = buf.byteLength;
    const head = String.fromCharCode(...new Uint8Array(buf.slice(0, 4)));
    const { wav, seconds } = await window.nakhlaSpeech.toWav(buf);
    let s = '';
    for (let i = 0; i < wav.length; i += 0x8000) s += String.fromCharCode(...wav.subarray(i, i + 0x8000));
    return { head, bytes, seconds, b64: btoa(s) };
  }, SENTENCE);
  check(synth.head === 'RIFF' && synth.seconds > 1, `Piper made ${synth.seconds.toFixed(1)} s of WAV (${synth.bytes} bytes)`);
  fs.writeFileSync(path.join(data, 'speech.wav'), Buffer.from(synth.b64, 'base64'));
  const fx = path.join(data, 'fixtures');
  fs.mkdirSync(fx, { recursive: true });
  const docx = path.join(fx, 'تقرير.docx');
  fs.writeFileSync(docx, DOCX);

  // ---- screens that need no model: translate choice (ar/en) and settings ----
  await ev(() => window.nakhla.go('chat'));
  await page.click('#chat-list .ci');
  await wait(800); // the chat repaints its composer; a file chosen before that lands in the old one
  await page.setInputFiles('#tr-input', docx);
  await page.waitForSelector('#tr-lang', { timeout: 30000 });
  check((await S(() => document.getElementById('tr-lang').value)) === 'en', 'Arabic file: English is the suggested target');
  await shot('voice-ar-translate-choose');
  await page.click('#speech-panel .btn-g');
  await ui.call('set_settings', { patch: { lang: 'en' } });
  await ev(() => window.nakhla.relabel());
  await ev(() => window.nakhla.go('chat'));
  await page.click('#chat-list .ci');
  await wait(800); // the chat repaints its composer; a file chosen before that lands in the old one
  await page.setInputFiles('#tr-input', docx);
  await page.waitForSelector('#tr-lang', { timeout: 30000 });
  await shot('voice-en-translate-choose');
  await page.click('#speech-panel .btn-g');
  await ui.call('set_settings', { patch: { mode: 'advanced' } });
  await ev(() => window.nakhla.go('settings'));
  await shot('voice-en-settings');
  await ui.call('set_settings', { patch: { lang: 'ar' } });
  await ev(() => window.nakhla.relabel());
  await ev(() => window.nakhla.go('settings'));
  await shot('voice-ar-settings');
  await ev(() => window.nakhla.go('chat'));
  if (!(await ramOk(log, check))) return;
  const t0 = Date.now();
  const heard = await S((b64) => { const bin = atob(b64); const u = new Uint8Array(bin.length); for (let i = 0; i < bin.length; i++) u[i] = bin.charCodeAt(i); return window.nakhlaSpeech.transcribe(u); }, synth.b64);
  log('whisper heard:', heard, `(${Date.now() - t0} ms)`);
  check(/طرابلس/.test(heard) && /سالم/.test(heard), 'whisper turns the Arabic speech back into the same words');
  const segs = await S((b64) => { const bin = atob(b64); const u = new Uint8Array(bin.length); for (let i = 0; i < bin.length; i++) u[i] = bin.charCodeAt(i); return window.nakhlaSpeech.transcribe(u, { segments: true }); }, synth.b64);
  check(Array.isArray(segs) && segs.length >= 1 && segs[segs.length - 1].end > 0, `timed pieces (${segs.length}, last ends at ${segs.length && segs[segs.length - 1].end}s)`);
  const bad = await S(() => window.nakhla.invoke('voice_transcribe', new Uint8Array([1, 2, 3])).then(() => 'ok', (e) => String(e)));
  check(/voice-bad-audio/.test(bad), 'non-WAV bytes are refused');

  // ---- the microphone button, fed by the fake capture device (needs speech.wav from a run before) ----
  if (process.env.__VOICE_FAKE_MIC) {
    await ev(() => window.nakhla.go('chat'));
    await page.fill('#composer', '');
    await page.click('#btn-mic');
    await page.waitForSelector('#btn-mic.rec', { timeout: 15000 });
    await wait(2500);
    await shot('voice-ar-recording');
    await wait(3500);
    await page.click('#btn-mic');
    await page.waitForFunction(() => document.getElementById('composer').value.length > 0, null, { timeout: 120000 }).catch(() => {});
    const typed = await S(() => document.getElementById('composer').value);
    log('microphone typed:', typed);
    check(/طرابلس|سالم/.test(typed), 'microphone button writes the spoken words into the box');
    await shot('voice-ar-mic-text');
  } else log('microphone through the fake device: runs from the second run on (speech.wav made now)');

  // ---- translate a Word file with the running model ----
  fs.rmSync(path.join(data, 'translated'), { recursive: true, force: true });
  await ui.call('engine_start', {});
  await until(ui, (x) => x.phase === 'ready', 600);
  await ev(() => window.nakhla.go('chat'));
  await page.setInputFiles('#tr-input', docx);
  await page.waitForSelector('#tr-lang', { timeout: 30000 });
  await page.click('#tr-start');
  await wait(1500);
  await shot('voice-ar-translating');
  const out = path.join(data, 'translated', 'تقرير (English).docx');
  for (let i = 0; i < 300 && !fs.existsSync(out); i++) await wait(1000);
  check(fs.existsSync(out), 'translated Word file written');
  if (fs.existsSync(out)) {
    const xml = unzipEntry(fs.readFileSync(out), 'word/document.xml') || '';
    const text = xml.replace(/<[^>]+>/g, ' ').replace(/\s+/g, ' ').trim();
    log('translated:', text);
    check(/[A-Za-z]{3}/.test(text) && !/[\u0600-\u06FF]/.test(text) && /report/i.test(text), 'paragraphs are now English (title too, no Arabic left)');
    check(/<w:tbl>/.test(xml), 'the table is kept');
  }
  await ui.call('engine_stop');

};

module.exports.before = async (ctx) => {
  const wav = path.join(ctx.data, 'speech.wav');
  ctx.browserArgs = ['--mute-audio', '--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream'];
  if (fs.existsSync(wav)) {
    ctx.browserArgs.push(`--use-file-for-fake-audio-capture=${wav.replace(/\\/g, '/')}`);
    process.env.__VOICE_FAKE_MIC = '1';
  }
  ctx.env.NAKHLA_AI_NO_AUTOSTART = '1';
  // Studio and Images point the old-app folder at an empty test folder; when they run in the same
  // session the Electron app's whisper folder is linked in there so it is still found (read only).
  const oldVoice = ['Nakhla AI', 'Blazma AI'].map((n) => path.join(process.env.APPDATA || '', n, 'voice')).find((p) => fs.existsSync(p));
  const link = path.join(ctx.data, 'old-empty', 'voice');
  if (oldVoice && !fs.existsSync(link)) {
    fs.mkdirSync(path.dirname(link), { recursive: true });
    fs.symlinkSync(oldVoice, link, 'junction');
  }
  const eng = path.join(ctx.data, 'engines', 'llamacpp');
  if (!fs.existsSync(eng) && fs.existsSync(path.join(REAL, 'engines', 'llamacpp'))) fs.cpSync(path.join(REAL, 'engines', 'llamacpp'), eng, { recursive: true });
};
