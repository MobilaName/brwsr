# Technology Stack

## Chosen baseline

| Area | Choice | Reason |
|---|---|---|
| Main language | Rust | Small native runtime, memory safety, one deployable application |
| WebView abstraction | Wry | Native WebView access from Rust |
| Desktop shell | Evaluate Tauri 2 vs custom Tao/Wry shell during M0 | Avoid choosing a UI shell before proving multi-tab and Linux behavior |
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

### Option A: Tauri 2
Pros:
- mature application lifecycle and packaging ecosystem;
- built on Wry;
- convenient settings UI and application commands.

Risks:
- Tauri's own frontend WebView is not automatically a general-purpose multi-tab browser surface;
- browser tabs, per-tab profiles, and page bridge isolation still need product-owned work;
- verify that the chosen Tauri APIs expose every required Wry capability.

### Option B: custom Rust shell using Wry + windowing
Pros:
- direct control over WebView lifecycle and browser surfaces;
- no need to fit a browser architecture into a web-app shell.

Risks:
- more work for menus, accessibility, keyboard shortcuts, window management, and packaging;
- Linux X11/Wayland event-loop integration is non-trivial.

**Decision gate:** implement one vertical slice with two tabs, bridge messaging, resize/focus, and MCP commands on all three OSes before selecting the shell permanently.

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
