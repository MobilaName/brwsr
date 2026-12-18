# Implementation Plan: Agent Browser MVP (from scratch)

## Overview

Build the complete Agent Browser MVP described by the repo docs (repo is docs-only today): a Rust cargo workspace whose desktop app embeds the OS-native WebView via Wry (macOS/WKWebView is the development and verification platform), starts an MCP Streamable HTTP server on `127.0.0.1` with bearer-token auth and Origin validation, and drives pages through a small, versioned, injected JavaScript bridge producing bounded accessibility-oriented snapshots with opaque element IDs bound to (tab, document revision).

Ordering follows the coordinator's constraints: groundwork → host-testable foundation crates (`browser-domain`, `persistence`, `page-bridge`, `snapshot`) → `browser-core`, `browser-engine`, `browser-engine-wry` → `mcp-server` → `app` → security/perf/docs. Within that layer order, each task still delivers a verifiable vertical behavior at a public boundary (TDD-friendly, one fresh agent per task).

## Ground rules — apply to EVERY task (binding, from AGENTS.md)

1. Read `AGENTS.md` and the spec sections the task cites before coding.
2. TDD: write the failing test at the public boundary first (types, builders, HTTP handlers, engine commands). No test → not done.
3. Gates green before commit: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo check --workspace`.
4. No `unwrap()`/`expect()` outside tests; typed errors (`thiserror`); bounded channels and bounded response sizes; never block the UI/event-loop thread; WebView objects are touched only on the owning event-loop thread via command/reply channels.
5. Never log passwords, typed text, form contents, cookies, auth headers, MCP tokens, API keys, prompts, or raw page content. Log metadata only (operation, duration, error code, IDs).
6. MCP handlers never call WebView APIs; they route through typed browser-core commands and the engine adapter.
7. Land directly on `main` via commits — **no pull requests**. Commit style: `T12(core): tab manager lifecycle`.
8. Docs duty in the same task: MCP schemas, persisted formats, security policy, platform claims, dependency versions.
9. Honesty: never claim a platform works without running it there. Linux/Windows code is `#[cfg]`-gated, marked unverified in code comments and `docs/PLATFORMS.md`.
10. Prefer the smallest implementation satisfying acceptance criteria; no new dependency for trivial functionality; pin versions; commit `Cargo.lock`.
11. Loop constraint: subagents cannot `send_message` and each dev task runs in a fresh subagent. Reviews happen in-contract here: each task's acceptance criteria + verification steps ARE the review checklist; if a coordinator review finds gaps, it re-spawns the task with findings appended. Remediation = re-run task, not cross-task chat.

## Workspace layout

```text
ai-browser/
├── Cargo.toml                # workspace: 9 member crates + [workspace.lints]
├── Cargo.lock                # committed
├── rust-toolchain.toml
├── .github/workflows/ci.yml  # macOS host gates (Linux/Windows jobs deferred)
├── crates/
│   ├── browser-domain/       # IDs, revisions, errors, capabilities, limits, URL policy, snapshot models
│   ├── persistence/          # rusqlite: migrations, settings, profiles, MCP endpoint metadata
│   ├── page-bridge/          # versioned bridge protocol (Rust) + injected JS asset (include_str!)
│   ├── snapshot/             # SnapshotBuilder (limits/truncation/masking) + ElementRegistry
│   ├── browser-engine/       # BrowserEngine trait, capability model, MockEngine
│   ├── browser-core/         # TabManager, navigation lifecycle, event bus, dispatch, profiles
│   ├── browser-engine-wry/   # Wry/tao adapter (macOS verified; Linux/Windows cfg-gated)
│   ├── mcp-server/           # Axum transport, auth/Origin/limits, tool registry + handlers, manifest/token
│   └── app/                  # Desktop shell, lifecycle, settings UI, e2e harness
├── assets/bridge/            # bridge-v1.js (source of include_str!)
├── docs/                     # PLATFORMS.md, PERFORMANCE.md (created by tasks)
└── tests/                    # fixtures/ (HTML), e2e/ (Rust harness)
```

`local-api` from ARCHITECTURE.md §4 is deliberately deferred ("if needed"): the internal command boundary lives in `browser-core`/`browser-engine` for MVP.

## Build-order dependency graph

```text
T1 workspace + gates ── T2 CI
   │
   ├─ T3 IDs/revisions ── T4 errors/capabilities ── T5 snapshot model/limits/URL policy
   │        │                                            │
   │        ├─ T6 persistence infra ── T7 persistence repos ├─ T8 bridge protocol ── T9 bridge JS
   │        │                                            │        │
   │        └───────────── T15 core profiles ─────────────┴─ T10 snapshot builder/registry
   │
T11 engine trait + MockEngine ── T12 tab manager ── T13 events/revisions ── T14 dispatch/stale checks
   │                                  │
T16 wry macOS spike ─────────── T17 wry adapter ── T18 bridge+snapshot integration ── T19 interactions
   │                                  │
   │                                  └─ T20 Linux/Windows cfg-gating
   │
T21 MCP SDK decision ── T22 transport/auth ── T23 tool registry/schemas ── T24 tool handlers ── T25 manifest/token
   │
T26 shell ADR ── T27 app shell (macOS) ── T28 app lifecycle/settings ── T29 e2e harness
   │
T30 security audit ── T31 perf baselines ── T32 macOS packaging ── T33 docs sync ── T34 final DoD review
```

Milestone mapping: M0 ≈ T1–T2, T16 (macOS slice; cross-OS spike honestly out of reach), T26. M1 ≈ T11–T15, T17. M2 ≈ T21–T25, T28. M3 ≈ T8–T10, T18–T19, T24, T29. M4 ≈ T32–T33 (macOS only; cross-OS packaging documented as unverified/deferred, never claimed).

## New ADRs to write during implementation (explicit doc tasks)

- **ADR-007** Desktop shell: Tauri 2 vs custom tao/wry shell (Task 26; decision gate per TECH_STACK.md).
- **ADR-008** MCP SDK: `rmcp` vs minimal in-house JSON-RPC 2.0 (Task 21).
- **ADR-009** SQLite access: `rusqlite` (recommended: small local metadata DB, synchronous calls isolated off the UI thread, smaller surface than `sqlx`) (Task 6).
- **ADR-010** Auth token storage: file with `0600` permissions in app-data dir for MVP; OS keychain later (Task 25).
- **ADR-011** Tab representation: one WebView per tab vs single reused WebView (Tasks 16–17).

## Cross-cutting design decisions

- **Command/reply boundary:** `browser-core` exposes an async API built on bounded `tokio::sync::mpsc` channels to the UI/WebView thread; every channel has an explicit bound; overflow returns `RESOURCE_LIMIT`, never blocks the caller forever.
- **Revision protocol:** every tab tracks `document_revision` (u64). Navigation start commits a new revision; bridge messages carry revision; element registry invalidates IDs on revision bump. All interaction commands validate revision at execution time (MCP_SPEC §6).
- **Sensitive-value policy:** masking lives in `snapshot` (Rust), not only in JS — page data is untrusted; the bridge marks elements as sensitive, and Rust re-validates and masks by role/attribute heuristics.
- **Mock-first testing:** `browser-engine::MockEngine` implements the trait in-memory so `browser-core`, `mcp-server`, and `app` logic are fully testable on host without a WebView. Wry-specific integration tests are the only macOS-GUI-dependent tests.
- **Platform gating:** platform-specific adapter code is `#[cfg(target_os = ...)]` modules. `docs/PLATFORMS.md` records verified-vs-unverified status per capability; no unverified claim in any doc.

## Risks and mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Wry lacks needed capabilities (cookies, downloads, multi-tab focus) on macOS | High | T16 spike proves the exact API surface before T17 commits to it; ADR-011 records fallback (tao multi-window vs single WebView). |
| `rmcp` Streamable HTTP server support immature | High | T21 decision task with a working spike; ADR-008 allows minimal in-house JSON-RPC over Axum fallback (spec-compliant subset). |
| Linux Wayland / Windows untestable from this dev machine | High (honesty) | T20 writes cfg-gated code + PLATFORMS.md "unverified" rows; MVP claims macOS-verified only; cross-OS is explicit deferred work. |
| UI-thread affinity bugs (WebView access from Tokio workers) | High | Typed command/reply channels enforced in design; code-review rule #4; MockEngine tests assert no direct engine calls off-thread. |
| Secret leakage via logs | High | Tracing layer with PII-filter allowlist (operation, duration, code, IDs); security test T30 greps logs for tokens/typed text. |
| Snapshot/response size blowups | Medium | Bounded limits in `browser-domain`; truncation metadata; tests at 100/500/2000 nodes (T31). |
| Scope creep beyond MVP | Medium | MVP.md exclusion list is a hard checklist; future tools in MCP_SPEC §7 not implemented. |

## Open questions (defaults chosen by coordinator, user pre-authorized full build)

- Tauri 2 vs custom shell (T26) — default: custom tao/wry shell (browser chrome is simpler than Tauri app fit).
- `rmcp` vs in-house MCP layer (T21) — default: `rmcp` if the spike passes, else in-house Axum JSON-RPC.
- Default MCP port policy: random ephemeral vs fixed default — default: random with persisted preference.
- Exact packaging/signing identity for macOS (T32) — default: unsigned local build + documented notarization steps.
