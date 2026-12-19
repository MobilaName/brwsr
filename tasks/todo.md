# Task Checklist: Enable WebRTC

## Phase 1: Engine WebRTC & Permission Policy

### Task 1: Wire `permission_policy` into `WryBackend::create_tab`
- **Description:** Add a `permission_policy(kind: PermissionKind) -> PermissionResponse` helper in `crates/browser-engine-wry/src/backend.rs` and attach `.with_permission_handler(permission_policy)` to `WebViewBuilder::new()` in `WryBackend::create_tab`. Return `PermissionResponse::Deny` for `PermissionKind::ClipboardRead` and `PermissionResponse::Default` for `Camera`, `Microphone`, `DisplayCapture`, `Geolocation`, `Notifications`, and `_` (never `Allow` / auto-grant, matching `SECURITY.md` §4).
- **Acceptance criteria:**
  - [x] `WryBackend::create_tab` configures `.with_permission_handler(permission_policy)` on `WebViewBuilder`.
  - [x] `permission_policy` returns `PermissionResponse::Deny` for `PermissionKind::ClipboardRead`.
  - [x] `permission_policy` returns `PermissionResponse::Default` for `Camera`, `Microphone`, `DisplayCapture`, `Geolocation`, `Notifications`, and all other variants (never `Allow`).
- **Verification:**
  - [x] Unit tests pass: `cargo test -p browser-engine-wry --lib`
  - [x] Workspace compiles: `cargo check --workspace`
- **Dependencies:** None
- **Files likely touched:**
  - `crates/browser-engine-wry/src/backend.rs`
- **Estimated scope:** Small (1 file)

### Task 2: Add `platform::configure_webview` for WebRTC across platforms
- **Description:** Add `pub(crate) fn configure_webview(webview: &WebView)` to each platform module (`macos.rs`, `linux.rs`, `windows.rs`, `unsupported.rs`) and call it in `WryBackend::create_tab` on the event-loop thread after `WebViewBuilder::build`. On Linux (`WebKitGTK`, `#[cfg(target_os = "linux")]`), enable `set_enable_webrtc(true)` and `set_enable_media_stream(true)` via `wry::WebViewExtUnix` and `webkit2gtk = "3.1.0"` (already pinned in `Cargo.lock`). On macOS (`WKWebView`) and Windows (`WebView2`), WebRTC is enabled by default, so `configure_webview` is a documented no-op.
- **Acceptance criteria:**
  - [x] `platform::configure_webview(&webview)` is called in `WryBackend::create_tab` on the event-loop thread.
  - [x] `crates/browser-engine-wry/Cargo.toml` adds `webkit2gtk = "3.1.0"` under `[target.'cfg(target_os = "linux")'.dependencies]` without modifying `Cargo.lock` versions.
  - [x] `linux.rs` enables `set_enable_webrtc(true)` and `set_enable_media_stream(true)` and documents the code path as unverified on host.
- **Verification:**
  - [x] `cargo check --workspace` passes
  - [x] `cargo clippy --workspace --all-targets -- -D warnings` passes
- **Dependencies:** Task 1
- **Files likely touched:**
  - `crates/browser-engine-wry/Cargo.toml`
  - `crates/browser-engine-wry/src/backend.rs`
  - `crates/browser-engine-wry/src/macos.rs`
  - `crates/browser-engine-wry/src/linux.rs`
  - `crates/browser-engine-wry/src/windows.rs`
  - `crates/browser-engine-wry/src/unsupported.rs`
- **Estimated scope:** Medium (5-6 small edits)

### Checkpoint: Engine WebRTC & Policy
- [x] `cargo fmt --all -- --check`
- [x] `cargo clippy --workspace --all-targets -- -D warnings`
- [x] `cargo test -p browser-engine-wry`

## Phase 2: macOS TCC & Hardened Runtime Packaging

### Task 3: Add macOS camera/microphone usage descriptions and Hardened Runtime entitlements
- **Description:** Update `crates/app/macos/Info.plist` with `NSCameraUsageDescription` and `NSMicrophoneUsageDescription`, create `crates/app/macos/entitlements.plist` with `com.apple.security.device.camera` and `com.apple.security.device.audio-input`, update `scripts/package-macos.sh` to lint `entitlements.plist` and pass `--entitlements` when `MACOS_SIGN_IDENTITY` is set, and add validation tests in `crates/app/tests/macos_packaging.rs`.
- **Acceptance criteria:**
  - [x] `crates/app/macos/Info.plist` contains non-empty `NSCameraUsageDescription` and `NSMicrophoneUsageDescription` and passes `plutil -lint`.
  - [x] `crates/app/macos/entitlements.plist` exists, passes `plutil -lint`, and sets `com.apple.security.device.camera` and `com.apple.security.device.audio-input` to `true`.
  - [x] `scripts/package-macos.sh` lints `entitlements.plist` and passes `--entitlements` to `codesign` when signing.
- **Verification:**
  - [x] Tests pass: `cargo test -p app --test macos_packaging`
  - [x] Shell syntax check: `bash -n scripts/package-macos.sh`
- **Dependencies:** None
- **Files likely touched:**
  - `crates/app/macos/Info.plist`
  - `crates/app/macos/entitlements.plist`
  - `scripts/package-macos.sh`
  - `crates/app/tests/macos_packaging.rs`
- **Estimated scope:** Medium (4 files)

### Checkpoint: macOS Packaging
- [x] `cargo test -p app --test macos_packaging` passes

## Phase 3: End-to-End WebRTC Verification & Documentation

### Task 4: Add `WKWebView` WebRTC loopback integration test in `wry_contract.rs`
- **Description:** Add an end-to-end WebRTC test to `crates/browser-engine-wry/tests/wry_contract.rs` that serves an HTML page over `http://127.0.0.1:<port>/webrtc` (a secure context), verifies `RTCPeerConnection`, `RTCDataChannel`, and `navigator.mediaDevices.getUserMedia` availability, and executes a local loopback `RTCPeerConnection` + `RTCDataChannel` offer/answer/ICE exchange echoing `"ping"` -> `"pong"` into `#webrtc-status`, verified via `WryEngine::wait` and `WryEngine::snapshot`.
- **Acceptance criteria:**
  - [x] `wry_contract.rs` tests `RTCPeerConnection`, `RTCDataChannel`, and `navigator.mediaDevices.getUserMedia` in a real `WKWebView`.
  - [x] `RTCDataChannel` loopback message exchange succeeds and is observed via `snapshot`.
- **Verification:**
  - [x] Integration test passes: `cargo test -p browser-engine-wry --test wry_contract`
- **Dependencies:** Task 1, Task 2
- **Files likely touched:**
  - `crates/browser-engine-wry/tests/wry_contract.rs`
- **Estimated scope:** Small (1 file)

### Task 5: Update platform and macOS packaging documentation
- **Description:** Record verified macOS WebRTC (`RTCPeerConnection` / `RTCDataChannel` / `mediaDevices`) support and unverified Linux `WebKitGTK` WebRTC settings in `docs/PLATFORMS.md`, and document `Info.plist` camera/microphone usage descriptions and `entitlements.plist` in `docs/PACKAGING_MACOS.md`.
- **Acceptance criteria:**
  - [x] `docs/PLATFORMS.md` records macOS WebRTC verification and Linux `WebKitGTK` unverified status.
  - [x] `docs/PACKAGING_MACOS.md` documents `entitlements.plist` and camera/microphone usage descriptions.
- **Verification:**
  - [x] All workspace checks pass: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo check --workspace`
- **Dependencies:** Task 3, Task 4
- **Files likely touched:**
  - `docs/PLATFORMS.md`
  - `docs/PACKAGING_MACOS.md`
- **Estimated scope:** Small (2 files)

### Checkpoint: Complete
- [x] `cargo fmt --all -- --check`
- [x] `cargo clippy --workspace --all-targets -- -D warnings`
- [x] `cargo test --workspace`
- [x] `cargo check --workspace`
- [x] Ready for final DoD verification on `main` (no PR)
