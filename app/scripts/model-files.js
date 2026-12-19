// Writes src-tauri/model-files.json: the main GGUF file(s) of every catalog model (path, size, sha256)
// from the Hugging Face API, so the app knows real download sizes and checksums without asking at runtime.
// Run again when catalog.json changes: node scripts/model-files.js
const fs = require('fs');
const path = require('path');
const cat = JSON.parse(fs.readFileSync(path.join(__dirname, '../../catalog.json'), 'utf8')).models;

(async () => {
  const out = {};
  for (const m of cat) {
    const [repo, q] = m.hf.split(':');
    const res = await fetch(`https://huggingface.co/api/models/${repo}/tree/main?recursive=true`, { headers: { 'User-Agent': 'Nakhla-AI' } });
    if (!res.ok) { console.log(m.id, 'HTTP', res.status); continue; }
    const tree = await res.json();
    const ql = q.toLowerCase();
    const files = tree
      .filter((f) => {
        const n = f.path.split('/').pop().toLowerCase();
        if (!n.endsWith('.gguf') || n.startsWith('mmproj') || n.includes('imatrix')) return false;
        return n.endsWith(`-${ql}.gguf`) || n.endsWith(`.${ql}.gguf`) || n === `${ql}.gguf` || f.path.toLowerCase().includes(`${ql}/`) || n.includes(`-${ql}-0000`);
      })
      .map((f) => ({ path: f.path, size: f.size, sha256: (f.lfs && f.lfs.oid) || null }))
      .sort((a, b) => a.path.localeCompare(b.path));
    // The vision projector for models that read images (BF16, else F16, else the first one).
    const mm = tree.filter((f) => /^mmproj.*\.gguf$/i.test(f.path.split('/').pop()));
    const pick = m.vision ? mm.find((f) => /bf16/i.test(f.path)) || mm.find((f) => /f16/i.test(f.path)) || mm[0] : null;
    out[m.id] = { files, mmproj: pick ? { path: pick.path, size: pick.size, sha256: (pick.lfs && pick.lfs.oid) || null } : null };
    console.log(m.id, files.length, (files.reduce((s, f) => s + f.size, 0) / 1e9).toFixed(2), (m.sizeBytes / 1e9).toFixed(2));
  }
  fs.writeFileSync(path.join(__dirname, '../src-tauri/model-files.json'), JSON.stringify(out, null, 1) + '\n');
})();
