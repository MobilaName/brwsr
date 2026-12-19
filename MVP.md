# MVP Scope and Acceptance Criteria

## 1. MVP outcome

A user installs Brwsr, launches it, and can connect an MCP-compatible agent to the browser through a local HTTP endpoint without manually starting a second server.

The MVP is complete only when this works on macOS, Windows, and Linux, with platform-specific limitations clearly reported.

## 2. Included

### Desktop browser
- One application window.
- Address bar and navigation controls.
- Tab creation, close, switch, reload.
- Back and forward.
- Persistent browser profile.
- Basic settings: profile location, MCP enable/disable, port, authentication reset.
- Clear MCP connection status in the UI.

### MCP
- Streamable HTTP transport.
- Localhost-only binding.
- Authentication.
- Origin validation.
- Tool discovery and invocation.
- Multiple clients may connect, but commands are serialized safely per WebView/tab.

### Agent tools
1. `browser_status`
2. `tabs_list`
3. `tabs_open`
4. `tabs_close`
5. `page_navigate`
6. `page_snapshot`
7. `page_click`
8. `page_type`
9. `page_scroll`
10. `page_wait`
11. `page_screenshot`
12. `page_back`
13. `page_forward`
14. `page_reload`

### Snapshot
- Accessibility-oriented interactive element list.
- Opaque element IDs.
- Document revision.
- URL and title.
- Truncation metadata when limits are reached.
- Sensitive value masking.

### Safety
- Local-only listener.
- Token authentication.
- Origin validation.
- Explicit policy for navigation and destructive actions.
- No arbitrary JavaScript tool in the default MVP.
- No credentials or page content in logs.

## 3. Excluded from MVP

- Browser extensions.
- Cloud sync.
- Remote/LAN MCP access.
- Multiple isolated agent workspaces.
- Proxy management.
- CAPTCHA or anti-bot features.
- Full network interception UI.
- Generic autofill (form, address, payment). Credential fill is handled by the credential vault (ADR-013).
- Arbitrary JavaScript execution exposed to agents.
- Download upload workflows.
- Mobile builds.
- Full Playwright API compatibility.

## 4. Suggested implementation milestones

### M0 — Platform feasibility spike
Deliver:
- Wry window with one native WebView on macOS.
- Wry window with one native WebView on Windows.
- Wry window with one native WebView on Linux.
- Linux X11 and Wayland proof-of-concept.
- Inject initialization script and receive a bridge message.
- Execute script and receive a structured result.
- Navigate and capture screenshot.

Exit criteria:
- A written platform matrix with OS versions, WebView runtime versions, known limitations, and reproducible setup instructions.
- No platform is marked supported based only on compilation.

### M1 — Browser core
Deliver:
- typed tab model;
- navigation lifecycle;
- event bus;
- per-platform profile directory;
- command dispatch to WebView thread;
- browser status and tab listing.

Exit criteria:
- create, navigate, switch, reload and close tabs reliably;
- no cross-thread WebView access;
- no stale tab references after close.

### M2 — MCP server
Deliver:
- local Streamable HTTP endpoint;
- authentication;
- Origin validation;
- tool schemas;
- structured errors;
- startup/shutdown lifecycle;
- connection manifest.

Exit criteria:
- tested using at least two independent MCP clients;
- server starts automatically with app;
- server cannot be reached through a non-loopback interface.

### M3 — Agent interaction
Deliver:
- bridge injection;
- accessibility-oriented snapshot;
- element registry;
- click, type, scroll, wait;
- stale-element detection;
- screenshot.

Exit criteria:
- scripted end-to-end flows work on all supported OSes;
- snapshot output stays within configured size limits;
- stale IDs fail safely.

### M4 — Packaging and release candidate
Deliver:
- signed/notarized macOS package where applicable;
- Windows installer with WebView2 runtime strategy;
- Linux packages and dependency instructions;
- crash-safe profile handling;
- update and uninstall behavior;
- release notes and troubleshooting guide.

Exit criteria:
- clean install on a fresh machine for every supported platform;
- no external Node.js/Python requirement;
- documented native runtime prerequisites.

## 5. Acceptance tests

### Functional
- App starts and MCP endpoint becomes ready.
- Agent lists tabs and opens a URL.
- Agent receives a snapshot.
- Agent types into a text field and clicks a button.
- Agent navigates back and forward.
- Agent captures a screenshot.
- Closing a tab invalidates its IDs.
- Navigating invalidates previous document element IDs.
- Two clients can connect without corrupting tab state.

### Security
- Request without token is rejected.
- Invalid Origin is rejected.
- Listener is bound only to loopback.
- A webpage cannot call privileged native commands through the bridge.
- Password and payment values are not returned in snapshots.
- Secrets are absent from logs and crash reports.

### Performance
Set numeric budgets after measuring the first prototype. Record:
- cold start to MCP-ready;
- idle memory after startup;
- incremental memory per tab;
- snapshot latency for 100, 500 and 2,000 interactive nodes;
- click/type latency;
- screenshot latency.

Do not invent performance targets before obtaining baseline measurements on representative hardware.

## 6. Definition of done

A feature is done when:
- it has unit tests for domain logic;
- it has integration tests for the engine adapter;
- it has a documented platform limitation if behavior differs;
- it has structured error handling;
- it does not leak secrets or page data into logs;
- it is covered by at least one end-to-end test where practical.
