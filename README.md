<p align="center">
  <img src="assets/logo.png" alt="Brwsr logo" width="128" height="128" />
</p>

# Brwsr

A lightweight, cross-platform desktop browser designed to be controlled by AI agents through a local HTTP MCP server.

**Current architecture decisions**
- Desktop platforms: macOS, Windows, Linux.
- Browser surface: native system WebView on each platform.
- Core language: Rust.
- WebView abstraction: `tao 0.38.0` + `wry 0.58.2` (custom Rust shell per [ADR-007](DECISIONS.md#adr-007-custom-tao--wry-desktop-shell-over-tauri-2)).
- Agent interface: MCP over Streamable HTTP on loopback.
- Browser automation: a small, explicit Rust API plus an injected JavaScript bridge.
- Persistence: SQLite for settings and metadata; browser cookies/storage remain in the native WebView profile.

## Platform engines

| Platform | Native WebView | Engine | Status |
|---|---|---|---|
| macOS (Apple Silicon / `arm64`) | WKWebView | WebKit | **Verified on host** |
| Windows | WebView2 | Chromium / Blink | **Code present, unverified / deferred** |
| Linux (X11 / Wayland) | WebKitGTK | WebKit | **Code present, unverified / deferred** |

See [Platform support & verification matrix](docs/PLATFORMS.md) for host versions and verified capabilities.

The browser deliberately uses the system WebView. It does **not** promise identical rendering engines across operating systems. The product promise is a stable MCP/API contract and consistent agent-facing behavior.

## Documentation

- [Architecture](ARCHITECTURE.md)
- [MVP scope and acceptance criteria](MVP.md)
- [Technology stack](TECH_STACK.md)
- [Dependencies and system requirements](DEPENDENCIES.md)
- [MCP interface](MCP_SPEC.md)
- [Security model](SECURITY.md)
- [Development guide](DEVELOPMENT.md)
- [Architecture decisions](DECISIONS.md)
- [Platform support matrix](docs/PLATFORMS.md)
- [Performance baselines (macOS)](docs/PERFORMANCE.md)
- [macOS packaging guide](docs/PACKAGING_MACOS.md)
- [Agent instructions](AGENTS.md)

## Product principles

1. **Agent-first, browser-second:** the browser remains usable by a human, but its automation API is a first-class product feature.
2. **Local-first:** no cloud account or remote service is required for basic operation.
3. **Small runtime:** no mandatory Node.js, Python, Docker, or external browser process in the shipped app.
4. **Native WebView:** use the operating system's WebView runtime instead of bundling Chromium.
5. **Explicit capabilities:** expose a small set of predictable tools; do not make arbitrary JavaScript execution the default control path.
6. **Safe by default:** bind MCP to loopback, authenticate local clients, validate Origin, and require explicit permission for sensitive actions.

## Important implementation caveat

Wry is an abstraction over platform WebViews, not a complete browser automation framework. DOM inspection, element targeting, navigation lifecycle, permissions, downloads, and profile behavior need a product-owned compatibility layer and platform testing.

Linux needs special attention: WebKitGTK and GTK development/runtime dependencies are required. Wayland support and window embedding must be verified with the chosen Wry/windowing integration; do not assume an X11-only example proves Wayland support.

## Status

- **macOS (Apple Silicon / `arm64`):** MVP implemented and verified on host (`WKWebView`), including `browser-core`, `browser-engine-wry`, `page-bridge`, `snapshot`, `persistence` (`rusqlite`), `mcp-server` (`rmcp` Streamable HTTP on `127.0.0.1`), desktop shell, security suite, performance baselines ([docs/PERFORMANCE.md](docs/PERFORMANCE.md)), and unsigned `.app` bundle packaging ([docs/PACKAGING_MACOS.md](docs/PACKAGING_MACOS.md)).
- **Windows and Linux:** `#[cfg(target_os)]` platform gating exists in `crates/browser-engine-wry`, but **neither platform has been built or verified on a target host**. Cross-OS verification and packaging are explicitly deferred ([docs/PLATFORMS.md](docs/PLATFORMS.md)).

## Using Brwsr with AI Agents

Add the following instructions to your project's `AGENTS.md` or `CLAUDE.md` so agents know when to use Brwsr and read its MCP skill before calling tools:

````markdown
## Browser Automation (`brwsr`)

Use the `brwsr` MCP server whenever a task requires interacting with a live web page, verifying UI/rendering in a real browser, handling authenticated flows, capturing screenshots, reading non-HTML endpoints in a browser context, or transcribing browser/system audio.

- **Before calling any `brwsr` tool**, explicitly read the `brwsr` skill resource first:
  `read_resource(server="brwsr", uri="skill://brwsr/SKILL.md")`
- Follow its interaction loop strictly:
  1. Verify `browser_status` and locate/open a tab (`tabs_list` / `tabs_open`).
  2. Wait for stability with `page_wait` instead of polling.
  3. Use `page_snapshot` to get `element_id` + `document_revision`, and pass `expected_revision` to `page_click` / `page_type` / `credential_fill`.
  4. Re-snapshot on navigation, DOM changes, or `STALE_ELEMENT` / `ELEMENT_NOT_FOUND` errors—never fabricate or reuse `element_id`s.
  5. Prefer `page_snapshot` over `page_screenshot` unless visual layout verification is specifically needed.
````
