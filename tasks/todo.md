# Task Checklist: OS-Level Call Audio Transcription (`whisper.cpp` + `ggml-large-v3-turbo-q5_0`)

## Phase 1: Foundation (`crates/transcription` Core & Worker)

### Task 1: Scaffold `crates/transcription` with domain types, model locator, and bounded PCM ring buffer
- **Description:** Create `crates/transcription` and register it in workspace `Cargo.toml`. Define `AudioSource` (`System`, `Microphone`, `Both`), `TranscriptSegment` (`seq`, `start_ms`, `end_ms`, `text`, `source`), `TranscriptionStatus`, `TranscriptionSessionState`, `MODEL_NAME` (`"ggml-large-v3-turbo-q5_0"`), `MODEL_FILENAME` (`"ggml-large-v3-turbo-q5_0.bin"`), model path resolution (`AGENT_BROWSER_WHISPER_MODEL_PATH` or `<app_data_dir>/models/ggml-large-v3-turbo-q5_0.bin`), and a bounded 16 kHz mono `f32` PCM ring buffer that drops oldest frames on overflow without blocking.
- **Acceptance criteria:**
  - [x] `crates/transcription` compiles as a workspace member with `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]` (via workspace lints).
  - [x] `MODEL_NAME` is `"ggml-large-v3-turbo-q5_0"` and model resolution checks env override then `<app_data_dir>/models/ggml-large-v3-turbo-q5_0.bin`.
  - [x] Bounded PCM ring buffer tracks dropped samples accurately on overflow and never allocates on push.
- **Verification:**
  - [x] Unit tests pass: `cargo test -p transcription --lib`
  - [x] Workspace compiles: `cargo check --workspace`
- **Dependencies:** None
- **Files likely touched:**
  - `Cargo.toml`
  - `crates/transcription/Cargo.toml`
  - `crates/transcription/src/lib.rs`
  - `crates/transcription/src/model.rs`
  - `crates/transcription/src/ring_buffer.rs`
- **Estimated scope:** Medium (4-5 files)

### Task 2: Implement traits, 16 kHz resampler, RMS gate, and `TranscriptionWorker` / `TranscriptionHandle`
- **Description:** Define `AudioCaptureBackend` and `TranscriberBackend` traits along with deterministic `MockAudioCapture` and `MockTranscriber` implementations. Add a mono/stereo-to-mono 16 kHz `f32` resampler, a simple RMS energy silence gate, and `TranscriptionWorker` (dedicated `std::thread`) + `TranscriptionHandle` (`Send + Clone` async-safe facade) managing a single active session, bounded segment storage (`2000` segments max), `since_seq`/`limit` pagination, and flush-on-stop.
- **Acceptance criteria:**
  - [x] `TranscriptionHandle` supports `status()`, `start(source, language, tab_id)`, `read(session_id, since_seq, limit)`, and `stop(session_id)` without blocking Tokio or UI threads.
  - [x] Resampler converts 44.1 kHz / 48 kHz multi-channel PCM to 16 kHz mono `f32` and RMS gate skips silent chunks.
  - [x] Mock integration tests verify start -> capture -> chunk -> read pagination -> stop flush lifecycle and bounded segment eviction.
- **Verification:**
  - [x] Tests pass: `cargo test -p transcription`
  - [x] Lint passes: `cargo clippy --workspace --all-targets -- -D warnings`
- **Dependencies:** Task 1
- **Files likely touched:**
  - `crates/transcription/src/capture.rs`
  - `crates/transcription/src/resampler.rs`
  - `crates/transcription/src/worker.rs`
  - `crates/transcription/src/handle.rs`
  - `crates/transcription/tests/session_lifecycle.rs`
- **Estimated scope:** Medium (5 files)

### Checkpoint: Foundation
- [x] `cargo fmt --all -- --check`
- [x] `cargo clippy --workspace --all-targets -- -D warnings`
- [x] `cargo test -p transcription`

## Phase 2: Native `whisper.cpp` & OS-Level Audio Capture

### Task 3: Integrate `whisper-rs` (`metal` on macOS) for `ggml-large-v3-turbo-q5_0` and add model fetch script
- **Description:** Add `whisper-rs` (with `metal` feature gated to `#[cfg(target_os = "macos")]`) to `crates/transcription/Cargo.toml`, implement `WhisperCppTranscriber` implementing `TranscriberBackend` using `ggml-large-v3-turbo-q5_0.bin`, and add `scripts/fetch-whisper-model.sh` to download `ggml-large-v3-turbo-q5_0.bin` into the OS app-data `models/` directory with SHA-256 verification.
- **Acceptance criteria:**
  - [x] `WhisperCppTranscriber` loads `ggml-large-v3-turbo-q5_0.bin` on the worker thread and returns path-free `BrowserError::EngineError` if missing or invalid.
  - [x] `whisper-rs` compiles cleanly on macOS with Metal enabled.
  - [x] `scripts/fetch-whisper-model.sh` passes `bash -n` and verifies SHA-256 after download.
- **Verification:**
  - [x] Build & unit tests pass: `cargo test -p transcription`
  - [x] Shell syntax check: `bash -n scripts/fetch-whisper-model.sh`
- **Dependencies:** Task 2
- **Files likely touched:**
  - `crates/transcription/Cargo.toml`
  - `crates/transcription/src/whisper.rs`
  - `crates/transcription/src/lib.rs`
  - `scripts/fetch-whisper-model.sh`
- **Estimated scope:** Medium (4 files)

### Task 4: Implement macOS OS-level audio capture (`ScreenCaptureKit` + `cpal`) and `#[cfg]`-gated Windows/Linux backends
- **Description:** Implement `MacOsAudioCapture` in `crates/transcription/src/platform/macos.rs` using `ScreenCaptureKit` (`SCStream` audio-only capture for `AudioSource::System`) and `cpal` (default input device for `AudioSource::Microphone`, or both streams tagged separately for `AudioSource::Both`). Add `#[cfg]`-gated `windows.rs` (WASAPI loopback/input via `cpal`, marked unverified on host) and `linux.rs` (marked unverified on host) plus `unsupported.rs`.
- **Acceptance criteria:**
  - [x] `MacOsAudioCapture` compiles and links cleanly on macOS without blocking the OS audio callback thread.
  - [x] `AudioSource::Both` tags segments from system output as `"system"` and microphone input as `"microphone"`.
  - [x] Windows and Linux modules are `#[cfg(target_os)]`-gated and documented as unverified on host.
- **Verification:**
  - [x] Workspace compiles and passes tests: `cargo test -p transcription` and `cargo check --workspace`
  - [x] Clippy passes: `cargo clippy --workspace --all-targets -- -D warnings`
- **Dependencies:** Task 2
- **Files likely touched:**
  - `crates/transcription/Cargo.toml`
  - `crates/transcription/src/platform/mod.rs`
  - `crates/transcription/src/platform/macos.rs`
  - `crates/transcription/src/platform/windows.rs`
  - `crates/transcription/src/platform/linux.rs`
- **Estimated scope:** Medium (5 files)

### Checkpoint: Native Audio & Whisper
- [x] `cargo fmt --all -- --check`
- [x] `cargo clippy --workspace --all-targets -- -D warnings`
- [x] `cargo test -p transcription`

## Phase 3: MCP Tools, App Lifecycle, & macOS Packaging

### Task 5: Add `transcription_status`, `transcription_start`, `transcription_read`, and `transcription_stop` to `mcp-server` and `MCP_SPEC.md`
- **Description:** Register the 4 transcription MCP tools in `crates/mcp-server/src/registry.rs`, update `crates/mcp-server/tests/fixtures/tools_list_golden.json`, implement argument validation and `TranscriptionHandle` dispatch in `crates/mcp-server/src/handlers.rs` and `lib.rs` (`bind_with_services`), and document the schemas in `MCP_SPEC.md` §4.
- **Acceptance criteria:**
  - [x] `tools/list` includes all 4 transcription tools and matches `tools_list_golden.json`.
  - [x] `transcription_start`, `transcription_read`, `transcription_stop`, and `transcription_status` validate arguments strictly (`#[serde(deny_unknown_fields)]`, bounded `limit` `1..=500`) and return structured `BrowserError` codes.
  - [x] `MCP_SPEC.md` §4 documents the 4 new tools and their schemas.
- **Verification:**
  - [x] Tests pass: `cargo test -p mcp-server`
  - [x] Clippy passes: `cargo clippy --workspace --all-targets -- -D warnings`
- **Dependencies:** Task 2
- **Files likely touched:**
  - `crates/mcp-server/Cargo.toml`
  - `crates/mcp-server/src/lib.rs`
  - `crates/mcp-server/src/registry.rs`
  - `crates/mcp-server/src/handlers.rs`
  - `crates/mcp-server/tests/fixtures/tools_list_golden.json`
  - `crates/mcp-server/tests/tool_handlers.rs`
  - `MCP_SPEC.md`
- **Estimated scope:** Medium-Large (6-7 small edits; split handler tests if needed)

### Task 6: Wire `TranscriptionHandle` into `AppRuntime` and update macOS packaging (`Info.plist` / `entitlements.plist`)
- **Description:** Instantiate `TranscriptionHandle` inside `AppRuntime` (`crates/app/src/lifecycle.rs`) with `<app_data_dir>/models/ggml-large-v3-turbo-q5_0.bin`, pass it to `McpServerHandle`, and stop any active transcription session during `AppRuntime::shutdown`. Add `NSScreenCaptureUsageDescription` / `NSAudioCaptureUsageDescription` to `crates/app/macos/Info.plist` (and verify `entitlements.plist` + `crates/app/tests/macos_packaging.rs`).
- **Acceptance criteria:**
  - [x] `AppRuntime` wires `TranscriptionHandle` into the MCP server and stops active sessions cleanly on shutdown.
  - [x] `crates/app/macos/Info.plist` passes `plutil -lint` and includes system-audio/screen-capture usage description.
  - [x] `crates/app/tests/macos_packaging.rs` verifies the updated plist keys.
- **Verification:**
  - [x] Tests pass: `cargo test -p app --test macos_packaging --test app_lifecycle`
  - [x] Workspace compiles: `cargo check --workspace`
- **Dependencies:** Task 3, Task 4, Task 5
- **Files likely touched:**
  - `crates/app/Cargo.toml`
  - `crates/app/src/lifecycle.rs`
  - `crates/app/macos/Info.plist`
  - `crates/app/macos/entitlements.plist`
  - `crates/app/tests/macos_packaging.rs`
- **Estimated scope:** Medium (5 files)

### Checkpoint: MCP & App Integration
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test -p mcp-server -p app`

## Phase 4: Security Verification & Documentation

### Task 7: Add transcript log-redaction security tests and E2E MCP transcription test
- **Description:** Add a security test in `tests/security/logs_and_masking.rs` proving that transcript text from `transcription_start` / `transcription_read` / `transcription_stop` never appears in `tracing` logs, and add an E2E test in `crates/app/tests/e2e.rs` (using mock audio/transcriber) exercising the full MCP HTTP round-trip for call transcription.
- **Acceptance criteria:**
  - [x] `tests/security/logs_and_masking.rs` asserts zero leakage of spoken transcript text into `tracing` output.
  - [x] `crates/app/tests/e2e.rs` verifies `transcription_status` -> `transcription_start` -> `transcription_read` -> `transcription_stop` over authenticated `127.0.0.1/mcp`.
- **Verification:**
  - [x] Security & E2E tests pass: `cargo test --test security` and `cargo test -p app --test e2e`
- **Dependencies:** Task 6
- **Files likely touched:**
  - `tests/security/logs_and_masking.rs`
  - `crates/app/tests/e2e.rs`
- **Estimated scope:** Small (2 files)

### Task 8: Update architecture, dependency, decision, and platform documentation
- **Description:** Add ADR-012 in `DECISIONS.md` recording `whisper-rs` (`ggml-large-v3-turbo-q5_0`) and OS-level audio capture (`ScreenCaptureKit` + `cpal`); update `ARCHITECTURE.md` (crate layout), `DEPENDENCIES.md` (new crates & macOS framework requirements), `docs/PLATFORMS.md` (macOS audio capture & unverified Windows/Linux status), and `docs/PACKAGING_MACOS.md`.
- **Acceptance criteria:**
  - [x] `DECISIONS.md` contains ADR-012 for `whisper.cpp` (`ggml-large-v3-turbo-q5_0`) + OS-level audio capture.
  - [x] `ARCHITECTURE.md`, `DEPENDENCIES.md`, `docs/PLATFORMS.md`, and `docs/PACKAGING_MACOS.md` accurately reflect the implementation and platform verification boundaries.
- **Verification:**
  - [x] All workspace checks pass: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo check --workspace`
- **Dependencies:** Task 7
- **Files likely touched:**
  - `DECISIONS.md`
  - `ARCHITECTURE.md`
  - `DEPENDENCIES.md`
  - `docs/PLATFORMS.md`
  - `docs/PACKAGING_MACOS.md`
- **Estimated scope:** Medium (5 files)

### Checkpoint: Complete
- [x] `cargo fmt --all -- --check`
- [x] `cargo clippy --workspace --all-targets -- -D warnings`
- [x] `cargo test --workspace`
- [x] `cargo check --workspace`
