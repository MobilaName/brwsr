# Agent Browser

A lightweight, cross-platform desktop browser designed to be controlled by AI agents through a local HTTP MCP server.

**Current architecture decisions**
- Desktop platforms: macOS, Windows, Linux.
- Browser surface: native system WebView on each platform.
- Core language: Rust.
- WebView abstraction: Wry, subject to platform proof-of-concept.
- Agent interface: MCP over Streamable HTTP on loopback.
- Browser automation: a small, explicit Rust API plus an injected JavaScript bridge.
- Persistence: SQLite for settings and metadata; browser cookies/storage remain in the native WebView profile.

## Platform engines

| Platform | Native WebView | Engine |
|---|---|---|
| macOS | WKWebView | WebKit |
| Windows | WebView2 | Chromium / Blink |
| Linux | WebKitGTK | WebKit |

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

This documentation defines the proposed architecture and MVP. It is not evidence that the cross-platform proof-of-concept or any feature has already been implemented.
