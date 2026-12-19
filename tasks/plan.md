# Implementation Plan: Whisper Model Status & In-App Download

## Overview

Add a Whisper model status indicator (`WhisperModelStatus`) right next to the existing `MCP: Ready` status pill in the desktop browser toolbar (`crates/app/assets/chrome.html`). When the pinned `ggml-large-v3-turbo-q5_0` model is not available locally, the toolbar displays a `Download Model` button that triggers an in-process, single-flight HTTPS download with streaming SHA-256 verification and live progress updates, without blocking the UI thread or requiring external tools (`curl`, Node.js, Python).

## Architecture Decisions

- **Pure-Rust streaming download in `crates/transcription`:** Use `reqwest` (`0.13.5`, `default-features = false`, `features = ["rustls", "stream"]`) and `sha2` (`0.11.3`), both already present in `Cargo.lock`, to stream `MODEL_URL` (`https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin`) to a temporary sibling `.tmp` file, compute SHA-256 incrementally, verify against `MODEL_SHA256` (`394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2`), and atomically rename to `resolve_model_path(app_data_dir)`. Because `TranscriptionWorker::status()` and `WhisperCppTranscriber` check `is_model_ready(&model_path)` dynamically, MCP `transcription_status` and `transcription_start` immediately see the downloaded model without restarting.
- **Shell projection & IPC (`crates/app/src/shell/`):** Mirror the existing `McpStatus` pattern by adding `WhisperModelStatus` (`Ready`, `Missing`, `Downloading { downloaded_bytes, total_bytes }`, `Error { message }`) to `ShellState`, `ShellAction::DownloadWhisperModel` (`#[serde(deny_unknown_fields)]`), and `ShellControl::SetWhisperStatus`. `ShellRuntimeHandle` exposes `set_whisper_status(...)` and a bounded download-request receiver so `main.rs` / `AppRuntime` orchestrates the download off the `tao` event-loop thread.
- **UI placement & states (`crates/app/assets/chrome.html`):** Render `#whisper-pill` and `#whisper-download-btn` adjacent to `#mcp-pill` in `.toolbar`:
  - `ready`: green dot + `Whisper: Ready`, button hidden.
  - `missing`: muted/warn dot + `Whisper: Missing`, `Download Model` button visible.
  - `downloading`: accent/warn dot + `Whisper: <pct>%` (or `Whisper: Downloading...` when `total_bytes` is `None`), button disabled/hidden.
  - `error`: red dot + `Whisper: Error` (tooltip with sanitized error message), `Download Model` button visible for retry.
- **Single-flight & shutdown safety:** Guard against duplicate concurrent downloads, throttle progress updates to avoid flooding the chrome `WebView` IPC, clean up temporary `.tmp` files on error/cancellation, and abort any in-flight download on app shutdown. Never leak local filesystem paths in UI error messages.

## Dependency Graph

```text
Task 1: crates/transcription (MODEL_URL, MODEL_SHA256, streaming download + SHA-256 + atomic rename)
   │
   ▼
Task 2: crates/app/src/shell + chrome.html (WhisperModelStatus, ShellAction, toolbar pill & button)
   │
   ▼
Task 3: crates/app/src/lifecycle.rs + main.rs (startup check, single-flight download wiring, shutdown cleanup)
```

## Task List

### Phase 1: Model Downloader (`crates/transcription`)
- [ ] Task 1: Add pinned model URL/checksum constants and streaming SHA-256 downloader in `crates/transcription`

### Checkpoint: Phase 1
- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy -p transcription --all-targets -- -D warnings` passes
- [ ] `cargo test -p transcription` passes (offline mock HTTP server tests for success, checksum mismatch, and HTTP error cleanup)

### Phase 2: Shell State, IPC & Chrome UI (`crates/app`)
- [ ] Task 2: Add `WhisperModelStatus`, `ShellAction::DownloadWhisperModel`, and toolbar UI in `chrome.html`

### Checkpoint: Phase 2
- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy -p app --all-targets -- -D warnings` passes
- [ ] `cargo test -p app --test shell_controller` passes

### Phase 3: Runtime Wiring & Verification (`crates/app` + Docs)
- [ ] Task 3: Wire startup model check and single-flight download orchestration in `AppRuntime` / `main.rs` and update `DEPENDENCIES.md`

### Checkpoint: Complete
- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] `cargo test --workspace` passes
- [ ] `cargo check --workspace` passes

## Risks and Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Partial download left on disk after crash or cancel | Medium | Download to `<dest>.tmp.<pid>` and atomically rename only after SHA-256 verification; remove temp file via drop guard on error/abort. |
| Duplicate download triggered by rapid clicks | Low | Disable/hide button in `chrome.html` during `downloading` state and enforce single-flight guard in Rust. |
| UI thread blocked or flooded by chunk progress events | Medium | Run `reqwest` stream on Tokio worker; throttle `set_whisper_status` updates (e.g., every >=1% change or >=200 ms). |
| Leaking local paths in UI or logs | Medium | Sanitize `WhisperModelStatus::Error { message }` to omit filesystem paths (matching `whisper.rs` convention). |
