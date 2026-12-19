//! Windows audio capture backend (WASAPI loopback and input via `cpal`).
//!
//! **Status: code present, unverified on host.** Compiled/tested on macOS host only.

use browser_domain::BrowserError;
use cpal::traits::HostTrait;

use crate::capture::{AudioCaptureBackend, AudioSampleSink};
use crate::platform::start_cpal_input_stream;
use crate::AudioSource;

/// Windows [`AudioCaptureBackend`] using `cpal` WASAPI.
///
/// **Unverified on host:** Windows WASAPI capture has not been executed on a
/// Windows host in this environment.
pub struct WindowsAudioCapture {
    system_stream: Option<cpal::Stream>,
    mic_stream: Option<cpal::Stream>,
}

impl std::fmt::Debug for WindowsAudioCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowsAudioCapture")
            .field("system_active", &self.system_stream.is_some())
            .field("mic_active", &self.mic_stream.is_some())
            .finish()
    }
}

impl Default for WindowsAudioCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsAudioCapture {
    /// Creates an idle [`WindowsAudioCapture`] backend.
    pub fn new() -> Self {
        Self {
            system_stream: None,
            mic_stream: None,
        }
    }
}

impl AudioCaptureBackend for WindowsAudioCapture {
    fn start(&mut self, source: AudioSource, sink: AudioSampleSink) -> Result<(), BrowserError> {
        if self.system_stream.is_some() || self.mic_stream.is_some() {
            return Err(BrowserError::InvalidArgument {
                message: "audio capture is already active".to_owned(),
            });
        }

        let host = cpal::default_host();
        let start_loopback = |s: AudioSampleSink| -> Result<cpal::Stream, BrowserError> {
            let device = host
                .default_output_device()
                .ok_or_else(|| BrowserError::EngineError {
                    detail: "no default Windows output device for WASAPI loopback".to_owned(),
                })?;
            start_cpal_input_stream(&device, s, AudioSource::System, "wasapi-loopback")
        };
        let start_mic = |s: AudioSampleSink| -> Result<cpal::Stream, BrowserError> {
            let device = host
                .default_input_device()
                .ok_or_else(|| BrowserError::EngineError {
                    detail: "no default Windows microphone input device found".to_owned(),
                })?;
            start_cpal_input_stream(&device, s, AudioSource::Microphone, "microphone")
        };

        match source {
            AudioSource::System => {
                self.system_stream = Some(start_loopback(sink)?);
            }
            AudioSource::Microphone => {
                self.mic_stream = Some(start_mic(sink)?);
            }
            AudioSource::Both => {
                let sys = start_loopback(sink.clone())?;
                match start_mic(sink) {
                    Ok(mic) => {
                        self.system_stream = Some(sys);
                        self.mic_stream = Some(mic);
                    }
                    Err(err) => {
                        drop(sys);
                        return Err(err);
                    }
                }
            }
        }

        Ok(())
    }

    fn stop(&mut self) -> Result<(), BrowserError> {
        self.mic_stream.take();
        self.system_stream.take();
        Ok(())
    }
}

impl Drop for WindowsAudioCapture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
