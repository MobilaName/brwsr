# Todo: Persistent & Queryable Audio Transcription (Option 2)

## Task 1: SQLite migration v5 and `TranscriptionRepo` in `crates/persistence`

**Description:** Add schema migration v5 (`transcription_sessions` and `transcription_segments` tables with time-range index) and implement `TranscriptionRepo` in `crates/persistence` with unit tests.

**Acceptance criteria:**
- [x] `LATEST_SCHEMA_VERSION` bumped to `5`; `transcription_sessions` and `transcription_segments` tables created with `idx_transcription_segments_session_time (session_id, start_ms, end_ms)`.
- [x] `schema_contains_no_secret_columns` test passes with the new tables.
- [x] `TranscriptionRepo` supports `max_session_number`, `create_session`, `mark_session_state`, `get_session`, `list_sessions`, `delete_session`, `prune_sessions(max_sessions, max_age_secs, now_unix_secs)`, `insert_segment` (with optional `max_segments` cap), `count_segments`, and `query_segments` (`since_seq`, `start_ms`, `end_ms`, case-insensitive `query`, `limit` + `has_more`).
- [x] `prune_sessions` only deletes non-active (`state = 'idle'`) sessions and cascades segment deletion via `ON DELETE CASCADE`.
- [x] `Db::transcription(&self)` and public types are exported from `crates/persistence/src/lib.rs`.

**Verification:**
- [x] `cargo test -p persistence`

**Dependencies:** None

**Files likely touched:**
- `crates/persistence/src/migrations.rs`
- `crates/persistence/src/transcription.rs` (new)
- `crates/persistence/src/db.rs`
- `crates/persistence/src/lib.rs`

**Estimated scope:** Medium (4 files)

---

## Task 2: SQLite-backed `TranscriptionWorker` and filtered `TranscriptionHandle`

**Description:** Replace `VecDeque<TranscriptSegment>` in `crates/transcription` with `persistence::Db`, initialize `session_counter` from existing DB sessions, and add time-range, keyword, and compact text query support.

**Acceptance criteria:**
- [x] `WorkerConfig` has `db_path: Option<PathBuf>` (`None` uses `Db::open_in_memory()`), `max_segments: Option<usize>` (`None` = unlimited retention), `retention_max_sessions: Option<usize>` (default `Some(20)`), and `retention_max_age_secs: Option<u64>` (default `Some(30 * 24 * 3600)`).
- [x] `TranscriptionWorker::spawn` opens `Db` before spawning the thread (surfacing DB errors cleanly), runs `prune_sessions` on startup and `start_session`, and initializes `session_counter` from `max_session_number()`.
- [x] `TranscriptionStatus` includes `recent_sessions` summary list; `TranscriptionReadResult` supports `format: TranscriptFormat` (`Segments` | `Text`) with optional `text` field.
- [x] `TranscriptionHandle::read_filtered(TranscriptionReadQuery)` supports `since_seq`, `start_ms`, `end_ms`, `query`, `format`, and `limit`, and can query any persisted session (active, stopped, or from a prior worker run).
- [x] `TranscriptionHandle::delete_session(session_id)` deletes a stopped/past session (rejecting an active session with `InvalidArgument`).
- [x] Existing `TranscriptionHandle::read(session_id, since_seq, limit)` remains backwards-compatible.

**Verification:**
- [x] `cargo test -p transcription`

**Dependencies:** Task 1

**Files likely touched:**
- `crates/transcription/Cargo.toml`
- `crates/transcription/src/lib.rs`
- `crates/transcription/src/handle.rs`
- `crates/transcription/src/worker.rs`
- `crates/transcription/tests/session_lifecycle.rs`

**Estimated scope:** Medium (5 files)

---

## Task 3: Wire `db_path` in `crates/app`, extend `transcription_read`, and add `transcription_delete` MCP tool

**Description:** Configure `AppRuntime` to pass `brwsr.db` to `TranscriptionWorker`, extend `transcription_read` in `crates/mcp-server` with `start_ms`, `end_ms`, `query`, and `format`, add `transcription_delete` for explicit session cleanup, and update the golden schema fixture and docs.

**Acceptance criteria:**
- [x] `AppRuntime::boot_with_options` passes `db_path: Some(db_path.clone())` in `WorkerConfig`.
- [x] `transcription_read` schema and `TranscriptionReadArgs` accept optional `start_ms`, `end_ms`, `query`, and `format` (`"segments" | "text"`), validating `start_ms <= end_ms` and non-empty `query`.
- [x] `transcription_delete` (`session_id`) deletes a persisted stopped session and its segments (rejects unknown or currently active sessions).
- [x] `crates/mcp-server/tests/fixtures/tools_list_golden.json`, `MCP_SPEC.md`, and `crates/mcp-server/skills/brwsr/SKILL.md` are updated to match.
- [x] Integration tests in `crates/mcp-server/tests/transcription_handlers.rs` verify time-range, keyword, compact text, session deletion, and invalid-argument handling.

**Verification:**
- [x] `cargo test -p mcp-server`
- [x] `cargo test -p app --test app_lifecycle`

**Dependencies:** Task 2

**Files likely touched:**
- `crates/app/src/lifecycle.rs`
- `crates/mcp-server/src/handlers.rs`
- `crates/mcp-server/src/registry.rs`
- `crates/mcp-server/tests/transcription_handlers.rs`
- `crates/mcp-server/tests/fixtures/tools_list_golden.json`
- `crates/mcp-server/skills/brwsr/SKILL.md`
- `MCP_SPEC.md`

**Estimated scope:** Medium-Large (7 files; mostly small schema/doc updates alongside handler)

---

## Task 4: Security, formatting, and clippy verification

**Description:** Verify no transcript text or search queries are logged, and run formatting, clippy, and security tests across affected crates while keeping `target/debug` disk usage bounded.

**Acceptance criteria:**
- [x] `cargo fmt --all -- --check` passes.
- [x] `cargo clippy -p persistence -p transcription -p mcp-server -p app --all-targets -- -D warnings` passes.
- [x] `cargo test --test logs_and_masking` (or workspace security test) passes, confirming transcript text and query strings are not logged.

**Verification:**
- [x] `cargo fmt --all -- --check`
- [x] `cargo clippy -p persistence -p transcription -p mcp-server -p app --all-targets -- -D warnings`
- [x] `cargo test --test logs_and_masking`

**Dependencies:** Task 3

**Files likely touched:**
- None (verification only; fix any lint/test issues if found)

**Estimated scope:** XS
