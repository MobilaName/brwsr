# Dependencies and Build Requirements

This document records the Rust crate dependencies pinned in the workspace (`Cargo.toml` / `Cargo.lock`) and the operating-system WebView prerequisites.

## 1. Rust dependencies

### Core
- `tokio = "1.53.3"` — async runtime for HTTP/MCP and background tasks.
- `tokio-util = "0.7.20"` — cancellation tokens and async utilities.
- `serde = "1.0.230"` (`derive`) — serialization derives.
- `serde_json = "1.0.157"` — JSON-RPC and tool payloads.
- `thiserror = "2.0.21"` — typed error definitions.
- `tracing = "0.1.44"` / `"0.1.45"` — structured diagnostics.
- `url = "2.5.9"` — URL parsing and validation.
- `getrandom = "0.4.4"` — OS CSPRNG for opaque IDs and bearer tokens.
- `base64 = "0.23.1"` — screenshot payload encoding.
- `bytes = "1.12.2"` — bounded HTTP body buffers.

### Desktop / WebView
- `wry = "0.58.2"` — cross-platform native WebView.
- `tao = "0.38.0"` — windowing and event loop (selected over Tauri 2 per ADR-007).
- macOS-only (`#[cfg(target_os = "macos")]`): `objc2 = "0.6.5"`, `objc2-app-kit = "0.3.2"`, `objc2-foundation = "0.3.2"`, `objc2-web-kit = "0.3.2"`, `block2 = "0.6.2"` (for `WKWebView` screenshots and `NSApplication` activation policy).
- Platform-specific GTK bindings on Linux remain unverified/deferred (`docs/PLATFORMS.md`).

### HTTP / MCP
- `axum = "0.8.9"` — HTTP server and middleware.
- `http = "1.6.0"` & `http-body-util = "0.1.5"` — HTTP types and body size limiting.
- `rmcp = "3.16.0"` (`server`, `transport-streamable-http-server`, `transport-streamable-http-server-session`, `default-features = false`) — official Rust MCP SDK (ADR-008).

### Persistence
- `rusqlite = "0.44.0"` (`bundled`) — direct, synchronous SQLite access isolated off the UI thread (ADR-009). `sqlx` is not used.

### Audio Capture & Transcription (`crates/transcription`, ADR-012 / ADR-014)
- `tinyasr = "0.1.0"` (`GPL-3.0-or-later`) — pure-Rust INT4 quantized speech recognition (`en-es-it-pt.tzf`) with built-in Silero VAD (`silero_vad.onnx`).
- `flate2 = "1.0"` (`rust_backend`, `default-features = false`) — pure-Rust gzip decompression for `.tzf.gz` and `silero_vad.onnx.gz` model archives.
- `cpal = "0.18.2"` — cross-platform audio I/O (microphone input on macOS/Linux; WASAPI input and loopback on Windows).
- `reqwest = "0.13.5"` (`rustls`, `stream`, `default-features = false`) — pure-Rust streaming HTTPS download of the pinned TinyASR and Silero VAD models.
- `sha2 = "0.11.3"` — incremental SHA-256 verification of downloaded model archives before decompression and atomic installation.
- macOS-only (`#[cfg(target_os = "macos")]`): `objc2-screen-capture-kit = "0.3.2"`, `objc2-core-media = "0.3.2"`, `objc2-core-audio-types = "0.3.2"`, `objc2-core-foundation = "0.3.2"`, `dispatch2 = "0.3.1"` (for `ScreenCaptureKit` system/call audio capture).

### Credential vault (`crates/credentials`, ADR-013 / ADR-017)
- `argon2 = "0.5.3"` (MIT OR Apache-2.0) — Argon2id KDF for deriving the vault key-encryption key (KEK) from the user's PIN.
- `chacha20poly1305 = "0.10.1"` (Apache-2.0 OR MIT) — XChaCha20-Poly1305 AEAD for DEK wrapping and `secrets_payload` encryption in `vault.brwsr`.
- `keyring = "3.6.3"` (`default-features = false`; MIT OR Apache-2.0) — OS keychain access, retained for explicit UI-triggered legacy migration and cleanup. Features per target: macOS `apple-native` (Keychain), Windows `windows-native` (Credential Manager), Linux `sync-secret-service` + `crypto-rust` (Secret Service over D-Bus, pure-Rust crypto, needs `libdbus-1` at build/run time).
- `hmac = "0.13.0"` and `sha1 = "0.11.0"` (MIT OR Apache-2.0) — RFC 6238 TOTP (HMAC-SHA1); base32 decoding is hand-written (~15 lines).
- `zeroize = "1.9.1"` (Apache-2.0 OR MIT) — wipe PINs, KEKs, DEKs, and secret values on lock/drop.
- `getrandom = "0.4.4"` — CSPRNG for salts, nonces, DEKs, and generated passwords (already used elsewhere).

### Testing (dev-dependencies)
- `tempfile = "3.27.0"` — isolated temporary profiles, databases, and manifests.
- `reqwest = "0.13.5"` (`json`, `default-features = false`) — HTTP/MCP integration and security tests.
- `tracing-subscriber = "0.3.23"` — log capture and formatting in tests.

## 2. Native system dependencies

### macOS
- Xcode Command Line Tools.
- macOS SDK (13.0+ for `ScreenCaptureKit`).
- Native `WebKit` and `ScreenCaptureKit` frameworks (provided by macOS).
- Code signing and notarization credentials for distribution.

### Windows
- Visual Studio Build Tools with MSVC toolchain.
- Windows SDK.
- WebView2 Runtime.
- Decide whether to require Evergreen WebView2 or ship a Fixed Version runtime. Evergreen is generally simpler for security updates; Fixed Version gives more control but increases package size and update responsibility.

### Linux
- GTK development/runtime libraries.
- WebKitGTK 4.1 development/runtime package (distribution package naming varies).
- `pkg-config`.
- X11 and/or Wayland development/runtime dependencies according to the selected host integration.
- Test on at least one Debian/Ubuntu-family distribution and one Fedora-family distribution before claiming broad Linux support.

Example Debian/Ubuntu build prerequisites (package names can vary by release):

```bash
sudo apt install build-essential pkg-config libgtk-3-dev libwebkit2gtk-4.1-dev libdbus-1-dev
```

Example Fedora prerequisites (verify package names for the target release):

```bash
sudo dnf install gcc gcc-c++ make pkgconf-pkg-config gtk3-devel webkit2gtk4.1-devel
```

## 3. Runtime dependencies

The installed application should not require:
- Node.js;
- Python;
- Docker;
- a separately installed Playwright;
- a separately launched MCP process.

It will require the platform's native WebView runtime:
- macOS WebKit supplied by the OS;
- Windows WebView2 Runtime;
- Linux WebKitGTK and GTK libraries.

## 4. Dependency review checklist

Before adding a crate:
1. Is it maintained?
2. Does it support the project's target platforms?
3. Is its license acceptable?
4. Does it introduce a large transitive dependency tree?
5. Does it require unsafe code or native libraries?
6. Can the functionality be implemented with an existing dependency?
7. Does it run on the UI thread, async runtime, or a blocking worker?

## 5. Build reproducibility

- Commit `Cargo.lock`.
- Document Rust toolchain in `rust-toolchain.toml`.
- Use CI matrices for macOS, Windows, and Linux.
- Build native dependencies on their target OS; do not assume cross-compilation is reliable for WebView frameworks.
- Record WebView runtime versions in CI artifacts and bug reports.
