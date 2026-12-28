# Echo comparison and local vision integration

Reference snapshot: [deegolol/echo at 7b57c7d](https://github.com/deegolol/echo/tree/7b57c7d4aa9463981968cca895da0ef5b35f9e6d). OpenDive baseline: develop at 073a525. Observations from the public source and docs; upstream benchmark numbers are not OpenDive results.

## Feature inventory and implementation plan

| Area | Echo public implementation | OpenDive baseline | Direction |
| --- | --- | --- | --- |
| Local visual grounding | UI Automation first, local point model, crop refinement | Accessibility and OCR, generic bounding-box adapter | Opt-in local point adapter, PNG CLI, image preview and Live highlight here. The Live tool is read-only and returns no coordinates to the planner. Next: test crop/refinement and ambiguity before any separately authorized pointer execution. |
| Desktop HUD | Native Rust orb, cursor feedback, draggable note cards, per-monitor bounds | Tauri overlay, cursor, status, questions and annotations | Default compact top orb, isolated permission decision window and exact coordinate ownership at monitor seams. Next: scoped draggable persistent cards, reduced-motion and native visual audit. |
| Control | User input takeover, pause, double Escape, confirmations | Permission engine, emergency stop, generation checks, local/focused controls | Global input arbitration is valuable but platform-specific; investigate Windows injected-input detection, Linux/macOS permissions and rejection semantics before shipping. Never bypass confirmations. |
| Voice | Local ASR, TTS, AEC and adaptive end-of-turn | HTTP/CLI adapters, VAD, Hex support, streaming mock and partials | Session-only local speech output mute/unmute controls without model calls. Benchmark opt-in Parakeet/candidate TTS adapters, echo cancellation, adaptive end-of-turn. Preserve existing providers and interruption semantics. |
| Model planning | Separate planner, vision stream, local models and early work | Model-agnostic router, OpenCode, deterministic fast paths, permission-bound executor | Add isolated capabilities and measuring, then safe streaming action batches with generation checks. Do not speculatively send, submit, delete or type into stale focus. |
| Windows/Linux | Native clients plus Python brain | Rust platform trait, Windows support and experimental Linux/macOS | Keep existing platform contracts. Compare Linux accessibility (AT-SPI) and Wayland portals, do not claim portable parity until validated. |
| File/document automation | Sandboxed scripts, office formats, undo | Typed platform actions and MCP extension model | Prefer scoped, read-only document tools and explicit permission, transactional writes and undo; no arbitrary script execution in the model loop. |
| Workflow shortcuts | Deterministic operations and replay, app notes | Deterministic intent routing | Consider explicit opt-in replay with scrubbed parameters, freshness, cancellation, safe action classes and re-authorization. |
| Distribution | Per-user installer, separately downloaded model assets | Unsigned preview, no auto-update | Preserve user choice. Future opt-in installer/model management needs license, checksum, signing, storage and hardware verification. |
| Benchmarks | Local desktop grounding and LiveStage reported by Echo | OpenDive mock and limited real-platform runs | Reproduce independent fixtures before comparing scores; never transplant a reported result. |

## Opt-in point grounding

Install and configure an external local llama-server and model independently, following the [Echo model card](https://github.com/deegolol/echo/blob/7b57c7d4aa9463981968cca895da0ef5b35f9e6d/MODEL-CARD.md). Pick an actual model alias, e.g. `echo-vision-1`. The current adapter uses the plain-text normalized coordinate protocol and PNG transport; no weights, projectors, downloads, installer scripts, or model cache are included.

For an explicitly selected, non-sensitive PNG fixture:

```bash
opendive --json ground-image --image fixture.png --port 8081 --model echo-vision-1 "the Save button"
```

The client only connects to literal 127.0.0.1, never a remote URL. Server trust remains the operator's responsibility. The command returns a predicted point in image pixels, represented as a one-pixel marker with no confidence estimate. It does not record the desktop, move the cursor, click, upload to a cloud, or add any permanent model account. Malformed coordinates fail rather than being clamped into a plausible action.

The desktop Guide panel also permits an explicit, session-only opt-in for Live visual guidance. The tool is advertised only while enabled, goes through the capture authorization and executor, compares the foreground and nearby target pixels after the model returns, and draws a transient marker without exposing coordinates or issuing a click. A changed target is rejected. The mock request verifies the wire contract; actual hardware, real model behavior with PNG inputs and zoom-pass accuracy remain to test. No large model is required to exercise parser or mock tests.

## Default minimal interaction

The primary-monitor orb appears at the top, starts paused, and offers explicit Start or Stop. Right-click or Shift+F10 opens settings on demand. A dedicated decision window appears only for pending permissions during minimal operation, and does not approve any action without a conscious button press. Existing chat and other tools remain available on demand. Voice output can be muted or restored with the explicit English/Spanish commands or settings/tray control; this does not change microphone capture state.

## License boundary

Echo's code is MIT, with separate notices for Freefall and Echo contributors. See upstream [LICENSE](https://github.com/deegolol/echo/blob/7b57c7d4aa9463981968cca895da0ef5b35f9e6d/LICENSE), [NOTICE](https://github.com/deegolol/echo/blob/7b57c7d4aa9463981968cca895da0ef5b35f9e6d/NOTICE) and [CREDITS](https://github.com/deegolol/echo/blob/7b57c7d4aa9463981968cca895da0ef5b35f9e6d/CREDITS.md). The model card states Apache 2.0 for the checkpoint; separately identified training datasets and voice/model dependencies have mixed terms (including CC BY 4.0). This PR implements the protocol and HUD refinement independently using OpenDive's own code. It does not copy upstream source, artwork, datasets, model weights, benchmarks, screenshots, model installation code, nor redistribute third-party dependencies. Future imports must check each component's applicable license and notices before incorporation, rather than assuming the repository license covers everything.
