// latest.json for the updater of 2.x, from the built installer and its Tauri signature.
//   node scripts/release/latest-json.js <installer.exe> <signature file> <version> <notes.md> <out.json>
const fs = require('node:fs');
const path = require('node:path');

const [exe, sig, version, notes, out] = process.argv.slice(2);
const entry = {
  signature: fs.readFileSync(sig, 'utf8').trim(),
  url: `https://github.com/mr-kateba/nakhla-ai/releases/download/v${version}/${path.basename(exe)}`,
};
fs.writeFileSync(out, JSON.stringify({
  version,
  notes: fs.readFileSync(notes, 'utf8').trim(),
  pub_date: new Date().toISOString(),
  platforms: { 'windows-x86_64': entry, 'windows-x86_64-nsis': entry },
}, null, 2));
console.log(out, version, entry.url);
