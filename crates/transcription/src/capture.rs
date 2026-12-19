//! Audio capture and transcription backend traits plus deterministic mocks.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use browser_domain::BrowserError;

use crate::{AudioSource, PcmRingBuffer};

/// Thread-safe, bounded PCM sample sink partitioned by [`AudioSource`].
///
/// Audio capture backends push 16 kHz mono `f32` samples into this sink, and
/// [`crate::TranscriptionWorker`] drains chunks from it.
#[derive(Debug, Clone)]
pub struct AudioSampleSink {
    system: Arc<Mutex<PcmRingBuffer>>,
    microphone: Arc<Mutex<PcmRingBuffer>>,
}

impl AudioSampleSink {
    /// Creates a new sink with `capacity_per_source` samples per stream.
    pub fn new(capacity_per_source: usize) -> Self {
        Self {
            system: Arc::new(Mutex::new(PcmRingBuffer::new(capacity_per_source))),
            microphone: Arc::new(Mutex::new(PcmRingBuffer::new(capacity_per_source))),
        }
    }

    /// Pushes 16 kHz mono `f32` samples into the buffer for `source`.
    ///
    /// If `source` is [`AudioSource::Both`], samples are routed to the system buffer.
    pub fn push(&self, source: AudioSource, samples_16k_mono: &[f32]) {
        if samples_16k_mono.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.buffer_for(source).lock() {
            guard.push_slice(samples_16k_mono);
        }
    }

    /// Non-blocking variant of [`AudioSampleSink::push`] for real-time OS audio callbacks.
    pub fn try_push(&self, source: AudioSource, samples_16k_mono: &[f32]) {
        if samples_16k_mono.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.buffer_for(source).try_lock() {
            guard.push_slice(samples_16k_mono);
        }
    }

    /// Number of buffered samples currently waiting for `source`.
    pub fn len(&self, source: AudioSource) -> usize {
        self.buffer_for(source)
            .lock()
            .map(|guard| guard.len())
            .unwrap_or(0)
    }

    /// Pops up to `max_samples` from `source` into `out`, returning the sample count read.
    pub fn pop_into(&self, source: AudioSource, out: &mut [f32]) -> usize {
        self.buffer_for(source)
            .lock()
            .map(|mut guard| guard.pop_into(out))
            .unwrap_or(0)
    }

    /// Total samples dropped across both source ring buffers due to overflow.
    pub fn dropped_samples(&self) -> u64 {
        let sys = self.system.lock().map(|g| g.dropped_samples()).unwrap_or(0);
        let mic = self
            .microphone
            .lock()
            .map(|g| g.dropped_samples())
            .unwrap_or(0);
        sys.saturating_add(mic)
    }

    /// Clears buffered samples in both source buffers.
    pub fn clear(&self) {
        if let Ok(mut guard) = self.system.lock() {
            guard.clear();
        }
        if let Ok(mut guard) = self.microphone.lock() {
            guard.clear();
        }
    }

    fn buffer_for(&self, source: AudioSource) -> &Arc<Mutex<PcmRingBuffer>> {
        match source {
            AudioSource::System | AudioSource::Both => &self.system,
            AudioSource::Microphone => &self.microphone,
        }
    }
}

/// Platform or mock audio capture backend producing 16 kHz mono `f32` PCM.
pub trait AudioCaptureBackend: Send {
    /// Starts capturing audio for `source` and writing 16 kHz mono `f32` frames to `sink`.
    fn start(&mut self, source: AudioSource, sink: AudioSampleSink) -> Result<(), BrowserError>;

    /// Stops any active capture stream.
    fn stop(&mut self) -> Result<(), BrowserError>;
}

/// A single raw transcribed chunk returned by a [`TranscriberBackend`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscribedChunk {
    /// Start offset in milliseconds relative to the start of the submitted PCM slice.
    pub start_ms: u64,
    /// End offset in milliseconds relative to the start of the submitted PCM slice.
    pub end_ms: u64,
    /// Transcribed text.
    pub text: String,
}

/// Speech-to-text inference backend operating on 16 kHz mono `f32` PCM slices.
pub trait TranscriberBackend: Send {
    /// Ensures the underlying model/runtime is initialized before audio capture starts.
    fn prepare(&mut self) -> Result<(), BrowserError> {
        Ok(())
    }

    /// Transcribes `samples_16k_mono` with an optional language hint.
    fn transcribe(
        &mut self,
        samples_16k_mono: &[f32],
        language: Option<&str>,
    ) -> Result<Vec<TranscribedChunk>, BrowserError>;
}

/// Deterministic mock [`AudioCaptureBackend`] for unit and integration tests.
#[derive(Debug, Default)]
pub struct MockAudioCapture {
    batches: Vec<(AudioSource, Vec<f32>)>,
    start_error: Option<BrowserError>,
    started_source: Option<AudioSource>,
    stop_calls: usize,
}

impl MockAudioCapture {
    /// Creates an empty [`MockAudioCapture`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a preloaded `(source, samples_16k_mono)` batch pushed when `start` runs.
    pub fn with_batch(mut self, source: AudioSource, samples: Vec<f32>) -> Self {
        self.batches.push((source, samples));
        self
    }

    /// Configures `start` to fail with `error`.
    pub fn with_start_error(mut self, error: BrowserError) -> Self {
        self.start_error = Some(error);
        self
    }

    /// Returns the [`AudioSource`] passed to the last `start` call.
    pub fn started_source(&self) -> Option<AudioSource> {
        self.started_source
    }

    /// Returns the number of times `stop` was called.
    pub fn stop_calls(&self) -> usize {
        self.stop_calls
    }
}

impl AudioCaptureBackend for MockAudioCapture {
    fn start(&mut self, source: AudioSource, sink: AudioSampleSink) -> Result<(), BrowserError> {
        if let Some(err) = &self.start_error {
            return Err(err.clone());
        }
        self.started_source = Some(source);
        for (batch_source, samples) in &self.batches {
            if source == AudioSource::Both || *batch_source == source {
                sink.push(*batch_source, samples);
            }
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<(), BrowserError> {
        self.stop_calls += 1;
        Ok(())
    }
}

/// Deterministic mock [`TranscriberBackend`] for unit and integration tests.
#[derive(Debug, Default)]
pub struct MockTranscriber {
    responses: VecDeque<Result<Vec<TranscribedChunk>, BrowserError>>,
    prepare_error: Option<BrowserError>,
    fallback_text: Option<String>,
    calls: Arc<AtomicUsize>,
}

impl MockTranscriber {
    /// Creates a [`MockTranscriber`] with no scripted responses.
    pub fn new() -> Self {
        Self::default()
    }

    /// Configures `prepare` to fail with `error`.
    pub fn with_prepare_error(mut self, error: BrowserError) -> Self {
        self.prepare_error = Some(error);
        self
    }

    /// Queues a scripted transcription result for the next `transcribe` call.
    pub fn push_response(&mut self, response: Result<Vec<TranscribedChunk>, BrowserError>) {
        self.responses.push_back(response);
    }

    /// Sets fallback text emitted when the scripted queue is exhausted.
    pub fn with_fallback_text(mut self, text: impl Into<String>) -> Self {
        self.fallback_text = Some(text.into());
        self
    }

    /// Returns a shared counter incremented on each `transcribe` invocation.
    pub fn call_counter(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.calls)
    }
}

impl TranscriberBackend for MockTranscriber {
    fn prepare(&mut self) -> Result<(), BrowserError> {
        if let Some(err) = &self.prepare_error {
            return Err(err.clone());
        }
        Ok(())
    }

    fn transcribe(
        &mut self,
        samples_16k_mono: &[f32],
        _language: Option<&str>,
    ) -> Result<Vec<TranscribedChunk>, BrowserError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if let Some(next) = self.responses.pop_front() {
            return next;
        }
        if let Some(text) = &self.fallback_text {
            let duration_ms = ((samples_16k_mono.len() as u64) * 1000) / 16_000;
            return Ok(vec![TranscribedChunk {
                start_ms: 0,
                end_ms: duration_ms.max(1),
                text: text.clone(),
            }]);
        }
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_capture_routes_batches_to_sink_and_respects_source_filter() {
        let sink = AudioSampleSink::new(64);
        let mut capture = MockAudioCapture::new()
            .with_batch(AudioSource::System, vec![0.2, 0.3])
            .with_batch(AudioSource::Microphone, vec![0.4, 0.5, 0.6]);

        capture.start(AudioSource::Both, sink.clone()).unwrap();
        assert_eq!(capture.started_source(), Some(AudioSource::Both));
        assert_eq!(sink.len(AudioSource::System), 2);
        assert_eq!(sink.len(AudioSource::Microphone), 3);

        let mut sys = [0.0; 2];
        assert_eq!(sink.pop_into(AudioSource::System, &mut sys), 2);
        assert_eq!(sys, [0.2, 0.3]);

        capture.stop().unwrap();
        assert_eq!(capture.stop_calls(), 1);
    }

    #[test]
    fn mock_transcriber_returns_scripted_and_fallback_chunks() {
        let mut transcriber = MockTranscriber::new().with_fallback_text("fallback");
        let calls = transcriber.call_counter();
        transcriber.push_response(Ok(vec![TranscribedChunk {
            start_ms: 10,
            end_ms: 250,
            text: "hello".to_string(),
        }]));

        let first = transcriber.transcribe(&[0.1; 1600], Some("en")).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].text, "hello");

        let second = transcriber.transcribe(&[0.1; 1600], None).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].text, "fallback");
        assert_eq!(second[0].end_ms, 100);
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }
}
