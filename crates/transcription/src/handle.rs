//! Async-safe, cloneable handle for communicating with [`crate::TranscriptionWorker`].

use std::sync::mpsc::{SyncSender, TrySendError};

use browser_domain::{BrowserError, TabId};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::{AudioSource, TranscriptSegment, TranscriptionSessionState, TranscriptionStatus};

/// Default number of transcript segments returned by `read` when `limit` is omitted.
pub const DEFAULT_READ_LIMIT: usize = 100;

/// Maximum number of transcript segments returned by a single `read` call.
pub const MAX_READ_LIMIT: usize = 500;

/// Output format for [`TranscriptionHandle::read_filtered`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptFormat {
    /// Return structured [`TranscriptSegment`] items.
    #[default]
    Segments,
    /// Return a compact `[HH:MM:SS] (source) text` string in `text`.
    Text,
}

/// Filter and formatting parameters for [`TranscriptionHandle::read_filtered`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptionReadQuery {
    /// Session identifier to read.
    pub session_id: String,
    /// Return segments with `seq > since_seq`.
    pub since_seq: Option<u64>,
    /// Return segments overlapping `[start_ms, ..)` (`end_ms >= start_ms`).
    pub start_ms: Option<u64>,
    /// Return segments overlapping `(.., end_ms]` (`start_ms <= end_ms`).
    pub end_ms: Option<u64>,
    /// Optional case-insensitive substring filter on segment text.
    pub query: Option<String>,
    /// Output format (`segments` or `text`).
    pub format: TranscriptFormat,
    /// Maximum number of segments to return (1..=500, default 100).
    pub limit: Option<usize>,
}

impl TranscriptionReadQuery {
    /// Creates a default [`TranscriptionReadQuery`] for `session_id`.
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            since_seq: None,
            start_ms: None,
            end_ms: None,
            query: None,
            format: TranscriptFormat::Segments,
            limit: None,
        }
    }
}

/// Paginated transcript read result returned by [`TranscriptionHandle::read`] and
/// [`TranscriptionHandle::read_filtered`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptionReadResult {
    /// Session identifier that produced these segments.
    pub session_id: String,
    /// Current state of the transcription worker.
    pub state: TranscriptionSessionState,
    /// Output format used for this result.
    #[serde(default)]
    pub format: TranscriptFormat,
    /// Segments matching the query, bounded by `limit` (empty when `format == Text`).
    pub segments: Vec<TranscriptSegment>,
    /// Compact formatted transcript when `format == Text`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Cursor for the next incremental `read` call.
    pub next_seq: u64,
    /// Whether additional matching segments exist beyond `next_seq`.
    pub has_more: bool,
}

pub(crate) enum WorkerCommand {
    Status {
        reply: oneshot::Sender<Result<TranscriptionStatus, BrowserError>>,
    },
    Start {
        source: AudioSource,
        language: Option<String>,
        tab_id: Option<TabId>,
        reply: oneshot::Sender<Result<TranscriptionStatus, BrowserError>>,
    },
    Read {
        query: TranscriptionReadQuery,
        reply: oneshot::Sender<Result<TranscriptionReadResult, BrowserError>>,
    },
    Stop {
        session_id: Option<String>,
        reply: oneshot::Sender<Result<TranscriptionStatus, BrowserError>>,
    },
    DeleteSession {
        session_id: String,
        reply: oneshot::Sender<Result<(), BrowserError>>,
    },
}

/// Async-safe, `Clone + Send + Sync` facade over [`crate::TranscriptionWorker`].
#[derive(Debug, Clone)]
pub struct TranscriptionHandle {
    sender: SyncSender<WorkerCommand>,
}

impl TranscriptionHandle {
    pub(crate) fn new(sender: SyncSender<WorkerCommand>) -> Self {
        Self { sender }
    }

    /// Queries the current transcription status and model readiness.
    pub async fn status(&self) -> Result<TranscriptionStatus, BrowserError> {
        self.send_command(|reply| WorkerCommand::Status { reply })
            .await
    }

    /// Starts a new transcription session for `source`.
    pub async fn start(
        &self,
        source: AudioSource,
        language: Option<String>,
        tab_id: Option<TabId>,
    ) -> Result<TranscriptionStatus, BrowserError> {
        self.send_command(|reply| WorkerCommand::Start {
            source,
            language,
            tab_id,
            reply,
        })
        .await
    }

    /// Reads buffered transcript segments for `session_id` after `since_seq`.
    pub async fn read(
        &self,
        session_id: &str,
        since_seq: Option<u64>,
        limit: Option<usize>,
    ) -> Result<TranscriptionReadResult, BrowserError> {
        self.read_filtered(TranscriptionReadQuery {
            since_seq,
            limit,
            ..TranscriptionReadQuery::new(session_id)
        })
        .await
    }

    /// Reads transcript segments using time-range, keyword, and format filters.
    pub async fn read_filtered(
        &self,
        query: TranscriptionReadQuery,
    ) -> Result<TranscriptionReadResult, BrowserError> {
        self.send_command(|reply| WorkerCommand::Read { query, reply })
            .await
    }

    /// Stops the active session (optionally checking `session_id`) and flushes remaining audio.
    pub async fn stop(
        &self,
        session_id: Option<&str>,
    ) -> Result<TranscriptionStatus, BrowserError> {
        let session_id = session_id.map(str::to_owned);
        self.send_command(|reply| WorkerCommand::Stop { session_id, reply })
            .await
    }

    /// Deletes a stopped or past transcription session and all of its segments.
    pub async fn delete_session(&self, session_id: &str) -> Result<(), BrowserError> {
        let session_id = session_id.to_owned();
        self.send_command(|reply| WorkerCommand::DeleteSession { session_id, reply })
            .await
    }

    async fn send_command<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<Result<T, BrowserError>>) -> WorkerCommand,
    ) -> Result<T, BrowserError> {
        let (tx, rx) = oneshot::channel();
        match self.sender.try_send(build(tx)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                return Err(BrowserError::ResourceLimit {
                    limit: "transcription command queue full".to_owned(),
                });
            }
            Err(TrySendError::Disconnected(_)) => {
                return Err(BrowserError::EngineError {
                    detail: "transcription worker is not running".to_owned(),
                });
            }
        }

        rx.await.map_err(|_| BrowserError::EngineError {
            detail: "transcription worker dropped reply".to_owned(),
        })?
    }
}
