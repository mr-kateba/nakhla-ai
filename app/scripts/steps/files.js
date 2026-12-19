// Attachments in the chat: a text file, a PDF and a picture through the real file input; the
// model gets the file text (and the picture when it can see). Real model: qwen3.5-0.8b with its
// vision projector (downloaded by the app's model download). Run with NAKHLA_AI_TEST_DATA=…/real.
const fs = require('fs');
const path = require('path');
const { until, ramOk, ask, wait } = require('../lib.js');

// A one-page PDF with a Latin text line (Helvetica, no embedded font).
function pdf(text) {
  const objs = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>',
    null,
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
  ];
  const stream = `BT /F1 14 Tf 72 760 Td (${text}) Tj ET`;
  objs[3] = `<< /Length ${stream.length} >>\nstream\n${stream}\nendstream`;
  let out = '%PDF-1.4\n';
  const offs = [];
  objs.forEach((o, i) => { offs.push(out.length); out += `${i + 1} 0 obj\n${o}\nendobj\n`; });
  const x = out.length;
  out += `xref\n0 ${objs.length + 1}\n0000000000 65535 f \n${offs.map((o) => `${String(o).padStart(10, '0')} 00000 n \n`).join('')}trailer\n<< /Size ${objs.length + 1} /Root 1 0 R >>\nstartxref\n${x}\n%%EOF\n`;
  return out;
}

module.exports = async ({ page, shot, check, ui, ev, log, data }) => {
  const dir = path.join(data, 'fixtures');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'notes-ar.txt'), 'ملاحظات الاجتماع: موعد إطلاق تطبيق نخلة هو يوم الخميس الساعة العاشرة صباحاً في طرابلس.\n');
  fs.writeFileSync(path.join(dir, 'invoice.pdf'), pdf('Invoice 4471: total amount is 382 dinars, due on 12 March.'));
  // A red square with a white circle, drawn as a PNG by the page.
  const png = await ev(() => { const c = document.createElement('canvas'); c.width = 256; c.height = 256; const g = c.getContext('2d'); g.fillStyle = '#d32f2f'; g.fillRect(0, 0, 256, 256); g.fillStyle = '#fff'; g.beginPath(); g.arc(128, 128, 70, 0, 7); g.fill(); return c.toDataURL('image/png').split(',')[1]; });
  fs.writeFileSync(path.join(dir, 'shape.png'), Buffer.from(png, 'base64'));
  await ev(() => window.nakhla.skipSetup());
  await ui.call('set_settings', { patch: { engine: 'llamacpp', model: 'qwen3.5-0.8b' } });
  // The vision projector of the model (≈200 MB) comes with its download.
  await ui.call('model_download', { id: 'qwen3.5-0.8b' });
  for (let i = 0; i < 900; i++) {
    const r = await ui.call('models_overview', { engine: 'llamacpp' });
    const m = r.models.find((x) => x.id === 'qwen3.5-0.8b');
    if (m && m.can_see) break;
    await wait(1000);
  }
  check((await ui.call('models_overview', { engine: 'llamacpp' })).models.find((x) => x.id === 'qwen3.5-0.8b').can_see, 'model has its vision projector');
  await ev(() => window.nakhla.go('chat'));
  await page.setInputFiles('#file-input', [path.join(dir, 'notes-ar.txt'), path.join(dir, 'invoice.pdf')]);
  await page.waitForFunction(() => window.nakhla.chat().pending.files.length === 2 && window.nakhla.chat().pending.files.every((f) => !f.loading), null, { timeout: 30000 });
  const files = await ev(() => window.nakhla.chat().pending.files.map((f) => ({ name: f.name, kind: f.kind, text: f.text })));
  check(files[1].text.includes('382 dinars'), `PDF text read: "${files[1].text.slice(0, 60)}"`);
  check(files[0].text.includes('الخميس'), 'Arabic text file read');
  await shot('files-ar-pending');
  if (!(await ramOk(log, check))) return;
  await ui.call('engine_start', {});
  const st = await until(ui, (s) => s.phase === 'ready', 600);
  check(st.connection.vision, 'engine started with the vision projector');
  const r1 = await ask(page, check, 'ما موعد إطلاق التطبيق، وكم مبلغ الفاتورة؟', { minPieces: 2 });
  check(/382/.test(r1.content), 'the reply uses the PDF (382)');
  await shot('files-ar-reply');
  await page.setInputFiles('#file-input', [path.join(dir, 'shape.png')]);
  await page.waitForFunction(() => window.nakhla.chat().pending.images.length === 1, null, { timeout: 15000 });
  await shot('files-ar-image-pending');
  const r2 = await ask(page, check, 'What colour is the background of this picture? Answer in one word.', { minPieces: 1 });
  check(/red/i.test(r2.content), `the model saw the picture: ${r2.content.slice(0, 80)}`);
  await shot('files-en-image-reply');
  await ui.call('engine_stop');
};
