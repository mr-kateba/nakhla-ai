// Text from attached files, in the page (ported from the Electron app's doc-worker.js):
// plain text and code (UTF-8/16, or Windows-1256 for old Arabic files), PDF with pdf.js
// (Apache-2.0; the parsing runs in pdf.js's own worker, eval off) and Word .docx with mammoth
// (BSD-2-Clause). Pictures become data URLs, scaled down to at most 1536 px.

export const MAX_BYTES = 25 * 1024 * 1024;
export const MAX_CHARS = 400_000;
const MAX_PDF_PAGES = 500;
const TEXT_EXT = /\.(txt|text|md|markdown|csv|tsv|json|jsonl|xml|ya?ml|ini|toml|log|html?|css|m?js|cjs|jsx|ts|tsx|py|java|c|h|cc|cpp|hpp|cs|go|rs|rb|php|sql|sh|ps1|bat|kt|swift|dart|lua|r|tex|srt|vtt)$/i;
const IMAGE_EXT = /\.(png|jpe?g|webp|gif|bmp)$/i;

export function kindOf(name) {
  if (/\.pdf$/i.test(name)) return 'pdf';
  if (IMAGE_EXT.test(name)) return 'image';
  if (/\.docx$/i.test(name)) return 'docx';
  if (TEXT_EXT.test(name)) return 'text';
  return null;
}

export function decodeText(buf) {
  if (buf[0] === 0xff && buf[1] === 0xfe) return new TextDecoder('utf-16le').decode(buf);
  if (buf[0] === 0xfe && buf[1] === 0xff) return new TextDecoder('utf-16be').decode(buf);
  const utf8 = new TextDecoder('utf-8').decode(buf);
  const bad = (utf8.match(/\uFFFD/g) || []).length;
  if (bad > 3 && bad > utf8.length / 2000) {
    try {
      return new TextDecoder('windows-1256').decode(buf);
    } catch {
      return utf8;
    }
  }
  return utf8;
}

const RTL_CHAR = /[\u0590-\u08FF\uFB1D-\uFDFF\uFE70-\uFEFF]/;
const STRONG_LTR = /[A-Za-z0-9\u00C0-\u024F]/;
const LTR_LETTER = /[A-Za-z\u00C0-\u024F]/;

// PDFs keep text by position, often a glyph per item in visual order: rebuild each line from
// positions, and put right-to-left runs back in reading order (Latin and digits keep theirs).
export function layoutPage(items) {
  const glyphs = items
    .filter((it) => typeof it.str === 'string' && it.str.length)
    .map((it) => ({ str: it.str, x: it.transform[4], y: it.transform[5], w: it.width || 0, h: Math.abs(it.transform[3]) || it.height || 10 }));
  glyphs.sort((a, b) => b.y - a.y || a.x - b.x);
  const lines = [];
  for (const g of glyphs) {
    const line = lines.length ? lines[lines.length - 1] : null;
    if (line && Math.abs(line.y - g.y) <= Math.max(2, g.h * 0.5)) line.items.push(g);
    else lines.push({ y: g.y, items: [g] });
  }
  return lines
    .map((line) => {
      const items = line.items.sort((a, b) => a.x - b.x);
      const tokens = [];
      let prev = null;
      for (const g of items) {
        if (prev && g.x - (prev.x + prev.w) > Math.min(prev.h, g.h) * 0.2) tokens.push({ space: true });
        if (/^\s+$/.test(g.str)) tokens.push({ space: true });
        else tokens.push({ str: g.str, rtl: RTL_CHAR.test(g.str) && !STRONG_LTR.test(g.str), ltr: STRONG_LTR.test(g.str) });
        prev = g;
      }
      const text = tokens.map((t) => (t.space ? ' ' : t.str)).join('');
      const rtlCount = (text.match(new RegExp(RTL_CHAR.source, 'g')) || []).length;
      const ltrCount = (text.match(new RegExp(LTR_LETTER.source, 'g')) || []).length;
      const strong = [...text].filter((c) => RTL_CHAR.test(c) || LTR_LETTER.test(c));
      const rightmostRtl = strong.length > 0 && RTL_CHAR.test(strong[strong.length - 1]);
      if (rtlCount < ltrCount || (rtlCount === ltrCount && !rightmostRtl) || !rtlCount) return text.replace(/ {2,}/g, ' ').trim();
      const runs = [];
      for (const t of tokens) {
        const isLtr = !t.space && !t.rtl && t.ltr;
        const last = runs[runs.length - 1];
        if (isLtr && last && last.ltr) last.parts.push(t);
        else if (t.space && last && last.ltr) last.pendingSpace = (last.pendingSpace || 0) + 1;
        else {
          if (last && last.ltr && last.pendingSpace) runs.push({ parts: [{ space: true }] });
          runs.push({ ltr: isLtr, parts: [t] });
        }
      }
      return runs
        .reverse()
        .map((r) => {
          const txt = r.parts.map((t) => (t.space ? ' ' : t.str)).join('');
          return r.ltr ? txt.replace(/^([.,،؛:!?]+)(.+)$/, '$2$1') : txt;
        })
        .join('')
        .replace(/ {2,}/g, ' ')
        .replace(/ +([\u064B-\u065F\u0670])/g, '$1')
        .replace(/(^|\s)([\u064B-\u065F\u0670]+)([^\s\u064B-\u065F\u0670])/g, '$1$3$2')
        .trim();
    })
    .join('\n');
}

let pdfjs = null;
export async function pdfText(buf) {
  if (!pdfjs) {
    pdfjs = await import('../vendor/pdfjs/pdf.min.mjs');
    pdfjs.GlobalWorkerOptions.workerSrc = new URL('../vendor/pdfjs/pdf.worker.min.mjs', import.meta.url).href;
  }
  const base = new URL('../vendor/pdfjs/', import.meta.url).href;
  const task = pdfjs.getDocument({ data: new Uint8Array(buf), cMapUrl: `${base}cmaps/`, cMapPacked: true, standardFontDataUrl: `${base}standard_fonts/`, isEvalSupported: false, disableFontFace: true, useSystemFonts: false });
  const doc = await task.promise;
  const pages = Math.min(doc.numPages, MAX_PDF_PAGES);
  const out = [];
  for (let i = 1; i <= pages; i++) {
    const page = await doc.getPage(i);
    out.push(layoutPage((await page.getTextContent()).items));
    page.cleanup();
  }
  await task.destroy();
  return { text: out.join('\n\n'), pages: doc.numPages, pageTexts: out };
}

function loadScript(src) {
  return new Promise((resolve, reject) => {
    const s = document.createElement('script');
    s.src = src;
    s.onload = resolve;
    s.onerror = reject;
    document.head.append(s);
  });
}

async function docxText(buf) {
  if (!window.mammoth) await loadScript(new URL('../vendor/mammoth.browser.min.js', import.meta.url).href);
  const r = await window.mammoth.extractRawText({ arrayBuffer: buf });
  return { text: r.value };
}

export async function imageDataUrl(file, max = 1536) {
  const url = URL.createObjectURL(file);
  try {
    const img = await new Promise((resolve, reject) => {
      const i = new Image();
      i.onload = () => resolve(i);
      i.onerror = reject;
      i.src = url;
    });
    const scale = Math.min(1, max / Math.max(img.naturalWidth, img.naturalHeight));
    const c = document.createElement('canvas');
    c.width = Math.round(img.naturalWidth * scale);
    c.height = Math.round(img.naturalHeight * scale);
    c.getContext('2d').drawImage(img, 0, 0, c.width, c.height);
    return c.toDataURL('image/jpeg', 0.9);
  } finally {
    URL.revokeObjectURL(url);
  }
}

/// { name, kind, text, chars, pages } for a document; throws 'file-unsupported' | 'file-too-big' | 'file-empty' | 'file-no-text'.
export async function extractFile(file) {
  const name = String(file.name || '').slice(0, 200);
  const kind = kindOf(name);
  if (!kind || kind === 'image') throw new Error('file-unsupported');
  if (!file.size) throw new Error('file-empty');
  if (file.size > MAX_BYTES) throw new Error('file-too-big');
  const buf = await file.arrayBuffer();
  let r;
  if (kind === 'pdf') r = await pdfText(buf);
  else if (kind === 'docx') r = await docxText(buf);
  else r = { text: decodeText(new Uint8Array(buf)) };
  const text = String(r.text || '').normalize('NFKC').replace(/\r\n?/g, '\n').replace(/\n{3,}/g, '\n\n').slice(0, MAX_CHARS);
  if (!text.trim()) throw new Error('file-no-text');
  return { name, kind, text, chars: text.length, pages: r.pages || null };
}
