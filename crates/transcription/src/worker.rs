//! Dedicated background worker thread for audio draining, RMS gating, and transcription.

use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use browser_domain::{BrowserError, TabId};
use persistence::{
    Db, NewTranscriptionSegment, NewTranscriptionSession, PersistenceError,
    TranscriptionSegmentQuery, TranscriptionSession,
};

use crate::capture::{AudioCaptureBackend, AudioSampleSink, TranscriberBackend};
use crate::handle::{
    TranscriptFormat, TranscriptionHandle, TranscriptionReadQuery, TranscriptionReadResult,
    WorkerCommand, DEFAULT_READ_LIMIT, MAX_READ_LIMIT,
};
use crate::resampler::{is_speech_rms, DEFAULT_RMS_THRESHOLD};
use crate::{
    is_model_ready, AudioSource, TranscriptSegment, TranscriptionSessionState,
    TranscriptionSessionSummary, TranscriptionStatus, MODEL_NAME, TRANSCRIPTION_SAMPLE_RATE,
};

/// Default maximum number of [`TranscriptSegment`]s retained per session when bounded.
pub const MAX_BUFFERED_SEGMENTS: usize = 2_000;

/// Default maximum number of persisted sessions retained by automatic pruning.
pub const DEFAULT_RETENTION_MAX_SESSIONS: usize = 20;

/// Default maximum age (in seconds) of persisted sessions retained by automatic pruning (30 days).
pub const DEFAULT_RETENTION_MAX_AGE_SECS: u64 = 30 * 24 * 3600;

const RECENT_SESSIONS_LIMIT: usize = 20;

/// Configuration for [`TranscriptionWorker`].
#[derive(Debug, Clone)]
pub struct WorkerConfig {
    /// Path to `ggml-large-v3-turbo-q5_0.bin` used for readiness reporting.
    pub model_path: PathBuf,
    /// Optional SQLite database path (`None` uses an in-memory database).
    pub db_path: Option<PathBuf>,
    /// Number of 16 kHz mono samples per inference chunk.
    pub chunk_samples: usize,
    /// Ring buffer capacity per audio source (in 16 kHz mono samples).
    pub ring_capacity_per_source: usize,
    /// Optional maximum number of transcript segments retained per session (`None` = unlimited).
    pub max_segments: Option<usize>,
    /// Optional maximum number of persisted sessions retained by pruning.
    pub retention_max_sessions: Option<usize>,
    /// Optional maximum age in seconds for persisted idle sessions.
    pub retention_max_age_secs: Option<u64>,
    /// RMS energy threshold below which chunks are treated as silence.
    pub rms_threshold: f32,
    /// Worker poll interval when draining audio buffers.
    pub poll_interval: Duration,
    /// Bounded capacity of the handle-to-worker command queue.
    pub command_queue_capacity: usize,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            model_path: PathBuf::new(),
            db_path: None,
            chunk_samples: 32_000,
            ring_capacity_per_source: 16_000 * 30,
            max_segments: None,
            retention_max_sessions: Some(DEFAULT_RETENTION_MAX_SESSIONS),
            retention_max_age_secs: Some(DEFAULT_RETENTION_MAX_AGE_SECS),
            rms_threshold: DEFAULT_RMS_THRESHOLD,
            poll_interval: Duration::from_millis(25),
            command_queue_capacity: 64,
        }
    }
}

struct ActiveSession {
    session_id: String,
    source: AudioSource,
    language: Option<String>,
    tab_id: Option<TabId>,
    system_samples: u64,
    microphone_samples: u64,
}

struct WorkerState {
    capture: Box<dyn AudioCaptureBackend>,
    transcriber: Box<dyn TranscriberBackend>,
    config: WorkerConfig,
    db: Db,
    sink: AudioSampleSink,
    state: TranscriptionSessionState,
    session_counter: u64,
    active_session: Option<ActiveSession>,
    last_session_id: Option<String>,
    next_seq: u64,
    last_persist_error: Option<String>,
    scratch: Vec<f32>,
}

impl WorkerState {
    fn new(
        capture: Box<dyn AudioCaptureBackend>,
        transcriber: Box<dyn TranscriberBackend>,
        config: WorkerConfig,
        db: Db,
    ) -> Result<Self, BrowserError> {
        let sink = AudioSampleSink::new(config.ring_capacity_per_source);
        let chunk_len = config.chunk_samples.max(1);
        let repo = db.transcription();
        reconcile_orphaned_sessions(&repo)?;
        prune_retention(&repo, &config)?;
        let session_counter = repo.max_session_number().map_err(persistence_err)?;
        Ok(Self {
            capture,
            transcriber,
            config,
            db,
            sink,
            state: TranscriptionSessionState::Idle,
            session_counter,
            active_session: None,
            last_session_id: None,
            next_seq: 1,
            last_persist_error: None,
            scratch: vec![0.0; chunk_len],
        })
    }

    fn status(&self) -> Result<TranscriptionStatus, BrowserError> {
        let repo = self.db.transcription();
        let count_target = self
            .active_session
            .as_ref()
            .map(|s| s.session_id.as_str())
            .or(self.last_session_id.as_deref());
        let segments_buffered = match count_target {
            Some(id) => repo.count_segments(id).map_err(persistence_err)?,
            None => 0,
        };
        let recent_sessions = repo
            .list_sessions(RECENT_SESSIONS_LIMIT)
            .map_err(persistence_err)?
            .into_iter()
            .map(session_to_summary)
            .collect();

        Ok(TranscriptionStatus {
            state: self.state,
            session_id: self.active_session.as_ref().map(|s| s.session_id.clone()),
            source: self.active_session.as_ref().map(|s| s.source),
            language: self
                .active_session
                .as_ref()
                .and_then(|s| s.language.clone()),
            tab_id: self.active_session.as_ref().and_then(|s| s.tab_id),
            model_name: MODEL_NAME.to_owned(),
            model_ready: is_model_ready(&self.config.model_path),
            segments_buffered,
            dropped_samples: self.sink.dropped_samples(),
            recent_sessions,
        })
    }

    fn handle_command(&mut self, cmd: WorkerCommand) {
        match cmd {
            WorkerCommand::Status { reply } => {
                let _ = reply.send(self.status());
            }
            WorkerCommand::Start {
                source,
                language,
                tab_id,
                reply,
            } => {
                let _ = reply.send(self.start_session(source, language, tab_id));
            }
            WorkerCommand::Read { query, reply } => {
                let _ = reply.send(self.read_segments(query));
            }
            WorkerCommand::Stop { session_id, reply } => {
                let _ = reply.send(self.stop_session(session_id.as_deref()));
            }
            WorkerCommand::DeleteSession { session_id, reply } => {
                let _ = reply.send(self.delete_session(&session_id));
            }
        }
    }

    fn start_session(
        &mut self,
        source: AudioSource,
        language: Option<String>,
        tab_id: Option<TabId>,
    ) -> Result<TranscriptionStatus, BrowserError> {
        if self.state != TranscriptionSessionState::Idle {
            return Err(BrowserError::InvalidArgument {
                message: "transcription session already active".to_owned(),
            });
        }

        self.transcriber.prepare()?;

        self.sink.clear();
        self.next_seq = 1;
        self.last_persist_error = None;
        self.session_counter = self.session_counter.saturating_add(1);
        let session_id = format!("tx-{}", self.session_counter);

        self.capture.start(source, self.sink.clone())?;

        let repo = self.db.transcription();
        if let Err(err) = repo.create_session(&NewTranscriptionSession {
            session_id: session_id.clone(),
            state: TranscriptionSessionState::Running.to_string(),
            source: source.to_string(),
            language: language.clone(),
            tab_id: tab_id.map(|id| id.to_string()),
            started_at: now_unix_secs(),
        }) {
            let _ = self.capture.stop();
            return Err(persistence_err(err));
        }

        prune_retention(&repo, &self.config)?;

        self.state = TranscriptionSessionState::Running;
        self.last_session_id = Some(session_id.clone());
        self.active_session = Some(ActiveSession {
            session_id,
            source,
            language,
            tab_id,
            system_samples: 0,
            microphone_samples: 0,
        });

        self.status()
    }

    fn read_segments(
        &self,
        query: TranscriptionReadQuery,
    ) -> Result<TranscriptionReadResult, BrowserError> {
        let effective_limit = validate_read_query(&query)?;

        let repo = self.db.transcription();
        let Some(session) = repo
            .get_session(&query.session_id)
            .map_err(persistence_err)?
        else {
            return Err(BrowserError::InvalidArgument {
                message: format!("unknown transcription session: {}", query.session_id),
            });
        };

        let cursor = query.since_seq.unwrap_or(0);
        let page = repo
            .query_segments(&TranscriptionSegmentQuery {
                session_id: query.session_id.clone(),
                since_seq: query.since_seq,
                start_ms: query.start_ms,
                end_ms: query.end_ms,
                query: query.query,
                limit: effective_limit,
            })
            .map_err(persistence_err)?;

        let segments: Vec<TranscriptSegment> = page
            .segments
            .into_iter()
            .map(|seg| TranscriptSegment {
                seq: seg.seq,
                start_ms: seg.start_ms,
                end_ms: seg.end_ms,
                text: seg.text,
                source: parse_source(&seg.source),
            })
            .collect();
        let next_seq = segments.last().map(|s| s.seq).unwrap_or(cursor);
        let session_state = if self
            .active_session
            .as_ref()
            .is_some_and(|s| s.session_id == query.session_id)
        {
            self.state
        } else {
            parse_state(&session.state)
        };

        let (segments, text) = match query.format {
            TranscriptFormat::Segments => (segments, None),
            TranscriptFormat::Text => (Vec::new(), Some(format_segments_text(&segments))),
        };

        Ok(TranscriptionReadResult {
            session_id: query.session_id,
            state: session_state,
            format: query.format,
            segments,
            text,
            next_seq,
            has_more: page.has_more,
        })
    }

    fn stop_session(
        &mut self,
        session_id: Option<&str>,
    ) -> Result<TranscriptionStatus, BrowserError> {
        let Some(active_id) = self.active_session.as_ref().map(|s| s.session_id.clone()) else {
            return Err(BrowserError::InvalidArgument {
                message: "no active transcription session".to_owned(),
            });
        };
        if let Some(expected) = session_id {
            if expected != active_id {
                return Err(BrowserError::InvalidArgument {
                    message: format!("unknown transcription session: {expected}"),
                });
            }
        }

        self.state = TranscriptionSessionState::Stopping;
        let stop_res = self.capture.stop();
        self.drain_active_sources(true);
        self.state = TranscriptionSessionState::Idle;
        self.active_session = None;

        self.db
            .transcription()
            .mark_session_state(
                &active_id,
                &TranscriptionSessionState::Idle.to_string(),
                Some(now_unix_secs()),
                Some(self.sink.dropped_samples()),
            )
            .map_err(persistence_err)?;

        stop_res?;
        if let Some(detail) = self.last_persist_error.take() {
            return Err(BrowserError::EngineError { detail });
        }

        self.status()
    }

    fn delete_session(&mut self, session_id: &str) -> Result<(), BrowserError> {
        if self
            .active_session
            .as_ref()
            .is_some_and(|s| s.session_id == session_id)
        {
            return Err(BrowserError::InvalidArgument {
                message: format!("cannot delete active transcription session: {session_id}"),
            });
        }

        let deleted = self
            .db
            .transcription()
            .delete_session(session_id)
            .map_err(persistence_err)?;
        if !deleted {
            return Err(BrowserError::InvalidArgument {
                message: format!("unknown transcription session: {session_id}"),
            });
        }

        if self.last_session_id.as_deref() == Some(session_id) {
            self.last_session_id = None;
        }
        Ok(())
    }

    fn drain_active_sources(&mut self, flush_remainder: bool) {
        let Some(source) = self.active_session.as_ref().map(|s| s.source) else {
            return;
        };
        match source {
            AudioSource::System => self.drain_source(AudioSource::System, flush_remainder),
            AudioSource::Microphone => self.drain_source(AudioSource::Microphone, flush_remainder),
            AudioSource::Both => {
                self.drain_source(AudioSource::System, flush_remainder);
                self.drain_source(AudioSource::Microphone, flush_remainder);
            }
        }
    }

    fn drain_source(&mut self, source: AudioSource, flush_remainder: bool) {
        let chunk_len = self.config.chunk_samples.max(1);
        loop {
            let available = self.sink.len(source);
            let to_read = if available >= chunk_len {
                chunk_len
            } else if flush_remainder && available > 0 {
                available
            } else {
                break;
            };

            let read = self.sink.pop_into(source, &mut self.scratch[..to_read]);
            if read == 0 {
                break;
            }
            self.process_chunk(source, read);
        }
    }

    fn process_chunk(&mut self, source: AudioSource, sample_count: usize) {
        let (offset_ms, language) = {
            let Some(session) = self.active_session.as_mut() else {
                return;
            };
            let counter = match source {
                AudioSource::Microphone => &mut session.microphone_samples,
                AudioSource::System | AudioSource::Both => &mut session.system_samples,
            };
            let offset_ms = (*counter * 1_000) / u64::from(TRANSCRIPTION_SAMPLE_RATE);
            *counter = counter.saturating_add(sample_count as u64);
            (offset_ms, session.language.clone())
        };

        let samples = &self.scratch[..sample_count];
        if !is_speech_rms(samples, self.config.rms_threshold) {
            return;
        }

        let Ok(chunks) = self.transcriber.transcribe(samples, language.as_deref()) else {
            return;
        };

        for chunk in chunks {
            let trimmed = chunk.text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let seq = self.next_seq;
            let segment = TranscriptSegment {
                seq,
                start_ms: offset_ms.saturating_add(chunk.start_ms),
                end_ms: offset_ms.saturating_add(chunk.end_ms),
                text: trimmed.to_owned(),
                source,
            };
            match self.push_segment(segment) {
                Ok(()) => {
                    self.next_seq = self.next_seq.saturating_add(1);
                }
                Err(err) => {
                    self.last_persist_error = Some(err.to_string());
                    break;
                }
            }
        }
    }

    fn push_segment(&self, segment: TranscriptSegment) -> Result<(), PersistenceError> {
        let Some(session_id) = self.active_session.as_ref().map(|s| s.session_id.as_str()) else {
            return Ok(());
        };
        self.db.transcription().insert_segment(
            &NewTranscriptionSegment {
                session_id: session_id.to_owned(),
                seq: segment.seq,
                start_ms: segment.start_ms,
                end_ms: segment.end_ms,
                source: segment.source.to_string(),
                text: segment.text,
            },
            self.config.max_segments,
        )
    }
}

/// Dedicated OS thread owning audio capture, resampling sink, and Whisper inference.
pub struct TranscriptionWorker;

impl TranscriptionWorker {
    /// Spawns a [`TranscriptionWorker`] on a dedicated `std::thread` and returns its [`TranscriptionHandle`].
    pub fn spawn(
        capture: Box<dyn AudioCaptureBackend>,
        transcriber: Box<dyn TranscriberBackend>,
        config: WorkerConfig,
    ) -> Result<TranscriptionHandle, BrowserError> {
        let db = match &config.db_path {
            Some(path) => Db::open(path),
            None => Db::open_in_memory(),
        }
        .map_err(persistence_err)?;

        let poll_interval = config.poll_interval;
        let queue_capacity = config.command_queue_capacity.max(1);
        let (tx, rx) = mpsc::sync_channel::<WorkerCommand>(queue_capacity);

        let mut worker = WorkerState::new(capture, transcriber, config, db)?;

        std::thread::Builder::new()
            .name("transcription-worker".to_owned())
            .spawn(move || loop {
                match rx.recv_timeout(poll_interval) {
                    Ok(cmd) => {
                        worker.handle_command(cmd);
                        while let Ok(queued) = rx.try_recv() {
                            worker.handle_command(queued);
                        }
                        if worker.state == TranscriptionSessionState::Running {
                            worker.drain_active_sources(false);
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if worker.state == TranscriptionSessionState::Running {
                            worker.drain_active_sources(false);
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            })
            .map_err(|err| BrowserError::EngineError {
                detail: format!("failed to spawn transcription worker: {err}"),
            })?;

        Ok(TranscriptionHandle::new(tx))
    }
}

fn reconcile_orphaned_sessions(
    repo: &persistence::TranscriptionRepo<'_>,
) -> Result<(), BrowserError> {
    let idle = TranscriptionSessionState::Idle.to_string();
    let now = now_unix_secs();
    for session in repo.list_sessions(usize::MAX).map_err(persistence_err)? {
        if session.state != idle {
            repo.mark_session_state(
                &session.session_id,
                &idle,
                Some(session.stopped_at.unwrap_or(now)),
                None,
            )
            .map_err(persistence_err)?;
        }
    }
    Ok(())
}

fn prune_retention(
    repo: &persistence::TranscriptionRepo<'_>,
    config: &WorkerConfig,
) -> Result<(), BrowserError> {
    let _ = repo
        .prune_sessions(
            config.retention_max_sessions,
            config.retention_max_age_secs,
            now_unix_secs(),
        )
        .map_err(persistence_err)?;
    Ok(())
}

fn validate_read_query(query: &TranscriptionReadQuery) -> Result<usize, BrowserError> {
    let effective_limit = query.limit.unwrap_or(DEFAULT_READ_LIMIT);
    if effective_limit == 0 || effective_limit > MAX_READ_LIMIT {
        return Err(BrowserError::InvalidArgument {
            message: format!("limit must be between 1 and {MAX_READ_LIMIT}"),
        });
    }
    if let (Some(start), Some(end)) = (query.start_ms, query.end_ms) {
        if start > end {
            return Err(BrowserError::InvalidArgument {
                message: "start_ms must be less than or equal to end_ms".to_owned(),
            });
        }
    }
    if let Some(ref q) = query.query {
        if q.trim().is_empty() {
            return Err(BrowserError::InvalidArgument {
                message: "query must not be empty".to_owned(),
            });
        }
    }
    Ok(effective_limit)
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn persistence_err(err: PersistenceError) -> BrowserError {
    BrowserError::EngineError {
        detail: err.to_string(),
    }
}

fn parse_source(raw: &str) -> AudioSource {
    match raw {
        "microphone" => AudioSource::Microphone,
        "both" => AudioSource::Both,
        _ => AudioSource::System,
    }
}

fn parse_state(raw: &str) -> TranscriptionSessionState {
    match raw {
        "running" => TranscriptionSessionState::Running,
        "stopping" => TranscriptionSessionState::Stopping,
        _ => TranscriptionSessionState::Idle,
    }
}

fn session_to_summary(session: TranscriptionSession) -> TranscriptionSessionSummary {
    TranscriptionSessionSummary {
        session_id: session.session_id,
        state: parse_state(&session.state),
        source: parse_source(&session.source),
        language: session.language,
        tab_id: session.tab_id.and_then(|s| TabId::parse(&s).ok()),
        started_at: session.started_at,
        stopped_at: session.stopped_at,
        dropped_samples: session.dropped_samples,
    }
}

fn format_segments_text(segments: &[TranscriptSegment]) -> String {
    segments
        .iter()
        .map(|seg| {
            let total_secs = seg.start_ms / 1_000;
            let hours = total_secs / 3_600;
            let mins = (total_secs % 3_600) / 60;
            let secs = total_secs % 60;
            format!(
                "[{hours:02}:{mins:02}:{secs:02}] ({}) {}",
                seg.source, seg.text
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}
