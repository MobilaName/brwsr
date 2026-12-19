//! Dedicated background worker thread for audio draining, RMS gating, and transcription.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use browser_domain::{BrowserError, TabId};

use crate::capture::{AudioCaptureBackend, AudioSampleSink, TranscriberBackend};
use crate::handle::{
    TranscriptionHandle, TranscriptionReadResult, WorkerCommand, DEFAULT_READ_LIMIT, MAX_READ_LIMIT,
};
use crate::resampler::{is_speech_rms, DEFAULT_RMS_THRESHOLD};
use crate::{
    is_model_ready, AudioSource, TranscriptSegment, TranscriptionSessionState, TranscriptionStatus,
    MODEL_NAME, TRANSCRIPTION_SAMPLE_RATE,
};

/// Default maximum number of [`TranscriptSegment`]s retained per session.
pub const MAX_BUFFERED_SEGMENTS: usize = 2_000;

/// Configuration for [`TranscriptionWorker`].
#[derive(Debug, Clone)]
pub struct WorkerConfig {
    /// Path to `ggml-large-v3-turbo-q5_0.bin` used for readiness reporting.
    pub model_path: PathBuf,
    /// Number of 16 kHz mono samples per inference chunk.
    pub chunk_samples: usize,
    /// Ring buffer capacity per audio source (in 16 kHz mono samples).
    pub ring_capacity_per_source: usize,
    /// Maximum number of transcript segments retained in memory.
    pub max_segments: usize,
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
            chunk_samples: 32_000,
            ring_capacity_per_source: 16_000 * 30,
            max_segments: MAX_BUFFERED_SEGMENTS,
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
    sink: AudioSampleSink,
    state: TranscriptionSessionState,
    session_counter: u64,
    active_session: Option<ActiveSession>,
    last_session_id: Option<String>,
    segments: VecDeque<TranscriptSegment>,
    next_seq: u64,
    scratch: Vec<f32>,
}

impl WorkerState {
    fn new(
        capture: Box<dyn AudioCaptureBackend>,
        transcriber: Box<dyn TranscriberBackend>,
        config: WorkerConfig,
    ) -> Self {
        let sink = AudioSampleSink::new(config.ring_capacity_per_source);
        let chunk_len = config.chunk_samples.max(1);
        Self {
            capture,
            transcriber,
            config,
            sink,
            state: TranscriptionSessionState::Idle,
            session_counter: 0,
            active_session: None,
            last_session_id: None,
            segments: VecDeque::new(),
            next_seq: 1,
            scratch: vec![0.0; chunk_len],
        }
    }

    fn status(&self) -> TranscriptionStatus {
        TranscriptionStatus {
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
            segments_buffered: self.segments.len(),
            dropped_samples: self.sink.dropped_samples(),
        }
    }

    fn handle_command(&mut self, cmd: WorkerCommand) {
        match cmd {
            WorkerCommand::Status { reply } => {
                let _ = reply.send(Ok(self.status()));
            }
            WorkerCommand::Start {
                source,
                language,
                tab_id,
                reply,
            } => {
                let _ = reply.send(self.start_session(source, language, tab_id));
            }
            WorkerCommand::Read {
                session_id,
                since_seq,
                limit,
                reply,
            } => {
                let _ = reply.send(self.read_segments(&session_id, since_seq, limit));
            }
            WorkerCommand::Stop { session_id, reply } => {
                let _ = reply.send(self.stop_session(session_id.as_deref()));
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
        self.segments.clear();
        self.next_seq = 1;
        self.session_counter = self.session_counter.saturating_add(1);
        let session_id = format!("tx-{}", self.session_counter);

        self.capture.start(source, self.sink.clone())?;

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

        Ok(self.status())
    }

    fn read_segments(
        &self,
        session_id: &str,
        since_seq: Option<u64>,
        limit: Option<usize>,
    ) -> Result<TranscriptionReadResult, BrowserError> {
        let effective_limit = limit.unwrap_or(DEFAULT_READ_LIMIT);
        if effective_limit == 0 || effective_limit > MAX_READ_LIMIT {
            return Err(BrowserError::InvalidArgument {
                message: format!("limit must be between 1 and {MAX_READ_LIMIT}"),
            });
        }

        let known = self
            .active_session
            .as_ref()
            .map(|s| s.session_id.as_str())
            .or(self.last_session_id.as_deref());
        if known != Some(session_id) {
            return Err(BrowserError::InvalidArgument {
                message: format!("unknown transcription session: {session_id}"),
            });
        }

        let cursor = since_seq.unwrap_or(0);
        let mut matching = self.segments.iter().filter(|seg| seg.seq > cursor);
        let mut page = Vec::with_capacity(effective_limit.min(self.segments.len()));
        for seg in matching.by_ref().take(effective_limit) {
            page.push(seg.clone());
        }
        let has_more = matching.next().is_some();
        let next_seq = page.last().map(|s| s.seq).unwrap_or(cursor);

        Ok(TranscriptionReadResult {
            session_id: session_id.to_owned(),
            state: self.state,
            segments: page,
            next_seq,
            has_more,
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
        stop_res?;

        Ok(self.status())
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
            self.next_seq = self.next_seq.saturating_add(1);
            let segment = TranscriptSegment {
                seq,
                start_ms: offset_ms.saturating_add(chunk.start_ms),
                end_ms: offset_ms.saturating_add(chunk.end_ms),
                text: trimmed.to_owned(),
                source,
            };
            self.push_segment(segment);
        }
    }

    fn push_segment(&mut self, segment: TranscriptSegment) {
        let max_segments = self.config.max_segments.max(1);
        if self.segments.len() >= max_segments {
            self.segments.pop_front();
        }
        self.segments.push_back(segment);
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
        let poll_interval = config.poll_interval;
        let queue_capacity = config.command_queue_capacity.max(1);
        let (tx, rx) = mpsc::sync_channel::<WorkerCommand>(queue_capacity);

        std::thread::Builder::new()
            .name("transcription-worker".to_owned())
            .spawn(move || {
                let mut worker = WorkerState::new(capture, transcriber, config);
                loop {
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
                }
            })
            .map_err(|err| BrowserError::EngineError {
                detail: format!("failed to spawn transcription worker: {err}"),
            })?;

        Ok(TranscriptionHandle::new(tx))
    }
}
