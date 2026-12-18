# Dependencies and Build Requirements

This document distinguishes Rust crate dependencies from operating-system WebView prerequisites. Exact crate versions should be selected and locked during implementation; do not copy unverified version numbers from this document.

## 1. Rust dependencies

### Core
- `tokio` — async runtime for HTTP/MCP and background tasks.
- `serde` — serialization derives.
- `serde_json` — JSON-RPC and tool payloads.
- `thiserror` — typed error definitions.
- `tracing` — structured diagnostics.
- `tracing-subscriber` — log formatting and filtering.
- `uuid` — opaque IDs where UUIDs are appropriate.
- `url` — URL parsing and validation.
- `time` — timestamps.

### Desktop / WebView
- `wry` — cross-platform native WebView.
- `tao` or another compatible windowing/event-loop crate, if not using Tauri's shell.
- Platform-specific GTK bindings on Linux if required by the selected Wry integration.

### HTTP / MCP
- `axum` — HTTP server and middleware.
- `tower` / `tower-http` — middleware, request limits, CORS-related controls as appropriate.
- `rmcp` — evaluate as the Rust MCP SDK; verify current Streamable HTTP server support before committing to it.
- `http` — HTTP types if not re-exported by the selected framework.

### Persistence
Choose one:
- `rusqlite` — direct, synchronous SQLite access; suitable for a small local metadata database when calls are isolated from UI threads.
- `sqlx` — async database access and compile-time query support, at the cost of a larger dependency surface.

Do not use both without a concrete reason.

### Testing
- `tempfile` — isolated temporary profiles and databases.
- `wiremock` or a small local HTTP fixture server — test controlled pages and network behavior.
- `assert_matches` / `pretty_assertions` — optional test ergonomics.

## 2. Native system dependencies

### macOS
- Xcode Command Line Tools.
- macOS SDK.
- Native WebKit framework (provided by macOS).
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
sudo apt install build-essential pkg-config libgtk-3-dev libwebkit2gtk-4.1-dev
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
