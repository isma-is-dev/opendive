# Visual Perception, Local Inference and Benchmarks — Research

OpenCode Companion: desktop computer-use assistant. Research date: 2026-12-15. Claims verified against live repository/documentation sources unless explicitly marked "unverified". Public doc — English.

## 1. Local inference engines

### llama.cpp — https://github.com/ggml-org/llama.cpp
License: MIT (repo). C/C++ LLM/VLM inference engine built on ggml; single-file GGUF format (weights, tokenizer, metadata), with an `mmproj` projector sidecar for vision models such as Qwen2.5-VL. Quantizations roughly 1.5-bit to 8-bit (Q4_K_M is the commonly shipped default); a quantized 7B-class VLM needs on the order of single-digit GBs of VRAM/RAM — exact figures unverified, depends on quant and context size. Hardware: CPU (AVX2/AVX512/AMX x86, ARM NEON/Accelerate, Metal on Apple Silicon first-class), CUDA, HIP (AMD), Vulkan, SYCL; CPU+GPU hybrid inference for models larger than VRAM. Platforms: Windows/Linux/macOS; prebuilt via WinGet/Homebrew/Docker. Rust integration: `llama serve` exposes an OpenAI-compatible HTTP API (`GET /v1/models`, `POST /v1/chat/completions`, `/v1/completions`, `/v1/embeddings`, `/v1/responses`, Anthropic-style `/v1/messages`) on localhost — drop-in for OpenAI SDK clients; the C `llama.h` FFI is callable from Rust (no official Rust crate in the repo; community crates unverified).

### Ollama — https://github.com/ollama/ollama
License: MIT (repo). Desktop model runner with a built-in model library (Qwen, Gemma, DeepSeek, gpt-oss, …); serves models on `http://localhost:11434`. Native API `/api/*` plus OpenAI-compatible `/v1/chat/completions` (vision via base64 image content, tool calling, JSON mode, streaming); local requests need no API key. Rust integration: HTTP-only from Rust (no official Rust client verified); or shell out to the `ollama` CLI (`ollama run`, `ollama serve`).

### ONNX Runtime — https://github.com/microsoft/onnxruntime
License: MIT (repo). Cross-platform ML inference accelerator; execution providers for CPU, CUDA, DirectML, WebGPU, TensorRT, OpenVINO. Rust: the official bindings under `microsoft/onnxruntime/tree/main/rust` (`onnxruntime-sys`, `onnxruntime`) are explicitly experimental ("work in progress; not complete/working/safe"); practical Rust crates are `pykeio/ort` (Apache-2.0) and `onyxrt` (MIT, targets ONNX Runtime C API v32 / 1.32+). Rust integration: in-process loading of local `.onnx` models; no built-in HTTP server (wrap it yourself); best fit for ONNX-exported vision encoders/detectors (e.g. YOLO).

## 2. Vision-language models and screen parsing

### UI-TARS / UI-TARS-desktop — ByteDance Seed
Model repo: https://github.com/bytedance/UI-TARS (Apache-2.0). Desktop app: https://github.com/bytedance/UI-TARS-desktop (Apache-2.0; **archived by owner Nov 9, 2026, read-only** — verified on GitHub). Paper arxiv:2501.12326; UI-TARS-2 report arxiv:2509.02544. VLM that emits chain-of-thought reasoning plus GUI actions (click coordinates, hotkeys, text entry) from screenshots.
- Weights: HF `ByteDance-Seed/UI-TARS-1.5-7B` (HF card license apache-2.0) and `bytedance-research/UI-TARS-72B-DPO` (Apache 2.0 per third-party coverage; HF card license not re-verified here). HF card for UI-TARS-1.5-7B lists 8B params — reason unverified.
- Benchmarks (as printed in the UI-TARS README; reproduced runs unverified): OSWorld UI-TARS-1.5 42.5 vs 1.5-7B 27.5 vs 72B-DPO 24.6; ScreenSpotPro 61.6 vs 49.6 vs 38.1.
- Hardware: quantized 7B ~6–10 GB VRAM estimate (unverified); 72B needs multi-GPU.
- Integration: UI-TARS Desktop configures a VLM base URL/key/model name; Agent TARS ships CLI + Web UI + MCP tools. From Rust: HTTP client to a served OpenAI-compatible VLM endpoint, or run the desktop app as a local operator (Windows/macOS; browser operator supported).

### ShowUI — NUS Show Lab / Microsoft
Repo: https://github.com/showlab/ShowUI (Apache-2.0). Paper arxiv:2411.17465 (CVPR 2025). HF model `showlab/ShowUI-2B` — card says MIT (**license discrepancy vs Apache-2.0 repo, unresolved**). 2B vision-language-action model on Qwen2-VL-2B; outputs coordinates/actions from screenshots; 75.1% zero-shot screenshot grounding accuracy per paper; UI-guided token selection cuts 33% redundant tokens for 1.4× speedup. vLLM inference supported. Variants: ShowUI-π (dragging, ~500M per third-party summary — unverified), ShowUI-Aloha. Rust integration: serve with vLLM or another VLM server and speak OpenAI-compatible HTTP; no Rust bindings known (unverified).

### ScaleCUA — OpenGVLab
Repo: https://github.com/OpenGVLab/ScaleCUA (Apache-2.0 — LICENSE verified). Paper arxiv:2509.15221 (ICLR 2026 Oral); cross-platform (Windows/macOS/Ubuntu/Android/iOS/Web). Benchmarks: OSWorld-G 60.6%, WebArena-Lite-v2 47.4%, MMBench-GUI L1-Hard 94.4% (ScaleCUA-32B); +10.7 on ScreenSpot-Pro over baseline (paper claim). Models on HF (Qwen2.5-VL/InternVL based). Evaluation suite serves models via vLLM with an OpenAI-compatible API (`http://127.0.0.1:10028/v1/chat/completions` in their eval config). Rust integration: HTTP client to the vLLM-served model.

### OmniParser v2 — Microsoft
Repo: https://github.com/microsoft/OmniParser (CC-BY-4.0 per GitHub license metadata; README links MIT — **discrepancy**). Paper arxiv:2408.00203; V2 released Feb 2025; release v.2.0.1 (Sep 2025). Parses a screenshot into interactable regions + function captions, turning any LLM into a grounding agent.
- Model weights (separate licenses, verified on HF model card `microsoft/OmniParser-v2.0`): `icon_detect` (YOLOv8-based) AGPL-3.0 — **avoid in proprietary products**; `icon_detect_v3` (YOLOv9-E) MIT; `icon_caption` (Florence-2) MIT. `icon_detect_v3` + `icon_caption` = fully MIT pipeline.
- Performance: ~60% lower latency than V1 (~0.6 s/frame on A100, ~0.8 s on RTX 4090 per HF card); ScreenSpot Pro 39.6 avg accuracy with GPT-4o (vs 0.8 baseline).
- Hardware: CUDA GPU recommended; CPU possible only via ONNX export (export path unverified for these weights).
- Rust integration: reference implementation is Python/torch; run as a local sidecar (HTTP or stdio) from Rust, or export detector/captioner to ONNX and run with `ort`/`onyxrt` (ONNX path unverified).

## 3. Web automation guidance and benchmarks

### Playwright — Microsoft
Repo: https://github.com/microsoft/playwright (Apache-2.0). Chromium/Firefox/WebKit automation; Node/Python/.NET/Java. AI-agent angle: Playwright MCP server (`@playwright/mcp`) gives agents structured browser control via accessibility snapshots; CLI targets coding agents. From Rust: no official Rust bindings (unverified); drive via `playwright` CLI/MCP subprocess, or WebDriver BiDi over HTTP. Role: web-domain fallback; deterministic locators always beat pixels.

### OSWorld — XLANG Lab (HKU)
Repo: https://github.com/xlang-ai/OSWorld (Apache-2.0); OSWorld 2.0: https://github.com/xlang-ai/OSWorld-V2 (Apache-2.0, arxiv:2606.29537). v1: 369 real computer tasks (361 excluding Google Drive) on Ubuntu/Windows/macOS VMs; humans ~72.36%, best published model 12.24% (paper), failures dominated by GUI grounding. v2: 108 long-horizon tasks (human median ~1.6 h/task); Claude Opus 4.8 (max thinking, 500 steps) 20.6% binary completion per osworld-v2.xlang.ai; public leaderboard shows later Claude Opus 5 variants up to ~44% (official status varies — unverified). Role: primary desktop benchmark to run OpenCode Companion against.

### WindowsAgentArena — Microsoft
Repo: https://github.com/microsoft/WindowsAgentArena (MIT, arxiv:2409.08264, ICML 2025). 150+ tasks (154 initial) in real Windows 11 VMs; Navi agent 19.5% vs human 74.5%; parallelizable on Azure (~20 min full run). Perception: Navi configs combine OmniParser set-of-marks with the UIA accessibility tree; `--a11y-backend uia` recommended (`mixed-omni` + `uia` gave best results; `win32` backend faster but less accurate). Third-party leaderboard lists UI-TARS-2 at 50.6% on WAA (benchmarkalmanac — claimed/labs number, **not independently verified**).

## 4. Platform accessibility and capture APIs

### Windows — UI Automation (UIA)
https://learn.microsoft.com/en-us/windows/win32/winauto/ui-automation-specification. COM-based framework since Windows XP; desktop-rooted tree of automation elements (raw/control/content views), control types, control patterns (Invoke, Value, Text, …), cross-process events. C++ `UIAutomation.h` / .NET `UIAutomationClient`; Rust would FFI to `UIAutomationCore.dll` (community crates unverified). No communication between processes started by different users ("Run as"). Capture: `Windows.Graphics.Capture` exists as a frame-oriented display/window API per secondary sources (API details unverified in this session). Restrictions: secure/locked desktop blocks input injection; custom-drawn/Electron/Flutter expose only partial trees; elevated apps need an elevated client.

### macOS — AXUIElement + ScreenCaptureKit
AXUIElement: https://developer.apple.com/documentation/applicationservices/axuielement (macOS 10.2+). Tree of accessibility objects; attributes, actions (`AXUIElementPerformAction`), notifications (`AXObserver`); requires the Accessibility permission (System Settings → Privacy & Security → Accessibility), checked via `AXIsProcessTrusted`/`AXIsProcessTrustedWithOptions`. Rust binding: `axuielement` crate (docs.rs v0.10).
ScreenCaptureKit: https://developer.apple.com/documentation/screencapturekit (macOS 12.3+; `SCScreenshotManager.captureImage` macOS 15.2+, `captureScreenshot` macOS 26.0+). Captures displays/windows/apps as CGImage/CMSampleBuffer with per-app content filters; first run prompts Screen Recording permission and requires an app restart; replaces ReplayKit. Restrictions: permission-gated; sandboxed apps limited; no pixel capture without user consent.

### Linux — AT-SPI
AT-SPI2 over D-Bus (`at-spi2-core`, `libatspi`, `pyatspi`): roles, states, bounds, actions (click/toggle/press), text; per-application trees exposed by Gtk/Qt/LibreOffice/browsers when accessibility is enabled. Restrictions: Wayland + sandboxing (Flatpak) severed the direct tree-to-compositor link — clients can't verify an event's origin (LWN 2024); custom-drawn controls expose little; `NO_AT_BRIDGE`/toolkit env vars may be required.

### Linux — XDG Desktop Portal + PipeWire
ScreenCast portal `org.freedesktop.portal.ScreenCast` (v6 per flatpak.github.io docs): `CreateSession`, `SelectSources`, `Start` (user picker dialog), `OpenPipeWireRemote` (fd over D-Bus); cursor modes hidden/embedded/metadata; entitlements gate access. `RemoteDesktop` portal is a separate interface for pointer/keyboard input — capture does **not** imply control. PipeWire carries the stream (nodes/buffers; node IDs are recyclable, so v6 recommends `pipewire-serial` targeting). Wayland restriction: ordinary clients cannot read other apps' pixels; portal + compositor mediation is the only supported path (X11 allowed `XGetImage`-style grabs). Availability and window-picker support vary by compositor backend (gnome/kde/wlr).

## 5. Recommendation — OpenCode Companion perception architecture

Tiered perception, cheapest and most deterministic first:

1. **Deterministic native actions first.** Keyboard shortcuts, menu accelerators, CLI commands, application-specific automation (shell, editor APIs). Attempt before anything visual: zero perception cost, zero hallucination.
2. **Semantic UI tree second.** Platform accessibility API — UIA on Windows, AXUIElement on macOS, AT-SPI on Linux — read roles/names/bounds/states and invoke actions by semantics, not pixels. Subscribe to platform events (UIA events, AX notifications, AT-SPI signals) so the assistant reacts to focus/state changes instead of polling frames.
3. **Visual grounding / OCR fallback third.** When the tree is missing or unreliable (custom-drawn, partial Electron, games), capture the screen via the platform capture API and run a local stack: OmniParser v2 (MIT `icon_detect_v3` + MIT `icon_caption`) proposes interactable regions; a quantized 7B VLM (UI-TARS-1.5 / Qwen2.5-VL via llama.cpp or Ollama) selects the action, prompted with region crops. Avoid AGPL-3.0 `OmniParser icon_detect`.
4. **Continuous local perception.** Cheap frame diffing + region/perceptual hashing on every captured frame; invoke the VLM pipeline only when a region of interest changes or on explicit request. Hash cache of UI regions avoids re-grounding static elements. Everything runs locally — no screenshots leave the machine.

**Rust integration.** Prefer HTTP OpenAI-compatible endpoints for VLMs (llama.cpp `llama-server`, Ollama `localhost:11434/v1`); CLI/subprocess for Playwright (web) and platform capture tools; in-process ONNX via `ort`/`onyxrt` only for small exported detectors where latency matters. Keep the VLM behind a feature flag: a quantized 7B VLM still needs ~6–10 GB VRAM (estimate, unverified) and is overkill for deterministic tasks.

**License preference:** MIT/Apache-2.0 code with MIT model weights.

## Sources

- llama.cpp: https://github.com/ggml-org/llama.cpp (MIT; /v1/chat/completions per tools/server README)
- Ollama: https://github.com/ollama/ollama (MIT); docs https://docs.ollama.com/api (localhost:11434, /v1 OpenAI-compatible, vision support)
- ONNX Runtime: https://github.com/microsoft/onnxruntime (MIT); Rust bindings https://github.com/microsoft/onnxruntime/tree/main/rust (experimental), https://github.com/pykeio/ort (Apache-2.0), https://github.com/SunDoge/onyxrt (MIT)
- UI-TARS: https://github.com/bytedance/UI-TARS (Apache-2.0, arxiv:2501.12326, UI-TARS-2 arxiv:2509.02544); weights https://huggingface.co/ByteDance-Seed/UI-TARS-1.5-7B (apache-2.0), https://huggingface.co/bytedance-research/UI-TARS-72B-DPO
- UI-TARS-desktop: https://github.com/bytedance/UI-TARS-desktop (Apache-2.0; archived read-only by owner Nov 9, 2026 — verified on GitHub); quick start https://github.com/bytedance/UI-TARS-desktop/blob/main/docs/quick-start.md
- ShowUI: https://github.com/showlab/ShowUI (Apache-2.0, arxiv:2411.17465, CVPR 2025); model https://huggingface.co/showlab/ShowUI-2B (card states MIT — discrepancy vs repo)
- ScaleCUA: https://github.com/OpenGVLab/ScaleCUA (Apache-2.0 verified, arxiv:2509.15221, ICLR 2026); eval API example https://github.com/OpenGVLab/ScaleCUA/blob/main/evaluation/README.md
- OmniParser v2: https://github.com/microsoft/OmniParser (repo license metadata CC-BY-4.0; README links MIT — discrepancy); weights https://huggingface.co/microsoft/OmniParser-v2.0 (icon_detect AGPL-3.0, icon_detect_v3 MIT, icon_caption MIT); blog https://www.microsoft.com/en-us/research/articles/omniparser-v2-turning-any-llm-into-a-computer-use-agent/ (0.6 s/frame A100, 0.8 s 4090, ScreenSpot Pro 39.6 with GPT-4o)
- Playwright: https://github.com/microsoft/playwright (Apache-2.0); MCP https://playwright.dev/mcp
- OSWorld: https://github.com/xlang-ai/OSWorld (Apache-2.0); OSWorld-V2 https://github.com/xlang-ai/OSWorld-V2 (Apache-2.0, arxiv:2606.29537); results https://osworld-v2.xlang.ai/ (humans ~72.36% v1 per paper; v2 Claude Opus 4.8 20.6% binary at 500 steps)
- WindowsAgentArena: https://github.com/microsoft/WindowsAgentArena (MIT, arxiv:2409.08264); Navi 19.5% vs human 74.5%; UIA backend configs per README; UI-TARS-2 50.6% claim via https://www.benchmarkalmanac.com/benchmarks/windows-agent-arena/ (third-party, unverified)
- Windows UIA: https://learn.microsoft.com/en-us/windows/win32/winauto/ui-automation-specification
- macOS AX: https://developer.apple.com/documentation/applicationservices/axuielement; AX trust https://developer.apple.com/documentation/applicationservices/1460720-axisprocesstrusted; Rust binding https://docs.rs/axuielement/latest/axuielement
- macOS ScreenCaptureKit: https://developer.apple.com/documentation/screencapturekit (macOS 12.3+; captureImage 15.2+, captureScreenshot 26.0+)
- Linux AT-SPI: https://www.freedesktop.org/wiki/Accessibility/AT-SPI2; LWN on Wayland/sandboxing limits https://lwn.net/Articles/971541; Ubuntu stack docs https://ubuntu.com/desktop/docs/en/26.04/explanation/accessibility-stack
- XDG Desktop Portal ScreenCast v6: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html; RemoteDesktop portal https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html
- PipeWire/portal Wayland capture: https://linuxjunkies.org/guides/wayland-screen-sharing; https://etducky.com/blog/wayland-screen-capture-portal-pipewire; https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.impl.portal.ScreenCast.html (pipewire-serial v6)
