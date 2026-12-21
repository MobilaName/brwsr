# Implementation Plan: Persistent & Queryable Audio Transcription (Option 2)

## Overview
Enable Brwsr to record multi-hour audio transcription sessions and query them later (including across app restarts) by persisting transcription sessions and segments to SQLite via `crates/persistence`, and extending `transcription_read` with time-range filtering (`start_ms` / `end_ms`), case-insensitive keyword search (`query`), and a compact text output format (`format: "text"`).

## Architecture Decisions
1. **Single SQLite backend for both production and tests (`crates/persistence`):**
   - Add migration v5 (`transcription_sessions`, `transcription_segments` with `(session_id, start_ms, end_ms)` index) and `TranscriptionRepo` to `crates/persistence`.
   - `WorkerConfig` gains `db_path: Option<PathBuf>` (`None` in unit tests uses `Db::open_in_memory()`, `Some(brwsr.db)` in `AppRuntime` uses on-disk SQLite). This eliminates duplicate query/filtering logic between an in-memory `VecDeque` and SQLite.
2. **Unlimited retention by default, optional cap for tests:**
   - Change `WorkerConfig::max_segments` from `usize` to `Option<usize>` with `Default` = `None` (unlimited retention in SQLite for 2+ hour sessions), while preserving `Some(n)` eviction for existing bounded-buffer tests.
3. **Collision-free session IDs across restarts:**
   - Initialize `WorkerState::session_counter` from `TranscriptionRepo::max_session_number()` on startup so `tx-<N>` IDs never collide when Brwsr restarts against an existing `brwsr.db`.
4. **Extend `transcription_read` & `transcription_status` rather than adding new tools:**
   - Keep `transcription_read` 100% backwards-compatible (`format: "segments"` default), adding optional `start_ms`, `end_ms`, `query` (case-insensitive substring via SQLite `INSTR(LOWER(text), LOWER(?)) > 0`), and `format: "text"` (`[HH:MM:SS] (source) text` lines in a `text` field).
   - Add `recent_sessions` to `TranscriptionStatus` so a later agent can discover past `session_id`s after `transcription_stop` or an app restart.
5. **Bounded DB Retention & Cleanup:**
   - Automatic pruning via `WorkerConfig::retention_max_sessions` (default `Some(20)`) and `WorkerConfig::retention_max_age_secs` (default `Some(30 * 24 * 3600)` — 30 days), executed on worker startup and `start_session`. Never deletes an active (`state != 'idle'`) session; `ON DELETE CASCADE` removes all child `transcription_segments`.
   - Explicit on-demand cleanup via `TranscriptionRepo::delete_session(session_id)` and the `transcription_delete` MCP tool (rejects deleting an active session), so users/agents can purge sensitive transcripts immediately.
6. **Privacy & Security:**
   - Never log `query` strings, transcript `text`, or audio samples in `tracing` or error messages.
   - Ensure all new SQLite column names pass `schema_contains_no_secret_columns` in `crates/persistence/src/migrations.rs`.

## Disk Space & Target Hygiene
The workspace currently has ~14 GiB free disk space and `target/` is ~8.5 GiB. During implementation and verification:
- Run **targeted** `cargo test -p <crate>` and `cargo clippy -p <crate>` commands instead of full-workspace builds where possible.
- Avoid creating unnecessary build profiles or duplicate target directories.
- If `target/debug` grows excessively during iteration, prune incremental caches (`rm -rf target/debug/incremental`) or clean unused test binaries rather than wiping the entire `target/` mid-loop.

## Task List

### Phase 1: Foundation (`crates/persistence`)
- [ ] Task 1: Add SQLite migration v5 and `TranscriptionRepo` in `crates/persistence`

### Checkpoint: Foundation
- [ ] `cargo test -p persistence` passes (including `schema_contains_no_secret_columns`)

### Phase 2: Core Worker & Handle (`crates/transcription`)
- [ ] Task 2: Replace in-memory `VecDeque` with SQLite `Db` in `TranscriptionWorker` and add filtered query support to `TranscriptionHandle`

### Checkpoint: Core Worker
- [ ] `cargo test -p transcription` passes (including restart persistence, time-range, keyword, and compact text tests)

### Phase 3: App Wiring, MCP Tool & Docs (`crates/app`, `crates/mcp-server`, docs)
- [ ] Task 3: Wire `db_path` in `crates/app`, extend `transcription_read` + add `transcription_delete` in `crates/mcp-server`, and update golden fixture & docs

### Checkpoint: MCP & Integration
- [ ] `cargo test -p mcp-server --test transcription_handlers` and `tools_list_golden` pass
- [ ] `cargo test -p app --test app_lifecycle` passes

### Phase 4: Security & Final Verification
- [ ] Task 4: Run security log-redaction tests, formatting, and targeted clippy checks

### Checkpoint: Complete
- [ ] All acceptance criteria met
- [ ] `cargo fmt --all -- --check` and targeted `clippy` / `test` pass without warnings

## Risks and Mitigations
| Risk | Impact | Mitigation |
|------|--------|------------|
| Disk exhaustion in `target/debug` during test runs | High | Use targeted `-p <crate>` cargo commands; clean `target/debug/incremental` if free space drops |
| `tx-<N>` primary key collision after app restart | High | Initialize `session_counter` from `MAX` numeric `tx-<N>` suffix in `transcription_sessions` |
| Breaking existing `tools_list_golden.json` or `transcription_read` callers | Med | Keep all new `transcription_read` fields optional with backwards-compatible defaults; update golden JSON in Task 3 |
| SQLite lock contention between `AppRuntime` and `transcription-worker` thread | Med | `Db::open` already configures `journal_mode = WAL` and `busy_timeout = 5000`; `transcription-worker` owns its own `Db` connection |
