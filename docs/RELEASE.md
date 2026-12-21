# Releasing Nakhla AI 2.x

1. Raise the version in `app/src-tauri/tauri.conf.json`, `Cargo.toml`, `Cargo.lock`, `app/package.json`; write `docs/release-notes-<version>.md`.
2. Run the off-screen checks (`app/scripts/drive.js`) and `cargo test --lib`, then `npx tauri build` with the updater key.
3. Draft release `v<version>` (target `rust`) with `Nakhla-AI-Setup-<version>.exe` and `latest.json` (the Tauri signature goes inside it).
4. `gh workflow run windows-installer.yml --ref rust -f version=<version>`: adds `latest.yml` and the ed25519 `.sig` that 1.x checks, then on a clean Windows proves that 1.2.0 accepts the update and that the installer replaces it and keeps its data.
5. Publish only when that run is green. After publishing: `UPDATE_URL=github npx electron scripts/release/updater-check`.

Every 2.x release needs step 4 while people still use 1.x: their app reads the latest release only.
