# Todo: Reliable Agent Interaction (see interaction-plan.md)

## Phase 0
- [x] T0 Calendar/popup fixture + failing repro tests

## Phase 1: Snapshot quality
- [x] T1 Deep popups reachable in default snapshot (+ `focus:"popup"`)
- [x] T2 Collapse duplicate cell/gridcell
- [x] T3 Honour `max_elements`; name unnamed buttons
- [x] Checkpoint: fixture days in default snapshot; fmt/clippy/tests green

## Phase 2: Identity and revisions
- [x] T4 Stable element IDs across snapshots (ADR)
- [x] T5 Revision tracks DOM mutation (ADR)
- [x] Checkpoint: untouched IDs survive snapshot→click→snapshot

## Phase 3: Action feedback
- [x] T6 Click/type `effect` report, accurate `dom_changed`
- [x] T7 `page_act_batch` effect + `stop_on_no_effect`

## Phase 4: Loading and discovery
- [x] T8 Fix stuck `loading` after redirects (parallel-safe)
- [x] T9 `page_find` tool
- [x] T10 Docs, skill, e2e, live re-check on Booking/Skyscanner
- [x] Final checkpoint: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo check --workspace`
