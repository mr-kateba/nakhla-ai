// Copies the built-in personas (ar + en) from the Electron app's dictionaries into the Rust app's UI.
// node scripts/personas-data.mjs
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
const here = path.dirname(fileURLToPath(import.meta.url));
const src = path.join(here, '../../src/renderer/i18n');
const out = {};
for (const lang of ['ar', 'en']) {
  const mod = await import(pathToFileURL(path.join(src, `${lang}.js`)).href);
  const ui = mod.default || mod.ui || mod[lang] || Object.values(mod)[0];
  out[lang] = ui.personas.builtin.map(({ id, icon, name, desc, prompt }) => ({ id, icon, name, desc, prompt }));
}
fs.writeFileSync(path.join(here, '../ui/js/personas-data.js'), `// Built-in personas, from the Electron app (src/renderer/i18n). Regenerate: node scripts/personas-data.mjs\nexport const BUILTIN = ${JSON.stringify(out, null, 1)};\n`);
console.log(out.ar.length, out.en.length, out.ar.map((p) => p.id).join(','));
