# Nakhla AI in Rust (Tauri 2): port plan

Branch `rust`, folder `app/` (`app/src-tauri` Rust, `app/ui` web UI). The Electron app on `main` stays
untouched and keeps shipping (1.2.x) until the Rust app reaches parity. Same identity: **appId
`com.blazma.ai`**, **productName `Nakhla AI`**, repo `mr-kateba/nakhla-ai` (renamed from blazma-ai).

## Why

- Installer and memory: Electron ships Chromium + Node (~100 MB, ~300 MB RAM idle); Tauri uses the
  system WebView2 (installer ~10 MB, much less RAM). The engines and models are the heavy parts anyway.
- One language for the process manager, downloads and engine supervision (threads, job objects, no
  Node event-loop stalls while hashing multi-GB files).
- Same stack, updater and signing as Nakhla Motion and the launcher.

## Shape

```
app/
  src-tauri/src/
    lib.rs          commands, app state, window (off-screen in tests), updater, first-run migration
    settings.rs     settings.json, every field validated (ar/en, simple/advanced, engine, model, …)
    hardware.rs     nvidia-smi (name, VRAM, driver, CUDA level), RAM, free disk
    download.rs     resumable download (.part + Range), cancel, size + SHA-256
    models.rs       catalog.json (shared with Electron), fit + recommendation, GGUF scan, HF downloads
    engines/        Manager (install → start hidden → health → watch/restart → stop)
      llamacpp.rs   official CUDA/Vulkan/CPU builds, --list-devices test
      magnitude.rs  signed CLI, PowerShell job host (magnitude-host.ps1), CLI model list/pull/load
      koboldcpp.rs  single exe, same GGUF files
    chat.rs         OpenAI-compatible streaming (SSE) → `chat-delta` / `chat-done` events
    chats.rs        one JSON per chat, same format as Electron
    migrate.rs      import from the Electron data folder (read only)
  ui/               vanilla JS modules, no build step: onboarding, chat, models, engines, settings, i18n
  scripts/drive.js  off-screen harness (Playwright over WebView2 CDP) + scripts/steps/*.js
                    (each copy of the repo uses its own NAKHLA_AI_CDP_PORT; drive.js refuses a port in use)
```

Data: `%LOCALAPPDATA%\com.blazma.ai` (Tauri's per-app folder; Local, not Roaming, because models are
GBs). `NAKHLA_AI_DATA` overrides it for tests. The installer goes to `%LOCALAPPDATA%\Nakhla AI` (NSIS
current-user, like Nakhla Motion), so the two never mix.

## Module map (Electron `src/main` → Rust)

| Electron module | Rust | Status |
|---|---|---|
| main.js (window, lifecycle, protocol) | lib.rs `run()` (frameless window, off-screen flag, exit stops engines) | done |
| ipc.js (all channels) | `#[tauri::command]`s in lib.rs; capabilities/default.json limits the window API | done for phase 1 |
| settings.js | settings.rs | done (subset of keys; rest added with their features) |
| i18n.js (main-process strings) | UI dictionary `ui/js/i18n.js`; Rust returns error codes, the UI words them | done |
| setup.js (check → engine → model → ready state machine) | engines/mod.rs `Manager` + onboarding.js | done |
| engine.js (llama.cpp releases, variants, test) | engines/llamacpp.rs | done |
| server.js (llama-server process, health, crash cleanup) | engines/mod.rs (`Launch`, watch, restart ×3) | done; orphan cleanup by PID file: phase 2 |
| magnitude.js | engines/magnitude.rs | done (install, host, list/pull/load/cancel) |
| external.js (Ollama / LM Studio proxy) | engines `external_models` + direct OpenAI base | done (no proxy needed: Rust calls the engine) |
| models.js / localmodels.js | models.rs (catalog, fit, recommend, scan of our + HF-cache layouts) | done; mmproj (vision) download: phase 2 |
| download.js | download.rs | done |
| llm.js (chat requests) / renderer lib/sse.js | chat.rs | done (text chat; tools later) |
| chats.js | chats.rs, chatmgmt.rs | done: list/get/save/rename/delete, Arabic-aware search, folders, pin, backup/restore (same `chats-backup` file, with settings + personas) |
| hardware/*, monitor.js, benchmark.js, report.js | hardware.rs, device.rs, ui/js/device.js | done: live cards, 5-min charts, LHM sensors, alerts, benchmark, device report export (`device_report`, no names or paths), device info in the chat (`share_device_info`) |
| api:* (llama-server with a fixed key) | api.rs (own OpenAI-compatible server on 127.0.0.1:api_port, any engine) | done: key/switch apply without engine restart |
| personas.js | personas.rs | done: built-in + own personas (same `personas.json`, read from `imported/` until the first save), chosen per chat; memory facts (Settings, chat panel, `/تذكر`) added to every chat |
| knowledge.js, documents.js, doc-worker.js, extract.js, ocr.js | knowledge.rs, ui/js/kb.js, ui/js/docs.js | done: same index format (reused as is), Qwen3-Embedding-0.6B in a short-lived llama-server; the page reads PDF/Word/text |
| web.js (search + SSRF guard) | web.rs, ui/js/web.js | done: DuckDuckGo HTML results, public hosts only, redirects re-checked |
| agent.js, tasks.js, mcp.js | agent.rs (plan → confirm → run → journal undo; protected places; optional single folder), mcp.rs (stdio JSON-RPC), tasks.rs (30 s scheduler → chat in المهام); tool rounds in ui/js/chat.js, Tools page ui/js/tools.js | done |
| brain.js | brain.rs, ui/js/brain.js | done: folders → library folders, names list (`<data>/brain/names.json`, used by find_files), idle passes (GetLastInputInfo, 30 s check, stops when the user is back), search_my_files / find_files / read_file / open in the chat; pictures (OCR) not read yet |
| coder.js, vscode.js, untar.js | vscode.rs (VSCodium reh-web install from GitHub + sha256, tar.gz unpack, server on 127.0.0.1 with token file, Machine settings in ink/yellow, Continue config + autocomplete block), coder.rs (second llama-server, Qwen2.5 Coder 1.5B), studio.rs (editor in a second webview over the page), webhost.rs (VS Code's webview host pages and their service worker from the installed editor on `http://<hash>.localhost:<port>/pre/`, set as the workbench's `webviewEndpoint`; a `--require` preload adds that origin to the server's frame-src — WebView2 could not answer the service worker's script, which then came from the CDN, newer, and left Continue's panel blank), ui/js/studio.js | done; the Electron app's installed copy and coder model are reused read only |
| images.js (sd-server) | images.rs (stable-diffusion.cpp Vulkan/CPU build + Z-Image Turbo, chat engine paused while drawing, gallery in `images/gallery`), ui/js/images.js (Images page + chat composer button) | done; the Electron app's program/models are reused read only |
| voice.js (whisper), tts.js (piper) | voice.rs (whisper-server), tts.rs (Piper, ar_JO kareem), speech.rs, ui/js/voice.js | done: microphone input, reading replies aloud; the Electron app's whisper is reused read only |
| quick.js (global shortcut window) | quick.rs (RegisterHotKey thread, clipboard save/restore, SendInput), ui/quick.html | done (text); screen-picture shortcut: not yet |
| translate.js, preview.js | translate.rs (Word kept in place, PDF → Word page for page) | translate done; preview: not yet |
| updates.js | tauri-plugin-updater (signed `latest.json`) | done (check + install; refused off-screen) |
| crashlog.js, errors.js, exec.js, jsonfile.js, paths.js | util.rs + error codes | done |

What stays web UI: everything visual (pages, markdown rendering, i18n, onboarding, tour). What moves to
Rust: every process, file, network and hardware call. The UI never talks to an engine directly (no CORS,
no key in the page); it calls commands and listens to events (`engine-state`, `model-progress`,
`chat-delta`, `chat-done`).

## First-run migration (from the Electron data folder)

On the first start of the Rust app (no `migration.json`, not onboarded) it looks for
`%APPDATA%\Nakhla AI`, then `%APPDATA%\Blazma AI` (`NAKHLA_AI_MIGRATE_FROM` for tests) and imports,
**read only** (nothing in the old folder changes):

| Old | New |
|---|---|
| `settings.json` | `language→lang`, `systemPrompt` (only if edited), `contextSize`, `gpuLayers`, `kvCache`, `temperature`, `memory`, `engineKind→engine`, `activeModelId→model` (catalog ids). Keys/secrets (`apiKey`, `coderKey`) are not carried. |
| `chats/*.json` | copied as is (same format); unknown fields (images, files, branches…) are kept on save |
| `models/` (llama.cpp HF cache, GBs) | **not copied**: the folder is added to `model_dirs` and scanned in place (`models--org--repo/snapshots/*/file.gguf` → catalog id) |
| `personas.json`, `knowledge/` | copied to `imported/` for the phases that port them |
| `magnitude/` (its models) | not yet: the user re-picks a Magnitude model (phase 2: point Magnitude's home at the old one) |
| `engine/` | not reused: the Rust app downloads and tests its own build (~640 MB) |

The onboarding still opens once, with the imported language, engine and model preselected (the model
shows "on this computer"). Settings → "Data from the previous version" shows the summary or runs it.

## Update bridge (Electron users → Tauri)

1. Ship the Rust app as **2.0.0** with `bundle.createUpdaterArtifacts`, signed with its own key
   (`D:\Backups\nakhla-ai\updater.key*`, never in git), `latest.json` on the `mr-kateba/nakhla-ai`
   releases (endpoint in `tauri.conf.json`).
2. Ship a last Electron **1.2.x** whose `updates.js` reads a small `bridge.json` from the release
   (`{version, url, sha256}` of the Tauri NSIS installer). When present it shows "Nakhla AI 2.0 is
   ready", downloads the installer, checks SHA-256 (and Authenticode once the installer is signed),
   runs it with `/S` (current-user, no admin), and quits. electron-updater's `latest.yml` stops
   advancing at 1.2.x, so no Electron user is moved twice.
3. The Tauri installer installs to `%LOCALAPPDATA%\Nakhla AI` (same place electron-builder's per-user
   NSIS uses), reuses the "Nakhla AI" shortcuts and runs the migration on first start. The old Electron
   `Uninstall Nakhla AI.exe` entry is removed by the new installer's pre-install hook (NSIS
   `customInstall` → run the old uninstaller silently with `--keep-app-data` semantics: electron-builder
   keeps `%APPDATA%` because `deleteAppDataOnUninstall: false`).
4. Rollback: the Electron 1.2.x installer stays on its release; the old data folder is never changed.

## Parity checklist

Ported in phase 1: onboarding (language → engine → model → welcome + tour, skippable, re-openable),
hardware detection, recommended model, model download with progress/stop/resume + SHA-256, llama.cpp
CUDA engine, Magnitude, KoboldCpp (new), Ollama/LM Studio connect, health + auto restart, streamed chat
with speed, thinking text, stop, chats saved/list/delete, simple/advanced mode, Arabic RTL + English,
settings (language, mode, instructions, context, KV precision, temperature), updater wiring, migration.

Not yet: see "Not done" in the phase report — vision (mmproj), files/PDF, knowledge, web search, agent,
voice, TTS, images, VS Code studio, quick assistant, personas, memory use, tasks, MCP, device monitor,
benchmark, translate, local API for other programs, chat search/folders/pin/export.

Polish (branch `rust-polish`): light theme for the whole UI + "like Windows" (registry `AppsUseLightTheme`,
because the web view's prefers-color-scheme does not follow it), faster writing (ngram) and idle unload in
Settings (advanced; a running llama.cpp engine restarts with them), memory that learns from chats
(`memory_auto`, ui/js/learn.js via `llm_complete`, "forget" under the reply), brain, device report, and the five
settings the backup was missing (memoryAuto, shareDeviceInfo, quickScreenKey, brainFolders, autoUpdateCheck) —
also carried by the first-run migration. `quick_screen_key` is kept and restored but the screen-picture
shortcut itself is not ported yet. Harness: `polish` (no model) and `polish-model` (0.8B + reading model).
