# AGENTS.md — Agent Browser

Instructions for AI coding agents working in this repository.

## Project mission

Build Agent Browser: a lightweight, cross-platform desktop browser controlled by AI agents through a local HTTP MCP server.

The application uses native system WebViews:
- macOS: WKWebView / WebKit;
- Windows: WebView2 / Chromium (Blink);
- Linux: WebKitGTK / WebKit.

The agent-facing MCP contract must remain consistent across platforms even when native capabilities differ.

## Non-negotiable principles

1. **Rust-first:** core logic, MCP server, state management, security, and persistence belong in Rust.
2. **Native WebView:** do not bundle Chromium or introduce Playwright as a required production runtime.
3. **No runtime Node/Python dependency:** Node.js and Python may be used for optional developer tooling only, never required to run the installed browser.
4. **Local-first:** MCP listens on `127.0.0.1` only by default.
5. **HTTP MCP:** the app starts its MCP Streamable HTTP endpoint automatically.
6. **One-process MVP:** do not add a separate browser daemon unless a documented architectural decision changes this.
7. **Platform-aware:** never assume WKWebView, WebView2, and WebKitGTK expose identical capabilities.
8. **Small and explicit:** avoid unnecessary frameworks, services, abstractions, and background polling.
9. **Security by default:** validate Origin, constrain the bridge, and never log secrets.
10. **Measure before optimizing:** establish platform baselines before making performance claims.

## Before coding

1. Read `README.md`, `ARCHITECTURE.md`, `MVP.md`, `TECH_STACK.md`, `DEPENDENCIES.md`, `MCP_SPEC.md`, and `SECURITY.md`.
2. Identify which milestone the task belongs to.
3. Check whether the task changes a public MCP tool schema or persisted data format.
4. Check platform implications, especially Linux X11/Wayland and Windows WebView2.
5. Prefer the smallest implementation that satisfies the acceptance criteria.

## Architecture boundaries

- `browser-domain`: shared IDs, data models, errors, capability types.
- `browser-core`: browser state, tabs, profiles, commands, events.
- `browser-engine`: engine abstraction and capability declarations.
- `browser-engine-wry`: Wry and native platform integration.
- `page-bridge`: injected JavaScript protocol.
- `snapshot`: accessibility-oriented extraction and element registry.
- `mcp-server`: MCP transport, tools, schemas, authentication.
- `persistence`: SQLite repositories and migrations.
- `app`: desktop lifecycle and user interface.

Do not let MCP handlers call native WebView APIs directly. Route calls through typed core commands and the engine adapter.

Do not access WebView objects from arbitrary Tokio worker threads. Respect the owning UI/event-loop thread and use explicit command/reply channels.

## Browser interaction rules

- Use opaque element IDs, not CSS selectors, as the primary agent API.
- Bind every element ID to a tab and document revision.
- Reject stale element IDs.
- Invalidate element IDs on navigation/document replacement.
- Keep snapshots compact and bounded.
- Prefer accessibility semantics: role, accessible name, state, visibility.
- Do not return password values, payment data, hidden fields, or secrets.
- Do not expose arbitrary JavaScript execution as a normal MVP tool.

## MCP rules

- Use MCP Streamable HTTP, not obsolete HTTP+SSE transport.
- One MCP endpoint: `/mcp`.
- Bind to `127.0.0.1` (default port `51214`); never bind to `0.0.0.0` by default.
- Bearer-token authentication is disabled by default (`mcp-server` still supports optional bearer-token auth if configured).
- Validate Origin and reject invalid origins.
- Do not enable wildcard CORS.
- Enforce request, response, screenshot, and snapshot limits.
- Keep tool names and schemas stable; update `MCP_SPEC.md` when they change.
- Return structured error codes, not stack traces.

## Security and privacy rules

Never log:
- passwords or form contents;
- typed text;
- cookies;
- authorization headers;
- MCP tokens;
- API keys;
- prompts or completions;
- raw page content.

Treat webpages and bridge messages as untrusted input. The JavaScript bridge is not a security boundary. Never expose native filesystem, shell, process, or arbitrary network access to page JavaScript.

Sensitive actions (file chooser, downloads, camera, microphone, geolocation, clipboard, password/payment input) must follow explicit permission policy.

## Dependencies

- Prefer maintained, focused Rust crates.
- Do not add a dependency for trivial functionality.
- Do not add both `rusqlite` and `sqlx` without a documented reason.
- Pin compatible versions in Cargo manifests and commit `Cargo.lock`.
- Check target-platform support and license before adding dependencies.
- Keep Node.js, Python, Docker, and Playwright out of production runtime requirements.

## Code quality

For every change:
- add or update tests;
- use typed errors;
- avoid `unwrap()` / `expect()` in production paths;
- avoid blocking the UI thread;
- avoid unbounded channels and unbounded response sizes;
- document platform-specific behavior;
- keep functions small and names explicit;
- run formatting, clippy, and relevant tests.

Expected checks:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo check --workspace
```

If a command cannot run because the host OS lacks a native WebView dependency, report the exact missing prerequisite. Do not claim the platform build passed.

## Documentation requirements

Update documentation when changing:
- architecture boundaries;
- native engine behavior;
- supported platforms;
- MCP tool names or schemas;
- security policy;
- dependencies or build prerequisites;
- MVP scope or acceptance criteria.

Keep `DECISIONS.md` current. Record significant trade-offs as a new ADR rather than silently changing an accepted decision.

## Definition of done

A task is complete only when:
1. implementation matches the requested scope;
2. tests cover the changed behavior;
3. formatting and lint checks pass where possible;
4. platform limitations are stated;
5. security and logging implications are reviewed;
6. relevant documentation is updated;
7. no unsupported feature or test result is claimed.
