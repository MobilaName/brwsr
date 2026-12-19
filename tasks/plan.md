# Implementation Plan: OS-Level Call Audio Transcription (`whisper.cpp` + `ggml-large-v3-turbo-q5_0`)

## Overview

Add OS-level device and browser-call audio capture paired with local `whisper.cpp` transcription (pinned to model `ggml-large-v3-turbo-q5_0`) so an AI agent connected via MCP can join or observe calls in Agent Browser and read live transcripts. All audio capture, resampling, chunking, and inference stay in-process in Rust without any Node.js or Python runtime dependency, following `AGENTS.md`, `SECURITY.md`, and `MCP_SPEC.md`.

## Architecture Decisions

- **Dedicated `crates/transcription` crate:** Isolate `whisper-rs` (`whisper.cpp` bindings) and OS-level audio capture behind `AudioCaptureBackend` and `TranscriberBackend` traits in a new workspace crate `crates/transcription`. This keeps `browser-engine-wry` focused on WebViews and allows `mcp-server` and `app` to test the full transcription pipeline deterministically with mock backends in CI without requiring a 574 MB model file or live audio hardware.
- **Pinned model `ggml-large-v3-turbo-q5_0`:** Standardize on `ggml-large-v3-turbo-q5_0.bin` (resolved via `AGENT_BROWSER_WHISPER_MODEL_PATH` override or `<app_data_dir>/models/ggml-large-v3-turbo-q5_0.bin`). Never commit the binary model to git and never silently download 574 MB on app startup; provide `scripts/fetch-whisper-model.sh` for explicit download + SHA-256 verification, and report model readiness in `transcription_status`.
- **OS-level audio capture per platform:**
  - **macOS (`#[cfg(target_os = "macos")]`):** Capture system/call output audio via Apple `ScreenCaptureKit` (`SCStream` audio capture, supported on macOS 13.0+) and microphone input via `cpal`, enabling Metal GPU acceleration in `whisper-rs`.
  - **Windows / Linux (`#[cfg(target_os = "...")]`):** Gate `cpal` (WASAPI loopback on Windows; PulseAudio/PipeWire input on Linux) behind target-OS `#[cfg]` modules and explicitly document them as **code present, unverified on host** per `AGENTS.md`.
- **Thread & memory discipline:** OS audio callbacks push into a bounded lock-free/non-blocking ring buffer (normalized to 16 kHz mono `f32` PCM). A dedicated `TranscriptionWorker` thread runs RMS silence gating and `whisper-rs` inference—never blocking the `tao` UI thread or Tokio async reactor. Transcript segments are stored in a bounded per-session ring buffer (`2000` segments max), never persisted to SQLite (`ARCHITECTURE.md` §10) and never logged (`SECURITY.md` §5, §7).
- **Four new MCP tools:** Expose `transcription_status`, `transcription_start`, `transcription_read`, and `transcription_stop` in `crates/mcp-server` (`registry.rs`, `handlers.rs`, `MCP_SPEC.md`, and `tools_list_golden.json`), routed through `TranscriptionHandle` attached to `AppRuntime` alongside `BrowserHandle`.

## Task List

### Phase 1: Foundation (`crates/transcription` Core & Worker)
- [ ] Task 1: Scaffold `crates/transcription` with domain types, `ggml-large-v3-turbo-q5_0` model locator, and bounded PCM ring buffer
- [ ] Task 2: Implement `AudioCaptureBackend`/`TranscriberBackend` traits, 16 kHz resampler, RMS energy gate, and `TranscriptionWorker`/`TranscriptionHandle`

### Checkpoint: Foundation
- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] `cargo test -p transcription` passes

### Phase 2: Native `whisper.cpp` & OS-Level Audio Capture
- [ ] Task 3: Integrate `whisper-rs` (`metal` on macOS) for `ggml-large-v3-turbo-q5_0.bin` and add `scripts/fetch-whisper-model.sh`
- [ ] Task 4: Implement macOS `ScreenCaptureKit` system-audio + `cpal` microphone capture and `#[cfg]`-gated Windows/Linux backends

### Checkpoint: Native Audio & Whisper
- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] `cargo test -p transcription` passes

### Phase 3: MCP Tools, App Lifecycle, & macOS Packaging
- [ ] Task 5: Add `transcription_status`, `transcription_start`, `transcription_read`, and `transcription_stop` to `mcp-server` and `MCP_SPEC.md`
- [ ] Task 6: Wire `TranscriptionHandle` into `AppRuntime` (`lifecycle.rs`) and update macOS `Info.plist` / `entitlements.plist` / `macos_packaging.rs`

### Checkpoint: MCP & App Integration
- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] `cargo test -p mcp-server -p app` passes

### Phase 4: Security Verification & Documentation
- [ ] Task 7: Add transcript log-redaction security tests (`tests/security/logs_and_masking.rs`) and end-to-end MCP transcription test
- [ ] Task 8: Update `DECISIONS.md` (new ADR), `ARCHITECTURE.md`, `DEPENDENCIES.md`, `docs/PLATFORMS.md`, and `docs/PACKAGING_MACOS.md`

### Checkpoint: Complete
- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] `cargo test --workspace` passes
- [ ] `cargo check --workspace` passes

## Risks and Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| `whisper-rs` C++/CMake/Metal build issues or slow compile | Medium | Pin exact `whisper-rs` version in `Cargo.toml` / `Cargo.lock`; gate `metal` feature to `#[cfg(target_os = "macos")]`; verify build early in Task 3. |
| macOS Screen Recording / System Audio TCC prompt blocks headless CI | High | Keep CI tests on `MockAudioCapture` + `MockTranscriber`; test real `ScreenCaptureKit` + `ggml-large-v3-turbo-q5_0` via a gated local/manual smoke test. |
| 574 MB `ggml-large-v3-turbo-q5_0.bin` missing on user/CI machine | Medium | Report `model_ready: false` in `transcription_status` and return path-free `ENGINE_ERROR` on `transcription_start`; provide `scripts/fetch-whisper-model.sh` with SHA-256 verification. |
| Transcript text accidentally logged via `tracing` | High | Never pass transcript text or audio samples to `tracing` macros; enforce via `tests/security/logs_and_masking.rs`. |
| Windows/Linux audio backends cannot be compiled or tested on macOS host | Medium | Gate behind `#[cfg(target_os = "...")]` and document explicitly as unverified on host in `docs/PLATFORMS.md`. |

## Open Questions

- None (model pinned to `ggml-large-v3-turbo-q5_0` per user directive).
