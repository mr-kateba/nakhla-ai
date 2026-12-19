// Model replies as safe DOM: paragraphs, lists, headings, bold, inline code and code blocks.
// No HTML from the model is ever parsed.
import { h } from './api.js';

function inline(text) {
  const out = [];
  const re = /(`[^`\n]+`|\*\*[^*\n]+\*\*)/g;
  let last = 0;
  let m;
  while ((m = re.exec(text))) {
    if (m.index > last) out.push(text.slice(last, m.index));
    const s = m[0];
    out.push(s.startsWith('`') ? h('code', { text: s.slice(1, -1) }) : h('strong', { text: s.slice(2, -2) }));
    last = m.index + s.length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

export function render(md) {
  const root = document.createDocumentFragment();
  const lines = String(md || '').replace(/\r/g, '').split('\n');
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (line.startsWith('```')) {
      const code = [];
      i++;
      while (i < lines.length && !lines[i].startsWith('```')) code.push(lines[i++]);
      i++;
      root.append(h('pre', {}, h('code', { text: code.join('\n') })));
      continue;
    }
    if (/^#{1,4}\s/.test(line)) {
      root.append(h('h3', {}, inline(line.replace(/^#+\s/, ''))));
      i++;
      continue;
    }
    if (/^\s*([-*]|\d+[.)])\s/.test(line)) {
      const ordered = /^\s*\d/.test(line);
      const list = h(ordered ? 'ol' : 'ul');
      while (i < lines.length && /^\s*([-*]|\d+[.)])\s/.test(lines[i])) list.append(h('li', {}, inline(lines[i++].replace(/^\s*([-*]|\d+[.)])\s/, ''))));
      root.append(list);
      continue;
    }
    if (!line.trim()) {
      i++;
      continue;
    }
    const para = [];
    while (i < lines.length && lines[i].trim() && !lines[i].startsWith('```') && !/^#{1,4}\s/.test(lines[i]) && !/^\s*([-*]|\d+[.)])\s/.test(lines[i])) para.push(lines[i++]);
    const p = h('p');
    para.forEach((l, k) => {
      if (k) p.append(h('br'));
      p.append(...inline(l));
    });
    root.append(p);
  }
  return root;
}
