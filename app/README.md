# Nakhla AI (Rust / Tauri 2) — work in progress

The Rust rewrite of Nakhla AI (plan: [docs/REWRITE.md](../docs/REWRITE.md), engines: [docs/ENGINES.md](../docs/ENGINES.md)).
The Electron app in the repository root stays the shipping version until this one reaches parity.

```
cd app
npm install                     # @tauri-apps/cli + playwright-core (test harness)
cd src-tauri && cargo test      # unit tests: settings, hardware parsing, downloads (resume/cancel/SHA), catalog + recommendation,
                                # llama.cpp build choice, KoboldCpp/Magnitude checks, SSE chat, chats, migration
cargo build                     # debug build: src-tauri/target/debug/nakhla-ai.exe
cd .. && node scripts/drive.js <shots-dir> ui        # onboarding + every page, ar + en, no downloads
node scripts/drive.js <shots-dir> migrate            # first-run import from a copy of an Electron data folder
node scripts/drive.js <shots-dir> real               # real llama.cpp + small model download, streamed replies, crash restart
```

The harness runs the real window off-screen (`NAKHLA_AI_OFFSCREEN=1`: at -6000,-6000, no taskbar button) and
drives it over WebView2's DevTools port. Test data goes to `D:/Tests/nakhla-ai/<step>` (`NAKHLA_AI_DATA`);
downloaded engines and models are kept between runs. The `real` step waits for more than 8 GB of free RAM
before it loads a model.

Environment (tests and development): `NAKHLA_AI_DATA`, `NAKHLA_AI_OFFSCREEN`, `NAKHLA_AI_NO_MIGRATE`,
`NAKHLA_AI_MIGRATE_FROM`, `NAKHLA_AI_NO_AUTOSTART`, `NAKHLA_AI_FAKE_GPU` (`name,vram_mb,cuda` or `none`),
`NAKHLA_AI_LLAMA_SERVER` (a local llama-server.exe), `NAKHLA_AI_HF`, `NAKHLA_AI_OLLAMA_URL`, `NAKHLA_AI_LMSTUDIO_URL`.

Release (not yet): same scheme as Nakhla Motion (`docs/RELEASE.md` there) with this app's own updater key in
`D:\Backups\nakhla-ai` (never committed).
