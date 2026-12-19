//! Linux audio capture backend (PulseAudio / PipeWire / ALSA via `cpal`).
//!
//! **Status: code present, unverified on host.** Compiled/tested on macOS host only.

use browser_domain::BrowserError;
use cpal::traits::{DeviceTrait, HostTrait};

use crate::capture::{AudioCaptureBackend, AudioSampleSink};
use crate::platform::start_cpal_input_stream;
use crate::AudioSource;

/// Linux [`AudioCaptureBackend`] using `cpal`.
///
/// **Unverified on host:** Linux audio capture has not been executed on a
/// Linux host in this environment.
pub struct LinuxAudioCapture {
    system_stream: Option<cpal::Stream>,
    mic_stream: Option<cpal::Stream>,
}

impl std::fmt::Debug for LinuxAudioCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinuxAudioCapture")
            .field("system_active", &self.system_stream.is_some())
            .field("mic_active", &self.mic_stream.is_some())
            .finish()
    }
}

impl Default for LinuxAudioCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxAudioCapture {
    /// Creates an idle [`LinuxAudioCapture`] backend.
    pub fn new() -> Self {
        Self {
            system_stream: None,
            mic_stream: None,
        }
    }
}

impl AudioCaptureBackend for LinuxAudioCapture {
    fn start(&mut self, source: AudioSource, sink: AudioSampleSink) -> Result<(), BrowserError> {
        if self.system_stream.is_some() || self.mic_stream.is_some() {
            return Err(BrowserError::InvalidArgument {
                message: "audio capture is already active".to_owned(),
            });
        }

        let host = cpal::default_host();
        let start_monitor = |s: AudioSampleSink| -> Result<cpal::Stream, BrowserError> {
            let mut devices = host
                .input_devices()
                .map_err(|err| BrowserError::EngineError {
                    detail: format!("failed to enumerate Linux audio input devices: {err}"),
                })?;
            let monitor = devices
                .find(|dev| {
                    dev.description()
                        .map(|d| d.name().to_ascii_lowercase().contains("monitor"))
                        .unwrap_or(false)
                })
                .ok_or_else(|| BrowserError::EngineError {
                    detail: "no Linux monitor audio device found for system capture".to_owned(),
                })?;
            start_cpal_input_stream(&monitor, s, AudioSource::System, "linux-monitor")
        };
        let start_mic = |s: AudioSampleSink| -> Result<cpal::Stream, BrowserError> {
            let device = host
                .default_input_device()
                .ok_or_else(|| BrowserError::EngineError {
                    detail: "no default Linux microphone input device found".to_owned(),
                })?;
            start_cpal_input_stream(&device, s, AudioSource::Microphone, "microphone")
        };

        match source {
            AudioSource::System => {
                self.system_stream = Some(start_monitor(sink)?);
            }
            AudioSource::Microphone => {
                self.mic_stream = Some(start_mic(sink)?);
            }
            AudioSource::Both => {
                let sys = start_monitor(sink.clone())?;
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

impl Drop for LinuxAudioCapture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
