# Task Checklist: Whisper Model Status & In-App Download

## Task 1: Add pinned model URL/checksum constants and streaming SHA-256 downloader in `crates/transcription`

**Description:** Add `MODEL_URL` and `MODEL_SHA256` constants to `crates/transcription/src/model.rs` (matching `scripts/fetch-whisper-model.sh`) and implement an async streaming model downloader in `crates/transcription/src/download.rs` using `reqwest` (`rustls`, `stream`) and `sha2`. The downloader must create parent directories, stream to a temporary sibling file, report `(downloaded_bytes, total_bytes)` progress, verify SHA-256, atomically rename to the destination path, and clean up the temporary file on any failure or cancellation.

**Acceptance criteria:**
- [x] `MODEL_URL` and `MODEL_SHA256` are defined and exported from `crates/transcription`.
- [x] `download_model` streams to a `.tmp` file, verifies SHA-256 before atomic rename, and removes the `.tmp` file on HTTP error, I/O error, or checksum mismatch.
- [x] Offline tests using a local `tokio::net::TcpListener` mock server verify successful download + progress callbacks, checksum mismatch rejection + cleanup, and HTTP 404/500 failure + cleanup.

**Verification:**
- [x] `cargo test -p transcription`
- [x] `cargo clippy -p transcription --all-targets -- -D warnings`

**Dependencies:** None

**Files likely touched:**
- `crates/transcription/Cargo.toml`
- `crates/transcription/src/model.rs`
- `crates/transcription/src/download.rs` (new)
- `crates/transcription/src/lib.rs`

**Estimated scope:** Medium (4 files)

---

## Checkpoint: After Task 1
- [x] `cargo fmt --all -- --check`
- [x] `cargo clippy -p transcription --all-targets -- -D warnings`
- [x] `cargo test -p transcription`

---

## Task 2: Add `WhisperModelStatus`, `ShellAction::DownloadWhisperModel`, and toolbar UI in `chrome.html`

**Description:** Extend `crates/app/src/shell/mod.rs` and `crates/app/src/shell/chrome.rs` with `WhisperModelStatus` (`Ready`, `Missing`, `Downloading { downloaded_bytes, total_bytes }`, `Error { message }`), `ShellState::whisper_status`, `ShellAction::DownloadWhisperModel`, `ShellControl::SetWhisperStatus`, and `ShellRuntimeHandle::set_whisper_status` + download-request receiver. Update `crates/app/assets/chrome.html` to render the Whisper status pill next to `#mcp-pill` and a `Download Model` button when the model is `missing` or `error`.

**Acceptance criteria:**
- [x] `ShellState` serializes `whisper_status` cleanly and `ShellAction::from_json(r#"{"type":"download_whisper_model"}"#)` parses while rejecting unknown fields.
- [x] `chrome.html` displays `#whisper-pill` next to `#mcp-pill` with distinct visual states for `ready`, `missing`, `downloading` (percentage when `total_bytes` is known), and `error`.
- [x] `Download Model` button is visible in `missing` and `error` states, hidden/disabled during `downloading` and `ready`, and posts `{ type: "download_whisper_model" }` via `window.ipc.postMessage`.

**Verification:**
- [x] `cargo test -p app --test shell_controller`
- [x] `cargo clippy -p app --all-targets -- -D warnings`

**Dependencies:** Task 1

**Files likely touched:**
- `crates/app/src/shell/mod.rs`
- `crates/app/src/shell/chrome.rs`
- `crates/app/assets/chrome.html`
- `crates/app/tests/shell_controller.rs`

**Estimated scope:** Medium (4 files)

---

## Checkpoint: After Task 2
- [x] `cargo fmt --all -- --check`
- [x] `cargo clippy -p app --all-targets -- -D warnings`
- [x] `cargo test -p app --test shell_controller`

---

## Task 3: Wire startup model check and single-flight download orchestration in `AppRuntime` / `main.rs` and update `DEPENDENCIES.md`

**Description:** Expose `whisper_model_path()` / `is_whisper_model_ready()` on `AppRuntime` in `crates/app/src/lifecycle.rs`, and wire `crates/app/src/main.rs` to set the initial `WhisperModelStatus` (`Ready` or `Missing`) on boot, handle `DownloadWhisperModel` requests with a single-flight Tokio task that throttles progress updates to `ShellRuntimeHandle::set_whisper_status`, sanitizes error messages, and aborts cleanly on window close or termination signal. Document `reqwest` (`rustls`, `stream`) and `sha2` in `DEPENDENCIES.md`.

**Acceptance criteria:**
- [x] On desktop launch, `WhisperModelStatus` reflects actual model presence (`Ready` if `is_model_ready`, `Missing` otherwise) next to `MCP: Ready`.
- [x] Clicking `Download Model` triggers a single-flight download, updates progress in the toolbar, transitions to `Ready` on completion (making `transcription_status` report `model_ready: true`), and surfaces a sanitized `Error` state on failure.
- [x] Closing the app cancels any in-flight download cleanly without leaving orphan tasks or partial model files.
- [x] `DEPENDENCIES.md` documents the production use of `reqwest` (`rustls`, `stream`) and `sha2`.

**Verification:**
- [x] `cargo fmt --all -- --check`
- [x] `cargo clippy --workspace --all-targets -- -D warnings`
- [x] `cargo test --workspace`
- [x] `cargo check --workspace`

**Dependencies:** Task 1, Task 2

**Files likely touched:**
- `crates/app/src/lifecycle.rs`
- `crates/app/src/main.rs`
- `crates/app/tests/app_lifecycle.rs`
- `DEPENDENCIES.md`

**Estimated scope:** Medium (3-4 files)

---

## Checkpoint: Complete
- [x] `cargo fmt --all -- --check`
- [x] `cargo clippy --workspace --all-targets -- -D warnings`
- [x] `cargo test --workspace`
- [x] `cargo check --workspace`
