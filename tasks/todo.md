# Agent Browser — Implementation TODO

Legend: each task = one fresh dev agent session; TDD at the public boundary; the four cargo gates must pass before commit. Tasks numbered to match `plan.md`.

## Phase 0 — Groundwork

- [ ] **T1. Workspace skeleton + quality gates** — 9 member crates, empty libs with boundary doc-comments, `[workspace.lints]` (`clippy::unwrap_used`, `clippy::expect_used`), `rust-toolchain.toml`, committed `Cargo.lock`. AC: `check`/`test`/`fmt --check`/`clippy -D warnings` all green. (S/M)
- [ ] **T2. CI workflow (macOS-only subset)** — `.github/workflows/ci.yml` runs the 4 gates on `macos-latest`; comment documents Linux/Windows deferral. AC: green CI run on `main`. (S)

**Checkpoint A:** workspace builds; all gates green locally + CI.

## Phase 1 — Foundation crates (pure logic, host-testable)

- [ ] **T3. browser-domain: IDs & revisions** — `TabId`, `ElementId` (opaque), `DocumentRevision`, `ElementHandle`, `ProfileId`; typed parse errors, serde round-trips, stable wire format. AC: malformed IDs fail typed; no panics. (S)
- [ ] **T4. browser-domain: errors & capabilities** — `BrowserError` mapping 1:1 to the 12 MCP_SPEC §5 error codes; `EngineCapabilities` set. AC: table-tested mapping; no paths/stack traces in `Display`. (S)
- [ ] **T5. browser-domain: snapshot model, limits, URL policy** — `Snapshot`/`SnapshotElement`, `SnapshotLimits`/`ScreenshotLimits`/`RequestLimits` (validated ctors), `UrlPolicy` (http/https allowed; file:/custom denied by default). AC: snapshot JSON matches MCP_SPEC §4; URL policy accepts/rejects per SECURITY §4. (M)
- [ ] **T6. persistence: db + migrations + settings (+ADR-009)** — `rusqlite` `Db`, `PRAGMA user_version` migrations, typed settings repo. AC: idempotent migrations on `tempfile`; DECISIONS.md ADR-009 written; no secret columns. (M)
- [ ] **T7. persistence: profiles & MCP endpoint metadata repos** — `profiles` table + repo; MCP endpoint metadata (enabled, port policy, token_file *path only*). AC: duplicate profile names typed-error; test asserts no token column. (S/M)
- [ ] **T8. page-bridge: bridge protocol (Rust)** — versioned `BridgeMessage`/`BridgeRequest`/`BridgeResponse` schema (snapshot request, interaction ops, events) with strict serde + `deny_unknown_fields`. AC: round-trip and malformed-message rejection tests; protocol version field. (S/M)
- [ ] **T9. page-bridge: bridge JS asset (`bridge-v1.js`)** — `include_str!` script: element discovery (a11y-oriented), element registry, interaction primitives, event reporting, sensitive-element marking. AC: bounded registry size; masks password/payment values in emitted data; messages conform to T8 schema (fixture outputs parsed+validated in Rust). (M/L)
- [ ] **T10. snapshot: SnapshotBuilder + ElementRegistry** — consumes bridge output, applies `SnapshotLimits` (truncation metadata, per-node text cap, depth cap, total bytes), masks sensitive values, assigns/invalidates opaque `ElementId`s scoped to (tab, revision). AC: tests for truncation flags, masking (password never present), registry invalidation on revision bump. (M)

**Checkpoint B (Foundation):** all four crates' tests green; snapshot JSON fixture golden-tested; no GUI deps introduced.

## Phase 2 — Core & engine

- [ ] **T11. browser-engine: `BrowserEngine` trait + capability model + MockEngine** — conceptual ops from ARCHITECTURE §6 (tab lifecycle, navigate, reload, back/forward, query state, evaluate-restricted-bridge-script, snapshot, click/type/scroll/select/wait, screenshot); capability set; `MockEngine` in-memory implementation. AC: MockEngine satisfies trait contract tests; capability-gated ops return `UNSUPPORTED_CAPABILITY`. (M)
- [ ] **T12. browser-core: TabManager** — typed tab model, create/close/switch/reload with no dangling references; per-tab command queue (serialized). AC: ops after close return `TAB_NOT_FOUND`; two concurrent commands on one tab serialize deterministically. (M)
- [ ] **T13. browser-core: navigation lifecycle + event bus + revisions** — event bus (bounded) emitting tab/navigation/state events; revision increments on navigation start; stale-ID rejection logic. AC: navigating invalidates prior element IDs (`STALE_ELEMENT`); bounded bus overflow → `RESOURCE_LIMIT`, never unbounded growth. (M)
- [ ] **T14. browser-core: command dispatch to engine thread** — async `BrowserHandle` over bounded mpsc to engine actor; timeout-bounded `send_and_wait`. AC: engine actor (Mock) never receives commands after tab close; timeout returns `TIMEOUT`; no `unwrap` in paths. (M)
- [ ] **T15. browser-core: profile manager** — profiles via T7 repo, per-profile native data directory layout, cross-process lock refusal (lock-file marker), persistence of last active tab per profile. AC: profile dirs distinct; concurrent second-process open fails closed with typed error. (S/M)
- [ ] **T16. Wry macOS spike (M0 vertical slice)** — tao+wry window, one WebView, init-script injection, two-way bridge message, script eval with structured result, navigate + screenshot. AC: smoke test binary (`app/examples/spike.rs`) proves each capability on macOS; results recorded in `docs/PLATFORMS.md` with macOS + WebView runtime versions. (M)
- [ ] **T17. browser-engine-wry: adapter (macOS) (+ADR-011)** — `BrowserEngine` impl over wry/tao event loop; command/reply channel from Tokio side to event-loop thread; tab lifecycle; screenshot. AC: contract tests from T11 pass against the wry adapter on macOS; no WebView object touched off the event-loop thread (audited). (L)
- [ ] **T18. bridge + snapshot integration over wry (macOS)** — inject bridge JS on every navigation, collect snapshot, feed T10 builder, maintain registry with revisions. AC: end-to-end (fixture page served by local test HTTP server) snapshot round-trip; ID invalidation on navigation. (M)
- [ ] **T19. interactions over wry (macOS)** — click/type/scroll/wait via bridge; revision validation at execution time; bounded scroll amounts; wait conditions with bounded timeouts. AC: fixture-form tests type+click and observe result; typed text never logged (test greps tracing output). (M)
- [ ] **T20. Linux/Windows platform gating (unverified)** — `#[cfg(target_os)]` modules with code paths written but marked unverified; `docs/PLATFORMS.md` matrix rows marked "code present, not verified on this host". AC: `cargo check --workspace` green on macOS; no doc claims Linux/Windows support. (S)

**Checkpoint C (Core):** MockEngine end-to-end core flows green on host; macOS wry integration tests green; PLATFORMS.md honest.

## Phase 3 — MCP server

- [ ] **T21. MCP SDK decision + transport spike (+ADR-008)** — evaluate `rmcp` Streamable HTTP server on macOS; fallback = minimal JSON-RPC 2.0 over Axum (spec subset: initialize, tools/list, tools/call). AC: working `initialize` + `tools/list` round-trip over HTTP in tests; ADR-008 written with the decision and version pins. (M)
- [ ] **T22. Transport, auth, Origin, limits** — Axum server bound `127.0.0.1` only; bearer-token middleware (constant-time compare); Origin validation (reject missing/invalid, no wildcard CORS); Host checks; request-body + response-size limits; rate limit on screenshot/snapshot. AC: unauthenticated → `UNAUTHORIZED`; bad Origin → `ORIGIN_REJECTED`; oversized body → `RESOURCE_LIMIT`; tests assert listener socket is loopback-only. (M)
- [ ] **T23. Tool registry & JSON schemas (MCP_SPEC sync)** — the 14 MVP tools with input schemas exactly per MCP_SPEC §4; schema fixtures snapshot-tested. AC: `tools/list` output matches committed golden schema; MCP_SPEC.md cross-checked in the same commit. (M)
- [ ] **T24. Tool handlers via browser-core** — each handler validates args → resolves via core commands → maps `BrowserError` to MCP error codes (T4 mapping); per-tab serialization; revision re-validation at execution. AC: integration tests against MockEngine cover every tool's success + each error path; no handler imports wry/browser-engine-wry. (L)
- [ ] **T25. Connection manifest + token lifecycle (+ADR-010)** — token generation (OS CSPRNG), storage file `0600` in app-data, manifest JSON (schema_version, endpoint, transport, token_file — no token), token rotation, manifest cleanup on shutdown. AC: manifest content golden-tested and token-absent asserted; rotation invalidates old token (test). (S/M)

**Checkpoint D (MCP):** an MCP client completes initialize/tools-list/tools-call against the app on macOS (curl-based integration test).

## Phase 4 — App, security, release

- [ ] **T26. Shell decision ADR-007** — evaluate Tauri 2 vs custom tao/wry shell against the T16/T17 learnings; write ADR-007. AC: decision recorded with trade-offs; chosen path documented in TECH_STACK.md. (S)
- [ ] **T27. Desktop shell (macOS, chosen path)** — window, tab bar, address bar, back/forward/reload, loading indicator, MCP status indicator; UI drives browser-core commands only. AC: automated shell smoke test where feasible + scripted manual flow. (L)
- [ ] **T28. App lifecycle + settings + MCP auto-start** — startup order per ARCHITECTURE §11 (settings → profile/core → bind 127.0.0.1 → token → manifest → ready); shutdown with bounded in-flight cancellation; settings: profile location, MCP enable/disable, port, auth reset. AC: integration test boots app headless-core (engine Mock) and asserts ready state + manifest existence, then clean shutdown removes manifest. (M)
- [ ] **T29. End-to-end harness + fixtures** — local fixture server (forms, buttons, dynamic DOM, SPA navigation, password/payment fields, large DOM, delayed navigation); Rust e2e test walking: snapshot → type → click → navigate → back/forward → screenshot. AC: e2e green on macOS; closing tab invalidates IDs; snapshot limits respected at 500/2000 nodes. (M)
- [ ] **T30. Security audit & tests** — verify every SECURITY.md §8 case: unauthenticated rejection, Origin rejection, loopback-only bind, page-JS cannot invoke privileged commands (bridge schema strictness), stale-ID safety, password masking, secrets-absent-from-logs greps. AC: dedicated `tests/security/` suite green. (M)
- [ ] **T31. Performance baselines (measure, don't guess)** — record cold start to MCP-ready, idle RSS, per-tab RSS, snapshot latency @100/500/2000 nodes, click/type latency, screenshot latency on the dev Mac; write `docs/PERFORMANCE.md`. AC: numbers measured with methodology recorded; no invented targets. (S/M)
- [ ] **T32. macOS packaging (RC slice)** — app bundle build, profile dir in `~/Library/Application Support`, document signing/notarization steps (otherwise documented as not performed). AC: clean-install-from-bundle run on the dev machine passes the DEVELOPMENT.md §7 release checklist for macOS. (M)
- [ ] **T33. Docs sync & final honesty pass** — README status, ARCHITECTURE boundaries, MCP_SPEC ↔ actual schemas, SECURITY policy, DEPENDENCIES pins, DEVELOPMENT guide, DECISIONS ADRs current; PLATFORMS.md lists macOS-verified and Linux/Windows-unverified explicitly. AC: zero claims of unverified platform support. (M)
- [ ] **T34. Final Definition-of-Done review** — run all four gates + full test suite; verify MVP.md §5 acceptance tests that are macOS-executable; list deferred cross-OS items as open work. AC: no unsupported feature claimed. (S)

**Checkpoint E (Complete):** all gates green; e2e + security suites green; docs honest; macOS MVP criteria met; cross-OS work explicitly tracked as deferred.

## Explicitly out of scope (per MVP.md §3 — do not add)

Extensions, cloud sync, remote/LAN MCP, multi-workspace isolation, proxy management, CAPTCHA/anti-bot, network-interception UI, password manager, autofill, agent-facing arbitrary JS, download/upload workflows, mobile, full Playwright compatibility. Also deferred: Linux/Windows verification, `page_select_option`/`page_press_key`/`page_hover`/`page_downloads`/profile tools/`page_evaluate`, keychain-backed token storage, downloads, cookies.
