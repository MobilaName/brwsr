# Implementation Plan: Reliable Agent Interaction (Booking.com / Skyscanner findings)

## Overview
A live session against booking.com and skyscanner.com showed Brwsr can navigate, type and click, but agents cannot reliably complete a search-form flow. Findings (F1–F6) are turned into small, test-first tasks. This is a plan only; no code has been changed.

| ID | Finding | Evidence |
|----|---------|----------|
| F1 | Date-picker cells missing from default snapshot (`max depth reached`, default `max_depth` 16 in `assets/bridge/bridge-v1.js:869`) | Cells only visible via `root_element_id` snapshot of the tabpanel |
| F2 | `document_revision` stayed `2` across many DOM changes; element IDs re-minted on every snapshot; IDs go stale after clicks | `begin_snapshot` invalidates all active IDs (`crates/snapshot/src/registry.rs`) |
| F3 | `page_click` returned `performed:true, dom_changed:false` when UI changed or when the click had no effect (Jan 17 not applied) | No effect verification |
| F4 | Each date appears twice (`cell` + `gridcell`) | Duplicate IDs for same target |
| F5 | Tab stuck `loading:true` after a redirect (`?chal_t=…`); `navigation_complete`/`network_idle` time out; snapshots return `NAVIGATION_IN_PROGRESS` | `LoadStage::Started` without `Finished` in `crates/browser-engine-wry/src/backend.rs` |
| F6 | `max_elements` seemed ignored; many unnamed buttons; 67 KB default snapshot | |

## Architecture Decisions
- **Data model first:** define "what is a revision" (DOM-mutation counter vs navigation counter) before touching handlers. Changes to revision/ID semantics need an ADR in `DECISIONS.md` (AGENTS.md rule: no silent change to accepted decisions).
- **Stable IDs over re-minting:** the bridge keeps a WeakMap element→bridge id; the host `reregister_preserved` path already exists and should be the default for unchanged elements. Stale only when the element is detached.
- **Click feedback, not new tools:** extend existing action responses with *additive* optional fields (`effect`) so tool schemas stay backward compatible; update `MCP_SPEC.md`.
- **No arbitrary JS tool** (AGENTS.md): `page_find` is a typed, bounded query over the same snapshot data.
- **Build the lever:** a reusable bridge JS harness fixture (calendar widget with deep nesting + re-rendering) is built first and used by tasks 2–6.

## Dependency Graph
```
T0 fixture/repro ─┬─ T1 depth/popup scoping ──────────┐
                  ├─ T2 duplicate role collapse ──────┤
                  ├─ T3 stable IDs ── T4 revision ── T5 click effect ── T8 batch uses effect
                  └─ T6 loading-stuck fix             │
T7 page_find (needs T3) ───────────────────────────── T9 docs/skill/e2e
```

## Task List

### Phase 0: Lever
- [ ] T0: Calendar/popup test fixture + reproduction tests (red)

### Phase 1: Snapshot quality (independent, parallelizable after T0)
- [ ] T1: Snapshot reaches deep popups (F1)
- [ ] T2: Collapse duplicate `cell`/`gridcell` (F4)
- [ ] T3: `max_elements` honoured + names for unnamed buttons (F6)

### Checkpoint: Snapshot
- [ ] Fixture calendar days appear in a default snapshot; tests, fmt, clippy pass

### Phase 2: Identity and revisions (sequential; high risk, so early)
- [ ] T4: Stable element IDs across snapshots (F2)
- [ ] T5: Revision bumps on real DOM mutation (F2, ADR)

### Checkpoint: Identity
- [ ] Snapshot→click→snapshot keeps untouched IDs valid; revision changes only on mutation/navigation

### Phase 3: Action feedback
- [ ] T6: Click/type effect report (F3)
- [ ] T7: `page_act_batch` consumes effect and stops on no-effect (optional flag)

### Phase 4: Loading and discovery
- [ ] T8: Fix stuck `loading` after redirects (F5)
- [ ] T9: `page_find` tool (name/role/text query)

### Checkpoint: Complete
- [x] Live e2e on a local fixture page: search form with combobox + 2-month date picker completes in ≤ 8 calls
- [x] Docs/skill updated; manual re-run against Booking and Skyscanner

---

## Task T0: Calendar/popup fixture and failing tests
**Description:** Add a static HTML fixture (combobox with listbox, date picker whose cells are >16 levels deep and re-render on selection, duplicated `cell`/`gridcell`) and a JS harness test, extending `crates/page-bridge/tests/bridge_js_harness.mjs`.
**Acceptance criteria:**
- [ ] Fixture reproduces F1, F2, F3, F4 as failing tests
- [ ] Fixture is reusable by e2e tests in `crates/app/tests/e2e.rs`
**Verification:** `cargo test -p page-bridge` (new tests red for the right reason); `node crates/page-bridge/tests/bridge_js_harness.mjs`
**Dependencies:** None
**Files:** `crates/page-bridge/tests/bridge_js_harness.mjs`, `tests/fixtures/datepicker.html`
**Scope:** Small

## Task T1: Snapshot reaches deep popups
**Description:** Replace the flat depth cut-off for open popups: count depth relative to the nearest dialog/listbox/grid/tabpanel, or raise the cap when the subtree is interactive, and add a `focus: "popup"` option that roots at the topmost open dialog/popup. Warning remains when still truncated.
**Acceptance criteria:**
- [ ] Fixture calendar days appear in default snapshot without `root_element_id`
- [ ] Total size still bounded by `max_elements`
- [ ] `focus:"popup"` returns only the topmost open popup subtree
**Verification:** `cargo test -p page-bridge -p snapshot`; harness test
**Dependencies:** T0
**Files:** `assets/bridge/bridge-v1.js`, `crates/page-bridge/src/protocol.rs`, `crates/mcp-server/src/handlers.rs`, `MCP_SPEC.md`
**Scope:** Medium

## Task T2: Collapse duplicate cell/gridcell
**Description:** When a `cell` wraps a `gridcell` (or vice versa) with identical name/bounds, emit one element (prefer the interactive one).
**Acceptance:** [ ] One element per date in fixture; [ ] non-duplicate nested roles untouched
**Verification:** `cargo test -p page-bridge`
**Dependencies:** T0
**Files:** `assets/bridge/bridge-v1.js`, harness test
**Scope:** Small

## Task T3: Honour `max_elements`; name unnamed buttons
**Description:** Reproduce why `max_elements` did not limit output (likely applied after traversal or only to interactive set); derive accessible name fallbacks (`aria-label`, `title`, child `img alt`, svg `title`).
**Acceptance:** [ ] `max_elements:20` returns ≤ 20 and `truncated:true`; [ ] fixture icon buttons get names
**Verification:** `cargo test -p snapshot -p page-bridge`
**Dependencies:** T0
**Files:** `assets/bridge/bridge-v1.js`, `crates/snapshot/src/builder.rs`
**Scope:** Medium

## Task T4: Stable element IDs across snapshots
**Description:** Keep an ID for the same live DOM node across snapshots within a revision (and across revisions while the node stays attached). Use `reregister_preserved`; only detached nodes go stale. Needs an ADR.
**Acceptance:** [ ] Two consecutive snapshots return identical IDs for unchanged elements; [ ] detached node → `STALE_ELEMENT`; [ ] no ID reuse for different nodes
**Verification:** `cargo test -p snapshot -p browser-core`; e2e snapshot test
**Dependencies:** T0 (T1–T3 preferred first to avoid merge churn)
**Files:** `assets/bridge/bridge-v1.js`, `crates/snapshot/src/registry.rs`, `crates/browser-core/src/dispatch/snapshot.rs`, `DECISIONS.md`
**Scope:** Medium–Large (split if >5 files)

## Task T5: Revision tracks DOM mutation
**Description:** Bridge MutationObserver (throttled, no polling) sets a "dirty" flag/counter; the host exposes `document_revision` that increments on significant mutations or navigation, so `expected_revision` is meaningful. Combine with T4 so unchanged IDs survive revision bumps (revision check becomes advisory warning vs hard fail — decide in ADR).
**Acceptance:** [ ] Revision unchanged for no-op; [ ] increments after calendar re-render; [ ] mutation storm does not flood host (rate-limit test)
**Verification:** `cargo test -p browser-core -p page-bridge`
**Dependencies:** T4
**Files:** `assets/bridge/bridge-v1.js`, `crates/browser-core/src/dispatch/actions.rs`, `crates/page-bridge/src/protocol.rs`, `DECISIONS.md`
**Scope:** Large — split bridge side / host side if needed

## Task T6: Click and type report effect
**Description:** After an action, wait one short settle tick and report `effect`: `{target_state_changed, aria_changes[], value_after, focus_changed, new_popups}` (bounded, no typed text echoed for password fields; never log values). `dom_changed` must be accurate (fix false negatives). Non-trusted-event caveat documented if a click has zero effect.
**Acceptance:** [ ] Jan 17 click in fixture reports `target_state_changed:true` or `effect:"none"` honestly; [ ] `dom_changed` true when calendar re-renders
**Verification:** harness tests; `cargo test -p mcp-server -p browser-core`
**Dependencies:** T5
**Files:** `assets/bridge/bridge-v1.js`, `crates/page-bridge/src/protocol.rs`, `crates/mcp-server/src/handlers.rs`, `MCP_SPEC.md`
**Scope:** Medium

## Task T7: Batch uses effect
**Description:** `page_act_batch` includes per-step `effect` and optional `stop_on_no_effect` (default false).
**Acceptance:** [ ] Two-date selection in fixture works in one batch; [ ] no-effect step reported
**Verification:** `cargo test -p mcp-server`
**Dependencies:** T6
**Files:** `crates/mcp-server/src/batch_handler.rs`, `MCP_SPEC.md`
**Scope:** Small

## Task T8: Fix stuck `loading` after redirects
**Description:** Reproduce with a fixture server that redirects via JS (`location.replace`) and meta-refresh. Ensure `loading` is cleared when the final navigation finishes; add `dom_ready` fallback and make snapshot allowed after `DOMContentLoaded` with a `warnings:["loading"]` instead of `NAVIGATION_IN_PROGRESS`. Verify on macOS only; Windows/Linux behaviour documented as unverified.
**Acceptance:** [ ] Fixture page ends `loading:false`; [ ] `page_wait navigation_complete` returns; [ ] snapshot during slow subresources works
**Verification:** `cargo test -p browser-engine-wry -p browser-core`; e2e
**Dependencies:** None (can run parallel with T1–T3)
**Files:** `crates/browser-engine-wry/src/backend.rs`, `crates/browser-core/src/dispatch/snapshot.rs`, `crates/browser-core/src/dispatch/handle.rs`, `docs/PLATFORMS.md`
**Scope:** Medium

## Task T9: `page_find`
**Description:** Typed tool: `{tab_id, query?, role?, text?, limit≤50, visible_only}` returning matching elements (id, role, name, state) with current revision. Same masking rules as snapshot.
**Acceptance:** [ ] Finds "Search" button in fixture; [ ] password/hidden fields never returned; [ ] limit enforced
**Verification:** `cargo test -p mcp-server`; manifest test updated
**Dependencies:** T4
**Files:** `crates/mcp-server/src/handlers.rs`, `manifest.rs`, `crates/browser-core/src/dispatch/snapshot.rs`, `MCP_SPEC.md`, `skills.rs`
**Scope:** Medium

## Task T10: Docs, skill, e2e and live re-check
**Description:** Update `MCP_SPEC.md`, brwsr SKILL.md, `DECISIONS.md`; add e2e on the fixture; manually re-run Booking/Skyscanner flow.
**Acceptance:** [x] All docs reflect schema changes; [x] e2e green
**Verification:** full AGENTS.md check set (`cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo check --workspace`)
**Dependencies:** all
**Scope:** Small

## Risks and Mitigations
| Risk | Impact | Mitigation |
|------|--------|------------|
| Stable IDs/revision change break existing clients | High | Additive fields; ADR; keep `STALE_ELEMENT` for detached nodes |
| MutationObserver cost on heavy pages | Med | Throttle, no polling, measure before claiming perf |
| Click no-effect due to untrusted JS events (site needs real pointer events) | Med | T6 reports honestly; follow-up: native input injection via engine |
| Booking/Skyscanner bot challenges | Med | Do not bypass; fixture-based tests only |
| Loading fix is WebKit-specific | Med | State macOS-only verification |

## Open Questions
1. Should a stale `expected_revision` stay a hard error once IDs are stable (T5), or become a warning when the element is still attached?
2. Is native (trusted) pointer input in scope, if T6 shows sites ignoring synthetic clicks?
3. Parallelize T1–T3 and T8 across agents (shared contract: snapshot JSON only)?
