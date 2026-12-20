//! Typed audio transcription sessions and segments repository.
//!
//! Stores session metadata and transcribed segments for local querying and
//! retention management. Never logs transcript text or search queries.

use rusqlite::{Connection, OptionalExtension, Row};

use crate::error::PersistenceError;

const SESSION_COLUMNS: &str =
    "session_id, state, source, language, tab_id, started_at, stopped_at, dropped_samples";

/// Persisted metadata for a transcription session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptionSession {
    /// Opaque session identifier (e.g. `tx-1`).
    pub session_id: String,
    /// Lifecycle state (`running`, `stopping`, or `idle`).
    pub state: String,
    /// Audio source (`system`, `microphone`, or `both`).
    pub source: String,
    /// Optional BCP-47 / ISO-639-1 language hint.
    pub language: Option<String>,
    /// Optional browser tab identifier associated with the session.
    pub tab_id: Option<String>,
    /// Session start timestamp (Unix seconds).
    pub started_at: i64,
    /// Session stop timestamp (Unix seconds), if stopped.
    pub stopped_at: Option<i64>,
    /// Total PCM samples dropped due to ring-buffer overflow.
    pub dropped_samples: u64,
}

/// Input parameters for [`TranscriptionRepo::create_session`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTranscriptionSession {
    /// Opaque session identifier (e.g. `tx-1`).
    pub session_id: String,
    /// Initial lifecycle state (`running`, `stopping`, or `idle`).
    pub state: String,
    /// Audio source (`system`, `microphone`, or `both`).
    pub source: String,
    /// Optional BCP-47 / ISO-639-1 language hint.
    pub language: Option<String>,
    /// Optional browser tab identifier associated with the session.
    pub tab_id: Option<String>,
    /// Session start timestamp (Unix seconds).
    pub started_at: i64,
}

/// Input parameters for [`TranscriptionRepo::insert_segment`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTranscriptionSegment {
    /// Owning session identifier.
    pub session_id: String,
    /// Monotonically increasing 1-based sequence number within the session.
    pub seq: u64,
    /// Segment start offset in milliseconds from session start.
    pub start_ms: u64,
    /// Segment end offset in milliseconds from session start.
    pub end_ms: u64,
    /// Audio source (`system` or `microphone`).
    pub source: String,
    /// Transcribed speech text.
    pub text: String,
}

/// Persisted transcription segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptionSegment {
    /// Monotonically increasing 1-based sequence number within the session.
    pub seq: u64,
    /// Segment start offset in milliseconds from session start.
    pub start_ms: u64,
    /// Segment end offset in milliseconds from session start.
    pub end_ms: u64,
    /// Audio source (`system` or `microphone`).
    pub source: String,
    /// Transcribed speech text.
    pub text: String,
}

/// Filter parameters for [`TranscriptionRepo::query_segments`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptionSegmentQuery {
    /// Session identifier to query.
    pub session_id: String,
    /// Return segments with `seq > since_seq`.
    pub since_seq: Option<u64>,
    /// Return segments overlapping `[start_ms, ..)` (`end_ms >= start_ms`).
    pub start_ms: Option<u64>,
    /// Return segments overlapping `(.., end_ms]` (`start_ms <= end_ms`).
    pub end_ms: Option<u64>,
    /// Optional case-insensitive substring filter on `text`.
    pub query: Option<String>,
    /// Maximum number of segments to return.
    pub limit: usize,
}

/// Paginated result returned by [`TranscriptionRepo::query_segments`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptionSegmentPage {
    /// Matching segments ordered by `seq ASC`.
    pub segments: Vec<TranscriptionSegment>,
    /// Whether additional matching segments exist beyond `limit`.
    pub has_more: bool,
}

/// Repository for managing [`TranscriptionSession`] and segment records.
#[derive(Debug, Clone, Copy)]
pub struct TranscriptionRepo<'db> {
    conn: &'db Connection,
}

impl<'db> TranscriptionRepo<'db> {
    pub(crate) fn new(conn: &'db Connection) -> Self {
        Self { conn }
    }

    /// Returns the highest numeric `<N>` suffix among existing `tx-<N>` sessions,
    /// or `0` if none exist.
    pub fn max_session_number(&self) -> Result<u64, PersistenceError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT session_id FROM transcription_sessions WHERE session_id LIKE 'tx-%'",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut max_num = 0_u64;
        for row in rows {
            let id = row?;
            if let Some(num) = id.strip_prefix("tx-").and_then(|s| s.parse::<u64>().ok()) {
                max_num = max_num.max(num);
            }
        }
        Ok(max_num)
    }

    /// Creates a new transcription session and returns the stored record.
    pub fn create_session(
        &self,
        new: &NewTranscriptionSession,
    ) -> Result<TranscriptionSession, PersistenceError> {
        if new.session_id.trim().is_empty() {
            return Err(PersistenceError::InvalidTranscription {
                field: "session_id",
                reason: "must not be empty".to_owned(),
            });
        }
        self.conn.execute(
            "INSERT INTO transcription_sessions (
                 session_id, state, source, language, tab_id, started_at, stopped_at, dropped_samples
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, 0)",
            rusqlite::params![
                new.session_id,
                new.state,
                new.source,
                new.language,
                new.tab_id,
                new.started_at,
            ],
        )?;

        Ok(TranscriptionSession {
            session_id: new.session_id.clone(),
            state: new.state.clone(),
            source: new.source.clone(),
            language: new.language.clone(),
            tab_id: new.tab_id.clone(),
            started_at: new.started_at,
            stopped_at: None,
            dropped_samples: 0,
        })
    }

    /// Updates a session's lifecycle state and optionally sets `stopped_at` and
    /// `dropped_samples`. Returns `true` if a matching session existed.
    pub fn mark_session_state(
        &self,
        session_id: &str,
        state: &str,
        stopped_at: Option<i64>,
        dropped_samples: Option<u64>,
    ) -> Result<bool, PersistenceError> {
        let dropped = dropped_samples.map(u64_to_i64).transpose()?;
        let affected = self.conn.execute(
            "UPDATE transcription_sessions
             SET state = ?2,
                 stopped_at = COALESCE(?3, stopped_at),
                 dropped_samples = COALESCE(?4, dropped_samples)
             WHERE session_id = ?1",
            rusqlite::params![session_id, state, stopped_at, dropped],
        )?;
        Ok(affected > 0)
    }

    /// Loads a transcription session by `session_id`.
    pub fn get_session(
        &self,
        session_id: &str,
    ) -> Result<Option<TranscriptionSession>, PersistenceError> {
        let sql =
            format!("SELECT {SESSION_COLUMNS} FROM transcription_sessions WHERE session_id = ?1");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        stmt.query_row([session_id], row_to_session)
            .optional()
            .map_err(PersistenceError::from)?
            .transpose()
    }

    /// Lists up to `limit` most recent transcription sessions (newest first).
    pub fn list_sessions(
        &self,
        limit: usize,
    ) -> Result<Vec<TranscriptionSession>, PersistenceError> {
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let sql = format!(
            "SELECT {SESSION_COLUMNS}
             FROM transcription_sessions
             ORDER BY started_at DESC, rowid DESC
             LIMIT ?1"
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map([limit_i64], row_to_session)?;
        rows.collect::<Result<Vec<_>, _>>()?.into_iter().collect()
    }

    /// Deletes a session by `session_id` (cascading to its segments).
    /// Returns `true` if a row was deleted.
    pub fn delete_session(&self, session_id: &str) -> Result<bool, PersistenceError> {
        let affected = self.conn.execute(
            "DELETE FROM transcription_sessions WHERE session_id = ?1",
            [session_id],
        )?;
        Ok(affected > 0)
    }

    /// Prunes non-active (`state = 'idle'`) sessions exceeding `max_age_secs`
    /// or `max_sessions` (total sessions cap). Never deletes active sessions.
    /// Returns the total number of deleted sessions.
    pub fn prune_sessions(
        &self,
        max_sessions: Option<usize>,
        max_age_secs: Option<u64>,
        now_unix_secs: i64,
    ) -> Result<usize, PersistenceError> {
        let tx = self.conn.unchecked_transaction()?;
        let mut deleted = 0_usize;

        if let Some(age_secs) = max_age_secs {
            let age_i64 = i64::try_from(age_secs).unwrap_or(i64::MAX);
            let cutoff = now_unix_secs.saturating_sub(age_i64);
            deleted += tx.execute(
                "DELETE FROM transcription_sessions
                 WHERE state = 'idle'
                   AND COALESCE(stopped_at, started_at) < ?1",
                [cutoff],
            )?;
        }

        if let Some(max_total) = max_sessions {
            let active_count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM transcription_sessions WHERE state != 'idle'",
                [],
                |row| row.get(0),
            )?;
            let active_usize = usize::try_from(active_count).unwrap_or(0);
            let keep_idle =
                i64::try_from(max_total.saturating_sub(active_usize)).unwrap_or(i64::MAX);
            deleted += tx.execute(
                "DELETE FROM transcription_sessions
                 WHERE session_id IN (
                     SELECT session_id FROM transcription_sessions
                     WHERE state = 'idle'
                     ORDER BY started_at DESC, rowid DESC
                     LIMIT -1 OFFSET ?1
                 )",
                [keep_idle],
            )?;
        }

        tx.commit()?;
        Ok(deleted)
    }

    /// Inserts a segment into `session_id` and optionally enforces a
    /// `max_segments` cap by evicting the oldest segments in that session.
    pub fn insert_segment(
        &self,
        segment: &NewTranscriptionSegment,
        max_segments: Option<usize>,
    ) -> Result<(), PersistenceError> {
        let seq = u64_to_i64(segment.seq)?;
        let start_ms = u64_to_i64(segment.start_ms)?;
        let end_ms = u64_to_i64(segment.end_ms)?;

        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO transcription_segments (
                 session_id, seq, start_ms, end_ms, source, text
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                segment.session_id,
                seq,
                start_ms,
                end_ms,
                segment.source,
                segment.text,
            ],
        )?;

        if let Some(cap) = max_segments {
            let cap_i64 = i64::try_from(cap).unwrap_or(i64::MAX);
            tx.execute(
                "DELETE FROM transcription_segments
                 WHERE session_id = ?1
                   AND seq NOT IN (
                       SELECT seq FROM transcription_segments
                       WHERE session_id = ?1
                       ORDER BY seq DESC
                       LIMIT ?2
                   )",
                rusqlite::params![segment.session_id, cap_i64],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    /// Returns the number of persisted segments for `session_id`.
    pub fn count_segments(&self, session_id: &str) -> Result<usize, PersistenceError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM transcription_segments WHERE session_id = ?1",
            [session_id],
            |row| row.get(0),
        )?;
        usize::try_from(count).map_err(|_| PersistenceError::InvalidTranscription {
            field: "count",
            reason: format!("negative count {count}"),
        })
    }

    /// Queries segments for a session with optional `since_seq`, time-range,
    /// and case-insensitive substring filters, returning up to `limit` rows
    /// plus `has_more`.
    pub fn query_segments(
        &self,
        query: &TranscriptionSegmentQuery,
    ) -> Result<TranscriptionSegmentPage, PersistenceError> {
        let since_seq = query.since_seq.map(u64_to_i64).transpose()?;
        let start_ms = query.start_ms.map(u64_to_i64).transpose()?;
        let end_ms = query.end_ms.map(u64_to_i64).transpose()?;
        let keyword = query.query.as_deref().filter(|s| !s.is_empty());
        let fetch_limit = i64::try_from(query.limit.saturating_add(1)).unwrap_or(i64::MAX);

        let mut stmt = self.conn.prepare_cached(
            "SELECT seq, start_ms, end_ms, source, text
             FROM transcription_segments
             WHERE session_id = ?1
               AND (?2 IS NULL OR seq > ?2)
               AND (?3 IS NULL OR end_ms >= ?3)
               AND (?4 IS NULL OR start_ms <= ?4)
               AND (?5 IS NULL OR INSTR(LOWER(text), LOWER(?5)) > 0)
             ORDER BY seq ASC
             LIMIT ?6",
        )?;

        let rows = stmt.query_map(
            rusqlite::params![
                query.session_id,
                since_seq,
                start_ms,
                end_ms,
                keyword,
                fetch_limit,
            ],
            row_to_segment,
        )?;

        let mut segments = rows
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;

        let has_more = segments.len() > query.limit;
        if has_more {
            segments.truncate(query.limit);
        }

        Ok(TranscriptionSegmentPage { segments, has_more })
    }
}

fn row_to_session(
    row: &Row<'_>,
) -> rusqlite::Result<Result<TranscriptionSession, PersistenceError>> {
    let session_id: String = row.get(0)?;
    let state: String = row.get(1)?;
    let source: String = row.get(2)?;
    let language: Option<String> = row.get(3)?;
    let tab_id: Option<String> = row.get(4)?;
    let started_at: i64 = row.get(5)?;
    let stopped_at: Option<i64> = row.get(6)?;
    let dropped_raw: i64 = row.get(7)?;
    let dropped_samples = match i64_to_u64("dropped_samples", dropped_raw) {
        Ok(v) => v,
        Err(e) => return Ok(Err(e)),
    };

    Ok(Ok(TranscriptionSession {
        session_id,
        state,
        source,
        language,
        tab_id,
        started_at,
        stopped_at,
        dropped_samples,
    }))
}

fn row_to_segment(
    row: &Row<'_>,
) -> rusqlite::Result<Result<TranscriptionSegment, PersistenceError>> {
    let seq_raw: i64 = row.get(0)?;
    let start_raw: i64 = row.get(1)?;
    let end_raw: i64 = row.get(2)?;
    let source: String = row.get(3)?;
    let text: String = row.get(4)?;

    let seq = match i64_to_u64("seq", seq_raw) {
        Ok(v) => v,
        Err(e) => return Ok(Err(e)),
    };
    let start_ms = match i64_to_u64("start_ms", start_raw) {
        Ok(v) => v,
        Err(e) => return Ok(Err(e)),
    };
    let end_ms = match i64_to_u64("end_ms", end_raw) {
        Ok(v) => v,
        Err(e) => return Ok(Err(e)),
    };

    Ok(Ok(TranscriptionSegment {
        seq,
        start_ms,
        end_ms,
        source,
        text,
    }))
}

fn i64_to_u64(field: &'static str, value: i64) -> Result<u64, PersistenceError> {
    u64::try_from(value).map_err(|_| PersistenceError::InvalidTranscription {
        field,
        reason: format!("negative value {value}"),
    })
}

fn u64_to_i64(value: u64) -> Result<i64, PersistenceError> {
    i64::try_from(value).map_err(|_| PersistenceError::InvalidTranscription {
        field: "numeric",
        reason: "value exceeds i64::MAX".to_owned(),
    })
}
