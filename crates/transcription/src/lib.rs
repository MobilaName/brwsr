//! OS-level call audio capture and local `tinyasr` transcription.
//!
//! This crate isolates audio capture, resampling, bounded buffering, and
//! `tinyasr` (`en-es-it-pt.tzf` + `silero_vad.onnx`) inference behind typed
//! domain boundaries.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod capture;
pub mod download;
pub mod handle;
pub mod model;
pub mod platform;
pub mod resampler;
pub mod ring_buffer;
pub mod tinyasr;
pub mod worker;

use std::fmt;

use browser_domain::TabId;
use serde::{Deserialize, Serialize};

pub use capture::{
    AudioCaptureBackend, AudioSampleSink, MockAudioCapture, MockTranscriber, TranscribedChunk,
    TranscriberBackend,
};
pub use download::{
    download_gzip_model_from_url, download_model, download_model_from_url, download_tinyasr_models,
    DownloadError, DownloadProgress,
};
pub use handle::{
    TranscriptFormat, TranscriptionHandle, TranscriptionReadQuery, TranscriptionReadResult,
    DEFAULT_READ_LIMIT, MAX_READ_LIMIT,
};
pub use model::{
    are_models_ready, is_model_ready, resolve_model_path, resolve_model_path_with_env,
    resolve_vad_path_for_model, resolve_vad_path_for_model_with_env, MODEL_ENV_VAR, MODEL_FILENAME,
    MODEL_NAME, MODEL_SHA256, MODEL_URL, VAD_ENV_VAR, VAD_FILENAME, VAD_SHA256, VAD_URL,
};
pub use platform::default_audio_capture;
pub use resampler::{
    downmix_to_mono, is_speech_rms, resample_to_16k, rms_energy, DEFAULT_RMS_THRESHOLD,
};
pub use ring_buffer::PcmRingBuffer;
pub use tinyasr::TinyAsrTranscriber;
pub use worker::{TranscriptionWorker, WorkerConfig, MAX_BUFFERED_SEGMENTS};

/// Target sample rate (Hz) expected by `tinyasr`.
pub const TRANSCRIPTION_SAMPLE_RATE: u32 = 16_000;

/// Audio capture source selection for a transcription session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioSource {
    /// System / call output audio.
    System,
    /// Local microphone input audio.
    Microphone,
    /// Both system output and microphone input, tagged per segment.
    Both,
}

impl fmt::Display for AudioSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::System => f.write_str("system"),
            Self::Microphone => f.write_str("microphone"),
            Self::Both => f.write_str("both"),
        }
    }
}

/// Lifecycle state of the transcription worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptionSessionState {
    /// No active transcription session.
    Idle,
    /// Actively capturing and transcribing audio.
    Running,
    /// Flushing remaining buffered audio before returning to idle.
    Stopping,
}

impl fmt::Display for TranscriptionSessionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Idle => f.write_str("idle"),
            Self::Running => f.write_str("running"),
            Self::Stopping => f.write_str("stopping"),
        }
    }
}

/// Summary metadata for a persisted transcription session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptionSessionSummary {
    /// Opaque session identifier (e.g. `tx-1`).
    pub session_id: String,
    /// Lifecycle state of the session.
    pub state: TranscriptionSessionState,
    /// Audio source used for this session.
    pub source: AudioSource,
    /// Optional BCP-47 / ISO-639-1 language hint.
    pub language: Option<String>,
    /// Optional browser tab associated with the session.
    pub tab_id: Option<TabId>,
    /// Session start timestamp (Unix seconds).
    pub started_at: i64,
    /// Session stop timestamp (Unix seconds), if stopped.
    pub stopped_at: Option<i64>,
    /// Total PCM samples dropped due to ring-buffer overflow.
    pub dropped_samples: u64,
}

/// A single transcribed speech segment produced by a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    /// Monotonically increasing 1-based sequence number within the session.
    pub seq: u64,
    /// Segment start offset in milliseconds from session start.
    pub start_ms: u64,
    /// Segment end offset in milliseconds from session start.
    pub end_ms: u64,
    /// Transcribed text for this segment.
    pub text: String,
    /// Audio source that produced this segment (`system` or `microphone`).
    pub source: AudioSource,
}

/// Current status of the transcription subsystem and pinned model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptionStatus {
    /// Current session lifecycle state.
    pub state: TranscriptionSessionState,
    /// Active session identifier, if any.
    pub session_id: Option<String>,
    /// Active audio source, if running or stopping.
    pub source: Option<AudioSource>,
    /// Optional BCP-47 / ISO-639-1 language hint for the active session.
    pub language: Option<String>,
    /// Optional browser tab associated with the active session.
    pub tab_id: Option<TabId>,
    /// Pinned TinyASR model identifier (`en-es-it-pt`).
    pub model_name: String,
    /// Whether the model file is present and non-empty at the resolved path.
    pub model_ready: bool,
    /// Number of segments currently retained in the session buffer.
    pub segments_buffered: usize,
    /// Total PCM samples dropped due to ring-buffer overflow.
    pub dropped_samples: u64,
    /// Recent persisted transcription sessions (newest first).
    #[serde(default)]
    pub recent_sessions: Vec<TranscriptionSessionSummary>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_types_serialize_to_expected_snake_case_wire_format() {
        assert_eq!(
            serde_json::to_string(&AudioSource::System).unwrap(),
            "\"system\""
        );
        assert_eq!(
            serde_json::to_string(&AudioSource::Microphone).unwrap(),
            "\"microphone\""
        );
        assert_eq!(
            serde_json::to_string(&AudioSource::Both).unwrap(),
            "\"both\""
        );
        assert_eq!(
            serde_json::to_string(&TranscriptionSessionState::Running).unwrap(),
            "\"running\""
        );
        assert_eq!(AudioSource::System.to_string(), "system");
        assert_eq!(AudioSource::Microphone.to_string(), "microphone");
        assert_eq!(AudioSource::Both.to_string(), "both");
    }

    #[test]
    fn transcript_segment_and_status_round_trip_json() {
        let seg = TranscriptSegment {
            seq: 1,
            start_ms: 0,
            end_ms: 1500,
            text: "hello world".to_string(),
            source: AudioSource::System,
        };
        let encoded = serde_json::to_string(&seg).unwrap();
        let decoded: TranscriptSegment = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, seg);

        let status = TranscriptionStatus {
            state: TranscriptionSessionState::Idle,
            session_id: None,
            source: None,
            language: None,
            tab_id: None,
            model_name: MODEL_NAME.to_string(),
            model_ready: false,
            segments_buffered: 0,
            dropped_samples: 0,
            recent_sessions: Vec::new(),
        };
        let status_json = serde_json::to_string(&status).unwrap();
        let decoded_status: TranscriptionStatus = serde_json::from_str(&status_json).unwrap();
        assert_eq!(decoded_status, status);
    }
}
