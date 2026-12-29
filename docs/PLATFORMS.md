# Platform Support & Verification Matrix

This document records verified platform behavior for Brwsr. Capabilities are marked as verified only after running on the target OS.

## Summary Matrix

| Platform | Windowing / WebView | Rendering Engine | Status |
|---|---|---|---|
| macOS (Apple Silicon / arm64) | `tao 0.38.0` + `wry 0.58.2` (`WKWebView`) | WebKit | **Verified on host** (`M0` spike + `browser-engine-wry` adapter) |
| Windows | `tao` + `wry` (`WebView2`) | Chromium / Blink | **Code present, not verified on this host** (`#[cfg(target_os = "windows")]`) |
| Linux (X11 / Wayland) | `tao` + `wry` (`WebKitGTK 4.1`) | WebKit | **Code present, not verified on this host** (`#[cfg(target_os = "linux")]`) |

## macOS Verification Record (T16 Spike)

- **Host OS:** macOS 27.3 (Build `26C62`)
- **Rust toolchain:** `rustc 1.99.1` (`58cf8f9c3 2026-10-13`), `cargo 1.99.1`
- **Crates:** `tao 0.38.0`, `wry 0.58.2`
- **WebKit Framework Version:** `22626` (`/System/Library/Frameworks/WebKit.framework`)
- **Observed WebView User-Agent:** `Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)`
- **Smoke test command:** `cargo run -p app --example spike` (`crates/app/examples/spike.rs`)

### Verified Capabilities

| Capability | API / Mechanism | Result |
|---|---|---|
| Window + single WebView | `tao::window::WindowBuilder` + `wry::WebViewBuilder::build` | Passed |
| Init-script injection | `WebViewBuilder::with_initialization_script` | Passed (ran on initial load and re-ran after navigation) |
| Two-way bridge messaging | `window.ipc.postMessage` + `with_ipc_handler` + `evaluate_script` reply | Passed |
| Structured script eval | `WebView::evaluate_script_with_callback` returning JSON | Passed |
| Navigation + load observation | `WebView::load_url` + `with_on_page_load_handler` (`PageLoadEvent::Finished`) | Passed |
| PNG screenshot | `WebViewExtMacOS::webview()` -> `WKWebView::takeSnapshotWithConfiguration:completionHandler:` -> `NSBitmapImageRep` PNG | Passed (`35710` bytes valid PNG) |
| WebRTC & `mediaDevices` | `macos::configure_webview` (`WKPreferences` `mediaDevicesEnabled`) + `permission_policy` (`PermissionResponse::Default` for media, `Deny` for `ClipboardRead`) | Passed (`wry_contract` loopback `RTCPeerConnection` + `RTCDataChannel` + `navigator.mediaDevices.getUserMedia` check over `http://127.0.0.1`) |

### Spike Notes & Architectural Implications

1. **Screenshot API:** `wry 0.58.2` does not expose a cross-platform `WebView::screenshot()` method. On macOS, `WebViewExtMacOS::webview()` provides the underlying `WKWebView` handle, and `takeSnapshotWithConfiguration:completionHandler:` produces an `NSImage` that converts cleanly to PNG bytes via `NSBitmapImageRep`.
2. **Thread affinity:** `tao`'s `EventLoop::run` owns the main UI thread; callbacks (`with_ipc_handler`, `with_on_page_load_handler`, `evaluate_script_with_callback`, and `WKWebView` snapshot completion) integrate cleanly by posting typed events through `EventLoopProxy`.
3. **Eval serialization:** On WKWebView, returning `JSON.stringify(...)` from `evaluate_script_with_callback` delivers a JSON-encoded string literal; the host must unwrap the outer JSON string before deserializing the inner struct.

## Platform Gating Notes (T20)

- `crates/browser-engine-wry` gates OS-specific `tao`/`wry` integration behind `#[cfg(target_os = "...")]` modules:
  - `macos.rs` (`#[cfg(target_os = "macos")]`): verified on this macOS host (`wry-webkit`, includes `Capability::Screenshot` via `WKWebView`, and `configure_webview` enabling `WKPreferences` `mediaDevicesEnabled` so `navigator.mediaDevices` is exposed in secure contexts alongside `RTCPeerConnection` / `RTCDataChannel`).
  - `linux.rs` (`#[cfg(target_os = "linux")]`): code present, **not verified on this host** (`wry-webkitgtk`, `Capability::Screenshot` omitted/returns `UnsupportedCapability` until implemented and verified on Linux X11/Wayland; `configure_webview` enables `set_enable_webrtc(true)` and `set_enable_media_stream(true)` via `webkit2gtk::SettingsExt`, unverified on host).
  - `windows.rs` (`#[cfg(target_os = "windows")]`): code present, **not verified on this host** (`wry-webview2`, `Capability::Screenshot` omitted/returns `UnsupportedCapability` until implemented and verified on Windows; `WebView2` enables WebRTC by default so `configure_webview` is a no-op, unverified on host; `bring_webview_to_front` calls Win32 `SetWindowPos` with `HWND_TOP` and `SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE` to place the chrome child `HWND` above tab `WebView`s, unverified on a Windows host).
  - `unsupported.rs` (`#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]`): fallback stub (`wry-unsupported`).
- `WryBackend::create_tab` attaches `.with_permission_handler(permission_policy)`, returning `PermissionResponse::Deny` for `PermissionKind::ClipboardRead` and `PermissionResponse::Default` for `Camera`, `Microphone`, `DisplayCapture`, `Geolocation`, `Notifications`, and all other permission kinds (never auto-granting).
- Linux and Windows builds and runtime behavior have **not** been executed or verified on this host.
- **Redirect loading & `dom_ready` fallback (T8):** Verified on macOS (`WKWebView`) via `wry_contract` (`test_redirects_and_slow_subresource_loading` covering JS `location.replace`, `<meta http-equiv="refresh">`, `load_complete` fallback when `PageLoadEvent::Finished` is omitted, and snapshots after `DOMContentLoaded` with `warnings: ["loading"]` during slow subresource loads). Windows (`WebView2`) and Linux (`WebKitGTK`) redirect/subresource loading behavior is **not** verified on this host.

## OS-Level Audio Capture & Transcription (`crates/transcription`)

| Platform | System / Call Audio | Microphone Input | Inference Backend | Status |
|---|---|---|---|---|
| macOS (Apple Silicon / arm64) | `ScreenCaptureKit` (`SCStream` audio-only, macOS 13.0+) | `cpal 0.18.2` (CoreAudio) | `tinyasr 0.1.0` (`en-es-it-pt.tzf` + `silero_vad.onnx`) | **Compiles & unit/mock-pipeline tests pass**; live `ScreenCaptureKit` + model inference requires user TCC permission & local `en-es-it-pt.tzf` + `silero_vad.onnx` |
| Windows | `cpal 0.18.2` (WASAPI loopback, `#[cfg(target_os = "windows")]`) | `cpal 0.18.2` (WASAPI input) | `tinyasr 0.1.0` (CPU SIMD) | **Code present, not verified on this host** |
| Linux | `cpal 0.18.2` (`host.input_devices()` `"monitor"` device / `linux-monitor`, `#[cfg(target_os = "linux")]`; returns `EngineError` if no monitor device is found) | `cpal 0.18.2` (PulseAudio/PipeWire/ALSA default input, `#[cfg(target_os = "linux")]`) | `tinyasr 0.1.0` (CPU SIMD) | **Code present, not verified on this host** |

## Credential Vault Keychain (`crates/credentials`)

| Platform | Keychain Backend (`keyring 3.6.3`) | Status |
|---|---|---|
| macOS | `apple-native` (macOS Keychain) | **Compiles & unit/service/MCP tests pass** (`MemoryStore` in CI; `KeyringStore` `#[ignore]` round-trip requires unlocked macOS Keychain) |
| Windows | `windows-native` (Windows Credential Manager) | **Code present, not verified on this host** |
| Linux | `sync-secret-service` + `crypto-rust` (Secret Service / D-Bus) | **Code present, not verified on this host** |
