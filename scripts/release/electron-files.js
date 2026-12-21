// What Nakhla AI 1.x needs beside the new installer to update itself: latest.yml (electron-updater)
// and an ed25519 signature named <installer>.sig, made with the key of the repository's build.
// (The Tauri signature of 2.x is inside latest.json, so the .sig file is free for this.)
//   UPDATE_KEY="$(pem)" node scripts/release/electron-files.js <installer.exe> <version>
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');

const [exe, version] = process.argv.slice(2);
const bytes = fs.readFileSync(exe);
const name = path.basename(exe);
const sha512 = crypto.createHash('sha512').update(bytes).digest('base64');
fs.writeFileSync(`${exe}.sig`, crypto.sign(null, bytes, crypto.createPrivateKey(process.env.UPDATE_KEY)).toString('base64'));
fs.writeFileSync(path.join(path.dirname(exe), 'latest.yml'), [
  `version: ${version}`,
  'files:',
  `  - url: ${name}`,
  `    sha512: ${sha512}`,
  `    size: ${bytes.length}`,
  `path: ${name}`,
  `sha512: ${sha512}`,
  `releaseDate: '${new Date().toISOString()}'`,
  '',
].join('\n'));
console.log(name, bytes.length, 'bytes signed');
