# Technology Stack

## Chosen baseline

| Area | Choice | Reason |
|---|---|---|
| Main language | Rust | Small native runtime, memory safety, one deployable application |
| WebView abstraction | Wry | Native WebView access from Rust |
| Desktop shell | Custom Rust shell over `tao` + `wry` | Selected in ADR-007 after T16/T17: direct event-loop and per-tab `WebView` ownership, native handle access, minimal dependency surface |
| Async runtime | Tokio | MCP HTTP server and background tasks |
| HTTP | Axum | Local HTTP routing and middleware |
| MCP | Official MCP protocol via maintained Rust SDK (evaluate `rmcp`) | Standard tool discovery and invocation |
| Serialization | Serde / serde_json | Rust data contracts |
| Database | SQLite via `rusqlite` or `sqlx` | Small local metadata store |
| Logging | tracing + tracing-subscriber | Structured diagnostics |
| Configuration | TOML or JSON | Human-readable local settings |
| Tests | cargo test + integration harness | Rust-native testing |

## Native WebView by OS

| OS | WebView API | Rendering engine |
|---|---|---|
| macOS | WKWebView | WebKit |
| Windows | WebView2 | Chromium / Blink |
| Linux | WebKitGTK | WebKit |

This is a deliberate native-runtime strategy. Rendering, cookie handling, downloads, permissions, and engine versions may differ by platform.

## Desktop shell decision

**Selected path (ADR-007):** **Option B — custom Rust shell using `tao` + `wry`**.

### Option A: Tauri 2 (Not selected)
Pros:
- mature application lifecycle and packaging ecosystem;
- built on Wry;
- convenient settings UI and application commands.

Risks / why not selected:
- Tauri's own frontend `WebviewWindow` and IPC/capability model are designed for a trusted web-app UI rather than hosting multiple untrusted per-tab `WebView`s;
- `browser-engine-wry` (T17, ADR-011) already owns `tao::event_loop::EventLoop` and per-tab `wry::WebView` instances on the main thread;
- direct `WebViewExtMacOS` / `EventLoopExtMacOS` access (needed for `WKWebView` screenshots in T16/T17) is simpler without Tauri's wrapper layer.

### Option B: custom Rust shell using Wry + windowing (Selected — ADR-007)
Pros:
- direct control over `tao` event-loop ownership, `WryBackend`, and per-tab `WebView` lifecycle;
- direct access to platform `WebViewExt*` handles (e.g., `WKWebView` snapshot API on macOS);
- smaller dependency and build footprint with no frontend toolchain requirement.

Trade-offs / Risks:
- `crates/app` owns native menus, keyboard shortcuts, chrome layout, and OS packaging (macOS `.app` bundle in T32);
- macOS (`WKWebView`) is verified on host (T16/T17), while Linux X11/Wayland (`WebKitGTK`) and Windows (`WebView2`) remain unverified on this host (`docs/PLATFORMS.md`).

## UI strategy

Keep browser chrome small:
- tabs;
- address bar;
- back / forward / reload;
- loading indicator;
- MCP status;
- profile selector/settings.

Do not build a complex web-based dashboard. Prefer a small UI surface and keep the agent API independent of UI implementation.

## Dependency policy

- Pin compatible versions in the workspace manifest and commit `Cargo.lock` for application builds.
- Update dependencies deliberately, not automatically in release branches.
- Prefer maintained crates with clear licenses and active security response.
- Avoid large general-purpose frameworks when a small crate suffices.
- Do not introduce Node.js or Python as runtime requirements.
- Native OS WebView runtimes are expected platform dependencies.
