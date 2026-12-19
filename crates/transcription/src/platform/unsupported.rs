//! Fallback audio capture backend for unsupported target operating systems.

use browser_domain::BrowserError;

use crate::capture::{AudioCaptureBackend, AudioSampleSink};
use crate::AudioSource;

/// Fallback [`AudioCaptureBackend`] that returns an error on unsupported platforms.
#[derive(Debug, Default)]
pub struct UnsupportedAudioCapture;

impl UnsupportedAudioCapture {
    /// Creates an [`UnsupportedAudioCapture`] backend.
    pub fn new() -> Self {
        Self
    }
}

impl AudioCaptureBackend for UnsupportedAudioCapture {
    fn start(&mut self, _source: AudioSource, _sink: AudioSampleSink) -> Result<(), BrowserError> {
        Err(BrowserError::EngineError {
            detail: "OS-level audio capture is not supported on this platform".to_owned(),
        })
    }

    fn stop(&mut self) -> Result<(), BrowserError> {
        Ok(())
    }
}
