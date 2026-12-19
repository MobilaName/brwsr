# Implementation Plan: Enable WebRTC

## Overview

Enable WebRTC (`RTCPeerConnection`, `RTCDataChannel`, and `navigator.mediaDevices.getUserMedia` / `getDisplayMedia`) in Agent Browser across the `wry`-based engine adapter and macOS app packaging, while strictly preserving `SECURITY.md` §4 permission policies (native prompts only, never auto-granting camera/microphone, denying `ClipboardRead` by default) and `AGENTS.md` honesty rules for unverified Linux/Windows targets.

Land directly on `main` via commits — **no pull requests** (`no pr`).

## Architecture Decisions

- **Permission policy via `wry::WebViewBuilder::with_permission_handler`:** Without a permission handler, `wry 0.58.2` auto-grants `Camera`/`Microphone` on macOS (`WKPermissionDecision::Grant`) and `ClipboardRead` on Windows. Wiring `permission_policy(PermissionKind) -> PermissionResponse` into `WryBackend::create_tab` returns `PermissionResponse::Deny` for `ClipboardRead` and `PermissionResponse::Default` for `Camera`, `Microphone`, `DisplayCapture`, `Geolocation`, `Notifications`, and `_`, delegating to native OS/WebView permission prompts as required by `SECURITY.md` §4.
- **Platform-specific WebRTC enablement (`configure_webview`):**
  - **macOS (`WKWebView`):** WebRTC (`RTCPeerConnection`, `RTCDataChannel`, `mediaDevices`) and `allowsInlineMediaPlayback` are enabled by default in `WKWebView` / `wry 0.58.2`; `configure_webview` is a no-op.
  - **Linux (`WebKitGTK`, unverified on host):** `WebKitGTK` disables WebRTC and `getUserMedia` by default; `linux::configure_webview` enables `set_enable_webrtc(true)` and `set_enable_media_stream(true)` via `wry::WebViewExtUnix` + `webkit2gtk = "3.1.0"` (already pinned in `Cargo.lock`) under `#[cfg(target_os = "linux")]`, documented as unverified on host.
  - **Windows (`WebView2`, unverified on host):** Chromium/WebView2 enables WebRTC by default; `configure_webview` is a no-op.
- **No new `Capability` variant or MCP tool:** `Capability` in `browser-domain` models MCP engine automation operations (`tabs`, `navigation`, `snapshot`, `input`, `screenshot`, etc.), not web-platform APIs.
- **macOS TCC & Hardened Runtime:** Add `NSCameraUsageDescription` and `NSMicrophoneUsageDescription` to `crates/app/macos/Info.plist`, add `crates/app/macos/entitlements.plist` (`com.apple.security.device.camera`, `com.apple.security.device.audio-input`), and pass `--entitlements` in `scripts/package-macos.sh` when signing.
- **Headless-safe E2E verification:** Test real `WKWebView` WebRTC (`RTCPeerConnection` + `RTCDataChannel` loopback echo + `navigator.mediaDevices.getUserMedia` presence) in `crates/browser-engine-wry/tests/wry_contract.rs` over `http://127.0.0.1` (a secure context) using `WryEngine::navigate`, `wait`, and `snapshot`, requiring no physical camera/mic or arbitrary JS eval tool.

## Task List

### Phase 1: Engine WebRTC & Permission Policy
- [ ] Task 1: Wire `permission_policy` into `WryBackend::create_tab` with unit tests
- [ ] Task 2: Add `platform::configure_webview` for macOS, Linux (`WebKitGTK` WebRTC + media stream), Windows, and unsupported targets

### Checkpoint: Engine WebRTC & Policy
- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] `cargo test -p browser-engine-wry` passes

### Phase 2: macOS TCC & Hardened Runtime Packaging
- [ ] Task 3: Add `NSCameraUsageDescription` / `NSMicrophoneUsageDescription` to `Info.plist`, add `entitlements.plist`, update `scripts/package-macos.sh`, and test in `macos_packaging.rs`

### Checkpoint: macOS Packaging
- [ ] `cargo test -p app --test macos_packaging` passes

### Phase 3: End-to-End WebRTC Verification & Documentation
- [ ] Task 4: Add `WKWebView` WebRTC loopback `RTCPeerConnection` + `RTCDataChannel` integration test in `wry_contract.rs`
- [ ] Task 5: Update `docs/PLATFORMS.md` and `docs/PACKAGING_MACOS.md`

### Checkpoint: Complete
- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] `cargo test --workspace` passes
- [ ] `cargo check --workspace` passes
- [ ] All acceptance criteria met on `main` (no PR)

## Risks and Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Physical camera/mic unavailable or TCC prompt blocks headless CI | High | Test `RTCPeerConnection` + `RTCDataChannel` loopback + `mediaDevices` presence without calling `getUserMedia()` in CI; manual check covers interactive TCC prompt. |
| Linux `WebKitGTK` code cannot be compiled/verified on macOS host | Medium | Keep `webkit2gtk = "3.1.0"` gated under `#[cfg(target_os = "linux")]` and explicitly mark Linux WebRTC as code-present/unverified in `linux.rs` and `docs/PLATFORMS.md`. |
| `wry` auto-grants permissions when `permission_handler` is omitted | High | Task 1 wires `.with_permission_handler(permission_policy)` and unit-tests every `PermissionKind` variant. |

## Open Questions

- None.
