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

/// Paginated transcript read result returned by [`TranscriptionHandle::read`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptionReadResult {
    /// Session identifier that produced these segments.
    pub session_id: String,
    /// Current state of the transcription worker.
    pub state: TranscriptionSessionState,
    /// Segments matching `seq > since_seq`, bounded by `limit`.
    pub segments: Vec<TranscriptSegment>,
    /// Cursor for the next incremental `read` call.
    pub next_seq: u64,
    /// Whether additional buffered segments exist beyond `next_seq`.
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
        session_id: String,
        since_seq: Option<u64>,
        limit: Option<usize>,
        reply: oneshot::Sender<Result<TranscriptionReadResult, BrowserError>>,
    },
    Stop {
        session_id: Option<String>,
        reply: oneshot::Sender<Result<TranscriptionStatus, BrowserError>>,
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
        let session_id = session_id.to_owned();
        self.send_command(|reply| WorkerCommand::Read {
            session_id,
            since_seq,
            limit,
            reply,
        })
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
