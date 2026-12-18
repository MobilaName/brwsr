# Architecture Decision Records

## ADR-001: Native system WebView

**Status:** Accepted

**Decision:** Use the operating system's native WebView rather than bundling Chromium.

| OS | WebView | Engine |
|---|---|---|
| macOS | WKWebView | WebKit |
| Windows | WebView2 | Chromium/Blink |
| Linux | WebKitGTK | WebKit |

**Why**
- smaller application distribution;
- native OS integration;
- no bundled full browser engine;
- system-managed runtime updates on supported platforms.

**Trade-offs**
- rendering engines differ across platforms;
- WebView runtime versions vary;
- automation capabilities differ;
- Windows is not WebKit;
- Linux dependency and Wayland integration require careful packaging/testing.

## ADR-002: Rust application core

**Status:** Accepted

**Decision:** Implement browser state, MCP, security, persistence, and orchestration in Rust.

**Why**
- native integration;
- one application runtime;
- memory safety;
- no mandatory Node.js or Python runtime.

## ADR-003: Wry as WebView abstraction

**Status:** Proposed / validate in M0

**Decision:** Use Wry as the first abstraction candidate.

**Why**
- cross-platform native WebView API;
- JavaScript evaluation and initialization script support;
- cookies and navigation APIs exposed by the wrapper.

**Validation required**
- Linux Wayland behavior;
- multi-tab lifecycle;
- event-loop integration;
- bridge messaging;
- per-profile data stores;
- download and permission APIs;
- platform-specific capability gaps.

## ADR-004: Local HTTP MCP

**Status:** Accepted

**Decision:** Run MCP Streamable HTTP inside the desktop application, bound to loopback.

**Why**
- agents can connect without launching a separate stdio process;
- multiple local clients can connect;
- browser owns its lifecycle.

**Security requirements**
- bearer token;
- Origin validation;
- loopback-only binding;
- no wildcard CORS.

## ADR-005: One application process

**Status:** Accepted for MVP

**Decision:** Keep the desktop app, browser core, and MCP server in one process.

**Why**
- simpler installation and lifecycle;
- no separate daemon to manage;
- lower operational complexity.

**Trade-off:** UI-thread and async-runtime boundaries must be designed carefully.

## ADR-006: Accessibility-first snapshots

**Status:** Accepted

**Decision:** Return compact, structured snapshots with opaque element IDs and document revisions rather than full HTML by default.

**Why**
- lower token and bandwidth cost;
- clearer agent interaction;
- stale-element detection;
- safer handling of sensitive fields.
