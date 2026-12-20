# Architecture

## 1. Goals

Brwsr is a desktop browser runtime that:
- starts a local MCP endpoint automatically when the app launches;
- exposes tabs and page interaction to any compatible MCP client;
- uses the native WebView available on the host OS;
- keeps browser data and agent control local;
- maintains one stable API even when native engine behavior differs.

Non-goals for the first release:
- replacing Chrome/Safari/Firefox as a general-purpose browser;
- cloud synchronization or hosted browser sessions;
- remote access over LAN or the public internet;
- extension-store compatibility;
- CAPTCHA bypass, stealth automation, or anti-bot evasion;
- full Playwright compatibility.

## 2. System overview

```text
┌──────────────────────────────────────────────────────────┐
│                       Brwsr App                          │
│                                                          │
│  Desktop Shell                                           │
│  ├── Window / toolbar / tabs / address bar                │
│  ├── Profile and settings UI                              │
│  └── App lifecycle                                        │
│                                                          │
│  Rust Application Core                                   │
│  ├── Browser Manager                                      │
│  ├── Tab Manager                                          │
│  ├── Session / Profile Manager                            │
│  ├── Navigation & Download Coordinator                   │
│  ├── Snapshot / Element Registry                          │
│  ├── Permission Manager                                   │
│  └── Event Bus                                            │
│                                                          │
│  Native WebView Adapter                                   │
│  ├── macOS: WKWebView                                     │
│  ├── Windows: WebView2                                    │
│  └── Linux: WebKitGTK                                     │
│                                                          │
│  Local MCP Server                                         │
│  └── Streamable HTTP / JSON-RPC                           │
└───────────────────────────┬──────────────────────────────┘
                            │ 127.0.0.1 only
                            ▼
                 MCP-compatible AI agents
```

## 3. Process model

**MVP: one application process.**

The desktop app owns:
- the native WebView instances;
- the browser state;
- the MCP HTTP listener;
- SQLite connections;
- the injected page bridge.

Do not create a separate Node/Python automation daemon. Do not spawn a new browser process per tab. Native WebView implementations may use their own OS-managed helper processes internally; that is platform behavior and not an application-level dependency.

The HTTP server must not block the UI/event-loop thread. Use a dedicated Tokio runtime or a carefully isolated async task runtime, and communicate with the UI/WebView thread through typed commands and replies.

## 4. Module boundaries

Actual workspace layout:

```text
brwsr/
├── Cargo.toml
├── Cargo.lock
├── AGENTS.md
├── crates/
│   ├── browser-domain/       # IDs, errors, snapshots, limits, URL policy, shared models
│   ├── browser-core/         # tabs, profiles, commands, events
│   ├── browser-engine/       # engine traits, capability model, MockEngine
│   ├── browser-engine-wry/   # Wry integration and platform adapters
│   ├── page-bridge/          # injected JS and bridge protocol
│   ├── snapshot/             # DOM/a11y extraction, masking, and element registry
│   ├── mcp-server/           # MCP tools and Streamable HTTP transport (rmcp + axum)
│   ├── credentials/          # credential vault primitives: keychain store, TOTP, password generator, domain match
│   ├── transcription/        # OS-level audio capture & local whisper.cpp transcription
│   ├── persistence/          # SQLite repositories (rusqlite)
│   └── app/                  # desktop entry point, lifecycle, and shell UI
├── assets/
│   └── bridge/
│       └── bridge-v1.js
├── docs/
└── tests/
    ├── fixtures/             # local HTML fixtures for e2e and integration tests
    └── security/             # dedicated security test suite
```

Per-crate integration and contract tests live under `crates/*/tests/`. `browser-core` serves as the internal command boundary (no separate `local-api` crate is needed).

## 5. Core data flow

Example: an agent clicks a button.

1. MCP client sends `tools/call` for `page_click`.
2. MCP layer validates arguments and authentication.
3. Permission manager checks whether the action is allowed.
4. Browser core resolves `tab_id` and `element_id`.
5. Snapshot registry verifies the element belongs to the current document revision.
6. Engine adapter dispatches a typed command to the WebView-owning thread.
7. Page bridge resolves the element and performs the interaction.
8. Result and any resulting navigation/state change are returned to MCP.
9. Snapshot revision is invalidated or incremented as appropriate.

Never access a WebView object directly from an arbitrary Tokio worker thread. Respect the UI framework's thread-affinity requirements.

## 6. Browser engine abstraction

Define a product-owned `BrowserEngine` interface. The interface should model capabilities instead of assuming every OS exposes identical functionality.

Conceptual operations:
- create / close / focus tab;
- navigate / reload / back / forward;
- query URL, title, loading state;
- evaluate a restricted internal bridge script;
- obtain a structured page snapshot;
- click / type / scroll / select / wait;
- capture screenshot.

Deferred post-MVP (not exposed in MVP):
- read/write cookies;
- manage downloads.

Return typed errors such as:
- `UnsupportedCapability`
- `TabNotFound`
- `NavigationInProgress`
- `StaleElement`
- `ElementNotFound`
- `PermissionDenied`
- `EngineFailure`
- `Timeout`

The adapter must publish a capability set. MCP tools must return a clear unsupported-capability error rather than silently pretending an operation succeeded.

## 7. Native WebView matrix

| OS | Adapter | Engine | Status | Notes |
|---|---|---|---|---|
| macOS | Wry / WKWebView | WebKit | **Verified on host** | Native framework; `WKWebView` screenshot via `objc2-web-kit`. |
| Windows | Wry / WebView2 | Chromium/Blink | **Code present, unverified** | Requires WebView2 Runtime (Evergreen or Fixed Version); not built or tested on Windows. |
| Linux | Wry / WebKitGTK | WebKit | **Code present, unverified** | Requires GTK and WebKitGTK 4.1; X11 and Wayland not tested on Linux. |

See [docs/PLATFORMS.md](docs/PLATFORMS.md) for the full verification matrix.

Do not label the Windows implementation as WebKit. It is WebView2 and uses Chromium/Blink. This is an intentional native-WebView trade-off.

### Linux release gate

Before committing to Wry as the only abstraction, prove:
- GTK initialization and event-loop integration;
- X11 window embedding;
- Wayland window embedding;
- resize, focus, keyboard and IME behavior;
- WebKitGTK version detection and runtime dependency handling.

Wry's simple X11 examples are not sufficient evidence for a Wayland-ready product. Select the GTK-specific integration path where required.

## 8. Page bridge

Inject a small, versioned JavaScript bridge into each page.

Responsibilities:
- identify interactive elements;
- expose a compact accessibility-oriented snapshot;
- maintain a document-local element registry;
- perform supported interactions;
- report navigation and mutation events;
- return structured results, not arbitrary page objects.

The bridge is not a security boundary. A page can inspect or interfere with JavaScript running in its own document. The native side must validate all commands, bind element IDs to a tab and document revision, and never trust page-provided data as authorization.

### Element IDs

Element IDs should be opaque and scoped to:
- one tab;
- one document lifecycle/revision;
- one bridge instance.

Example: `el_7f31`. Do not expose raw CSS selectors as the primary API.

On navigation, document replacement, or a material DOM change, invalidate affected IDs. If a click causes a major mutation, the next operation should request a fresh snapshot.

## 9. Snapshot design

Prefer an accessibility-first representation:
- role;
- accessible name;
- value where safe and useful;
- enabled/disabled state;
- checked/selected state;
- visibility;
- element ID;
- optional concise locator hints.

Do not return full HTML by default. Add limits:
- maximum nodes per snapshot;
- maximum text length per node;
- maximum total response size;
- maximum nesting depth;
- configurable inclusion of non-interactive content.

Avoid returning password values, payment data, hidden form values, or other sensitive values. Mask or omit them.

## 10. State and persistence

SQLite stores application metadata:
- profiles and profile settings;
- browser preferences;
- MCP port/token metadata (store secrets securely where possible);
- recent tabs only if the user enables session restore;
- operational metadata needed for recovery.

Native WebView profile directories store cookies, local storage, cache, and engine-managed data. Keep profile directories separate and never copy data between OS engines implicitly.

Do not store page contents, prompts, completions, passwords, or full form values in SQLite.

## 11. MCP lifecycle

On app launch:
1. load settings;
2. initialize profile and browser core;
3. bind MCP listener to `127.0.0.1`;
4. generate or load a local authentication secret;
5. publish a connection manifest in the OS application-data directory;
6. report ready status to the UI.

On shutdown:
1. stop accepting new MCP requests;
2. finish or cancel in-flight calls within a bounded timeout;
3. close tabs and flush supported state;
4. remove stale connection manifest;
5. close SQLite and tracing writers.

The manifest should contain only the endpoint, protocol/manifest version, and a reference to the token location—not the token itself.

## 12. Performance principles

- One app process; no bundled Node/Python runtime.
- Avoid full-page HTML transfer to agents.
- Reuse WebView instances for tabs where the platform model allows it.
- Debounce mutation events and coalesce snapshots.
- Use bounded queues between HTTP and UI threads.
- Set hard limits on screenshot dimensions and snapshot size.
- Do not poll the page continuously when event-driven updates are available.
- Measure cold start, idle RSS, tab RSS, snapshot latency, and interaction latency per OS.
