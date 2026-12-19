# Local engines for Nakhla AI (Windows + NVIDIA)

How each engine runs inside Nakhla AI: the app downloads the **official** Windows build into its own
data folder (`%LOCALAPPDATA%\com.blazma.ai\engines\<id>`), checks it (size + SHA-256, signatures where
the publisher signs), runs it **hidden** (`CREATE_NO_WINDOW`) on a free `127.0.0.1` port, watches
`/health`, restarts it after a crash (3 times at most) and talks to it through the **OpenAI-compatible**
`/v1/chat/completions` stream. No PATH, registry, service, admin rights or system install. Engines that
only exist as system installers are **detect/connect only**.

Release data below was read from the GitHub releases API on 2026-12-19.

| Engine | Licence | Windows build | Download | API | Models | Speed on NVIDIA | Verdict |
|---|---|---|---|---|---|---|---|
| **llama.cpp** (ggml-org) | MIT | official zips per backend: `llama-bNNNN-bin-win-cuda-13.5-x64.zip` (229 MB) + `cudart-…-13.5-x64.zip` (407 MB); CUDA 12.4, Vulkan (30 MB), CPU (26 MB) | ~640 MB (CUDA 13) | OpenAI + `/health`, key by env `LLAMA_API_KEY` | GGUF (our catalog, HF) | reference; full offload, flash-attn, KV quant | **Keep, default** (ported) |
| **Magnitude** (magnitudedev) | Apache-2.0 | signed CLI tarball from the release offer (`magnitude.dev/api/installer`), Authenticode "Magnitude AI Inc." | ~120 MB + its models | OpenAI under `/inference/v1` | its own catalog (`models recommend/pull/load`) | splits weights GPU/RAM, runs bigger models than VRAM | **Keep** (ported, same checks as 1.2.0) |
| **KoboldCpp** (LostRuins) | AGPL-3.0 (we run the unmodified binary as a separate program) | single `koboldcpp.exe` (CUDA, 630 MB) / `koboldcpp-nocuda.exe` (88 MB); GitHub digest | 630 MB | OpenAI `/v1` + Kobold API, health `/api/v1/model` | **same GGUF files** as llama.cpp | llama.cpp core, close to it; slower start (self-extracting) | **Add now** (ported, phase 1) |
| **Ollama** | MIT | `ollama-windows-amd64.zip` 1.70 GB (portable, CUDA 12/13 libs inside); `OllamaSetup.exe` 1.99 GB | 1.7 GB | OpenAI `/v1`, own `/api` with pull progress | own store (`OLLAMA_MODELS`), GGUF import via Modelfile | llama.cpp-based + own engine; good | **Connect now** (detect `127.0.0.1:11434`); **portable managed in phase 2** (`ollama serve` with `OLLAMA_HOST`, `OLLAMA_MODELS` in app data) |
| **LM Studio** | proprietary (free) | installer only | — | OpenAI on `127.0.0.1:1234` (server must be on) | its own | llama.cpp / MLX runtimes | **Detect/connect only** (done) |
| **Jan** (janhq) | open source (licence file changed over time; check before bundling) | installer `Jan_0.8.8_x64-setup.exe` 545 MB | — | OpenAI on `127.0.0.1:1337` | llama.cpp under the hood | same as llama.cpp | **Connect only, later** (same code as LM Studio, add base URL) |
| **llamafile** (Mozilla) | Apache-2.0 | one `.llamafile` per model; Windows refuses `.exe` over 4 GB, so weights must be separate | small | OpenAI | GGUF | llama.cpp fork, lags upstream; CUDA needs extra DLL | **No** (nothing over plain llama.cpp) |
| **Microsoft Foundry Local** | Microsoft licence | installed with winget/MSI (system install, service) | — | OpenAI (dynamic port, `foundry service status`) | ONNX catalog | ONNX Runtime + CUDA/TensorRT EP | **Detect/connect later**, never install for the user |
| **TabbyAPI + ExLlamaV2/V3** | TabbyAPI AGPL-3.0, ExLlama MIT | Python + PyTorch CUDA (~5 GB), `start.bat` | ~5 GB | OpenAI | EXL2/EXL3 (separate downloads) | fastest single-user decode on RTX for models that fit VRAM | **Advanced, phase 3** (needs a private Python like Nakhla Motion's engine) |
| **vLLM** | Apache-2.0 | no native Windows; WSL2/Docker only | — | OpenAI | HF safetensors/AWQ/GPTQ | best throughput (batching), little gain for one user | **No** (WSL only) |
| **TensorRT-LLM / NIM** | Apache-2.0 / NVIDIA AI Enterprise | TensorRT-LLM dropped native Windows; NIM = containers (WSL2) | many GB | OpenAI (NIM) | engines built per GPU | fastest on NVIDIA, heavy setup | **No** for consumer users |

## Verdict

1. **llama.cpp (CUDA)** stays the default for every NVIDIA card: smallest download for the best speed,
   the Nakhla catalog is GGUF, newest models land there first.
2. **Magnitude** stays as the "bigger models than your card" option (its own list and recommendations).
3. **KoboldCpp** is added now: one signed-by-digest file, no extraction, OpenAI API, and it reads the
   *same model files*, so trying a second engine costs no second model download.
4. **Ollama and LM Studio**: detected and used when the user already runs them (no download).
5. Next: Ollama portable as a managed engine (1.7 GB, own model library with pull progress), Jan/Foundry
   Local connect-only, ExLlama/TabbyAPI for Advanced users with a private Python runtime.

## How the app runs each one

| | Install check | Start | Health | Chat base | Model |
|---|---|---|---|---|---|
| llama.cpp | `--list-devices` must show `CUDA0:` (or Vulkan0) before the build becomes `current.json` | `llama-server -m <gguf> --jinja -c N --host 127.0.0.1 --port P --no-webui [-ctk/-ctv]`, key in `LLAMA_API_KEY` | `GET /health` 200 | `/v1` + Bearer key | file stem |
| Magnitude | offer + SHA-256 + GitHub digest + Authenticode + `_verify-windows-installation` + `--version` | hidden PowerShell host creates a kill-on-close job, then `magnitude serve` (`MAGNITUDE_PORT`) | `GET /health` 200 | `/inference/v1` | Magnitude model id (`models load`) |
| KoboldCpp | size + SHA-256 (GitHub digest) | `koboldcpp.exe --model <gguf> --host 127.0.0.1 --port P --contextsize N --gpulayers -1 --usecuda --skiplauncher --quiet` | `GET /api/v1/model` 200 | `/v1` | file stem |
| Ollama / LM Studio | — | not started by us | `GET /v1/models` 200 | `/v1` | name from `/v1/models` |

The CUDA level comes from `nvidia-smi` ("CUDA Version" or, on newer drivers, "CUDA UMD Version"); when
missing it is derived from the driver branch (≥580 → 13, ≥525 → 12). A driver for CUDA X runs any X.y
build, never a newer major.
