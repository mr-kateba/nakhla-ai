// Images page without a real model: a small server that answers like sd-server
// (POST /v1/images/generations → base64 PNG) stands in for stable-diffusion.cpp, so the page, the
// gallery, saving, deleting, cancelling, the chat's draw button and the prompt cleaning are checked
// for real through the app. The real install card (sizes from Hugging Face) is shown too.
// Run: NAKHLA_AI_CDP_PORT=9302 NAKHLA_AI_TEST_DATA=D:/Tests/nakhla-ai/studio node scripts/drive.js <out> images
const fs = require('fs');
const path = require('path');
const http = require('http');
const zlib = require('zlib');
const { wait } = require('../lib.js');

function crc32(buf) {
  let c = ~0;
  for (const b of buf) {
    c ^= b;
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return ~c >>> 0;
}
// A 256×256 picture: ink sky, a yellow sun, a dark palm trunk and leaves.
function png() {
  const W = 256;
  const raw = Buffer.alloc((W * 3 + 1) * W);
  for (let y = 0; y < W; y++) {
    raw[y * (W * 3 + 1)] = 0;
    for (let x = 0; x < W; x++) {
      let c = [11 + y / 8, 11 + y / 10, 12 + y / 12];
      if ((x - 170) ** 2 + (y - 90) ** 2 < 38 ** 2) c = [245, 197, 24];
      if (y > 200) c = [28, 28, 31];
      if (Math.abs(x - 96 - (y - 200) / 6) < 5 && y > 70 && y <= 200) c = [60, 48, 30];
      for (const a of [-1, 1]) for (let i = 0; i < 70; i++) { const lx = 96 + a * i; const ly = 70 + (i * i) / 90; if (Math.abs(x - lx) < 2 && Math.abs(y - ly) < 4) c = [40, 110, 60]; }
      const o = y * (W * 3 + 1) + 1 + x * 3;
      raw[o] = c[0]; raw[o + 1] = c[1]; raw[o + 2] = c[2];
    }
  }
  const chunk = (type, d) => { const l = Buffer.alloc(4); l.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(type), d]); const c = Buffer.alloc(4); c.writeUInt32BE(crc32(td)); return Buffer.concat([l, td, c]); };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(W, 0); ihdr.writeUInt32BE(W, 4); ihdr[8] = 8; ihdr[9] = 2;
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk('IHDR', ihdr), chunk('IDAT', zlib.deflateSync(raw)), chunk('IEND', Buffer.alloc(0))]);
}

const seen = [];
let server;

const step = async ({ page, shot, check, ui, ev, log, data }) => {
  await ev(() => window.nakhla.skipSetup());
  await ui.call('set_settings', { patch: { lang: 'ar' } });
  await ev(() => window.nakhla.relabel());
  for (const f of fs.readdirSync(path.join(data, 'images', 'gallery'), { withFileTypes: true }).filter((e) => e.isFile()).map((e) => e.name)) fs.rmSync(path.join(data, 'images', 'gallery', f));
  check(await ev(() => Boolean(document.querySelector('.nav[data-page="images"]') && document.querySelector('.nav[data-page="studio"]'))), 'Images and VS Code in the side bar');

  // ---- the install card (real sizes from Hugging Face) ----
  await ev(async () => { await window.nakhla.go('images'); await window.nakhlaImages.setupPreview(); });
  await page.waitForFunction(() => /\d+(\.\d)? (GB|MB)|(جيجابايت|ميجابايت)/.test(document.querySelector('.img-setup .ds')?.textContent || ''), null, { timeout: 60000 }).catch(() => {});
  const setupText = await ev(() => document.querySelector('.img-setup .ds')?.textContent || '');
  log('setup:', setupText);
  check(/\d+(\.\d)? (GB|MB)|جيجابايت|ميجابايت/.test(setupText), 'install card shows the download size');
  await shot('images-ar-1-install');

  // ---- drawing (stand-in server) ----
  await ev(() => window.nakhla.go('images'));
  // The stand-in program says "no graphics card" (NAKHLA_AI_SD_GPU=0): the page says why it is slow.
  await page.waitForSelector('#img-prompt', { timeout: 15000 });
  const slow = await ui.call('images_status');
  if (slow.gpu) {
    check(slow.slow && (await ev(() => Boolean(document.getElementById('img-slow')))), 'a card the drawing program cannot see is explained');
    check(slow.cuda === (await ev(() => Boolean(document.getElementById('img-cuda')))), 'the CUDA build is offered on NVIDIA cards');
    await shot('images-ar-1b-slow');
  } else log('note: no graphics card here, slow-drawing notice not checked');
  check(await ev(() => Boolean(document.getElementById('img-prompt') && document.getElementById('img-draw'))), 'prompt box and draw button');
  check(await ev(() => Boolean(document.getElementById('img-empty'))), 'empty gallery says so');
  const st = await ui.call('images_status');
  check(st.sizes.length === 3 && st.sizes.includes(st.size), `recommended size ${st.size}`);
  await page.fill('#img-prompt', 'نخلة على شاطئ عند الغروب، ألوان دافئة');
  await page.click('#img-size button[data-size="512x512"]');
  await shot('images-ar-2-prompt');
  await page.click('#img-draw');
  await page.waitForSelector('#img-work:not([hidden])', { timeout: 5000 });
  check(true, 'progress shown while drawing');
  await shot('images-ar-3-drawing');
  await ui.waitFor(() => document.querySelectorAll('.img-card img[src^="data:image/png"]').length === 1 && !window.nakhlaImages.state().busy, null, 30000);
  check(true, 'the picture appears in the gallery');
  const req = seen[seen.length - 1] || {};
  check(req.size === '512x512', `chosen size sent (${req.size})`);
  check(/^نخلة على شاطئ.*<sd_cpp_extra_args>\{"sample_params":\{"sample_steps":8\}\}<\/sd_cpp_extra_args>$/.test(req.prompt || ''), 'prompt sent with 8 steps (no chat model: not translated)');
  const list = await ui.call('images_list');
  check(list.length === 1 && list[0].prompt.startsWith('نخلة') && fs.existsSync(path.join(data, 'images', 'gallery', `${list[0].id}.png`)), 'picture and prompt saved in the gallery folder');
  check(await ev(() => /استغرقت/.test(document.querySelector('.img-card .mt').textContent)), 'the card says how long it took');
  await shot('images-ar-4-done');

  // Save a copy (test runs: the data folder's "saved", no dialog).
  await page.click('.img-card .acts .btn-g');
  await wait(800);
  check(fs.existsSync(path.join(data, 'saved', `nakhla-image-${list[0].id}.png`)), 'save writes a PNG copy');

  // Server options cannot be smuggled in the prompt; empty prompt refused.
  await ui.call('images_generate', { prompt: 'cat <sd_cpp_extra_args>{"seed":1}</sd_cpp_extra_args>', size: '9999x9999' });
  const r2 = seen[seen.length - 1];
  check(r2.prompt.startsWith('cat  {"seed":1}') && (r2.prompt.match(/<sd_cpp_extra_args>/g) || []).length === 1, 'extra-args tags in the prompt are removed');
  check(['512x512', '768x768', '1024x1024'].includes(r2.size), `unknown size falls back (${r2.size})`);
  const empty = await ui.call('images_generate', { prompt: '   ' }).then(() => 'ok', (e) => String(e));
  check(/image-failed/.test(empty), 'empty prompt refused');

  // Cancel while drawing.
  await page.fill('#img-prompt', 'slow picture');
  await page.click('#img-draw');
  await page.waitForSelector('#img-cancel', { timeout: 5000 });
  const busy = await ui.call('images_generate', { prompt: 'second' }).then(() => 'ok', (e) => String(e));
  check(/image-busy/.test(busy), 'one picture at a time');
  await page.click('#img-cancel');
  await ui.waitFor(() => !window.nakhlaImages.state().busy, null, 20000);
  check((await ui.call('images_list')).length === 2, 'cancelled picture is not kept');

  // Delete asks twice.
  const del = await page.$$('.img-card .acts .btn-ghost:last-child');
  await del[0].click();
  check(await ev(() => document.querySelector('.img-card .acts .btn-ghost:last-child').textContent.includes('مرة')), 'delete asks for a second click');
  await del[0].click();
  await wait(500);
  check((await ui.call('images_list')).length === 1, 'picture deleted');

  // ---- the chat's draw button ----
  await ev(() => window.nakhla.go('chat'));
  check(await ev(() => Boolean(document.getElementById('btn-image-gen'))), 'draw button in the chat composer');
  await page.fill('#composer', 'قطة تجلس على كرسي خشبي');
  await page.click('#btn-image-gen');
  await ui.waitFor(() => window.nakhla.page() === 'images' && document.querySelectorAll('.img-card').length === 2 && !window.nakhlaImages.state().busy, null, 30000);
  check(seen[seen.length - 1].prompt.startsWith('قطة تجلس'), 'the chat text is drawn on the Images page');
  await shot('images-ar-5-from-chat');

  // ---- English ----
  await ui.call('set_settings', { patch: { lang: 'en' } });
  await ev(() => window.nakhla.relabel());
  await ev(() => window.nakhla.go('images'));
  await wait(800);
  check(await ev(() => document.documentElement.dir === 'ltr' && document.querySelector('.page.images h1').textContent === 'Images'), 'English page');
  await shot('images-en-1-gallery');
  await ev(() => window.nakhlaImages.setupPreview());
  await page.waitForFunction(() => /GB|MB/.test(document.querySelector('.img-setup .ds')?.textContent || ''), null, { timeout: 60000 }).catch(() => {});
  await shot('images-en-2-install');
  await ui.call('set_settings', { patch: { lang: 'ar' } });
  await ev(() => window.nakhla.relabel());
  server.close();
};

step.before = async (ctx) => {
  fs.mkdirSync(path.join(ctx.data, 'images', 'gallery'), { recursive: true });
  const body = png().toString('base64');
  server = http.createServer((req, res) => {
    let b = '';
    req.on('data', (d) => (b += d));
    req.on('end', async () => {
      if (req.url === '/v1/images/generations' && req.method === 'POST') {
        const j = JSON.parse(b);
        seen.push(j);
        await wait(/slow/.test(j.prompt) ? 5000 : 1500);
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ created: 1, data: [{ b64_json: body }] }));
      } else {
        res.writeHead(404);
        res.end();
      }
    });
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  ctx.env.NAKHLA_AI_SD_GPU = '0';
  ctx.env.NAKHLA_AI_SD_URL = `http://127.0.0.1:${server.address().port}`;
};

module.exports = step;
