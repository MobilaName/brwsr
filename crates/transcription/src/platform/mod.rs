//! OS-level audio capture backends gated by target operating system.

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub mod unsupported;

use browser_domain::BrowserError;
use cpal::traits::{DeviceTrait, StreamTrait};

use crate::capture::{AudioCaptureBackend, AudioSampleSink};
use crate::resampler::resample_to_16k;
use crate::AudioSource;

/// Returns the default OS-level [`AudioCaptureBackend`] for the current platform.
pub fn default_audio_capture() -> Box<dyn AudioCaptureBackend> {
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacOsAudioCapture::new())
    }
    #[cfg(target_os = "windows")]
    {
        Box::new(windows::WindowsAudioCapture::new())
    }
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::LinuxAudioCapture::new())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        Box::new(unsupported::UnsupportedAudioCapture::new())
    }
}

/// Resamples interleaved `f32` PCM to 16 kHz mono and pushes non-blockingly to `sink`.
pub fn push_interleaved_f32(
    sink: &AudioSampleSink,
    source: AudioSource,
    interleaved: &[f32],
    sample_rate: u32,
    channels: u16,
) {
    if interleaved.is_empty() || sample_rate == 0 || channels == 0 {
        return;
    }
    let resampled = resample_to_16k(interleaved, sample_rate, channels);
    if !resampled.is_empty() {
        sink.try_push(source, &resampled);
    }
}

/// Decodes planar little-endian `f32` channel buffers, resamples to 16 kHz mono,
/// and pushes non-blockingly to `sink` under `source`.
pub fn push_planar_f32_le_bytes(
    sink: &AudioSampleSink,
    source: AudioSource,
    channel_buffers: &[&[u8]],
    sample_rate: u32,
) {
    if channel_buffers.is_empty() || sample_rate == 0 {
        return;
    }

    let min_frames = channel_buffers
        .iter()
        .map(|buf| buf.len() / std::mem::size_of::<f32>())
        .min()
        .unwrap_or(0);
    if min_frames == 0 {
        return;
    }

    let ch_count = channel_buffers.len() as f32;
    let mut mono = Vec::with_capacity(min_frames);
    for frame_idx in 0..min_frames {
        let byte_offset = frame_idx * std::mem::size_of::<f32>();
        let mut sum = 0.0_f32;
        for ch_buf in channel_buffers {
            let bytes: [u8; 4] = [
                ch_buf[byte_offset],
                ch_buf[byte_offset + 1],
                ch_buf[byte_offset + 2],
                ch_buf[byte_offset + 3],
            ];
            sum += f32::from_le_bytes(bytes);
        }
        mono.push(sum / ch_count);
    }

    push_interleaved_f32(sink, source, &mono, sample_rate, 1);
}

/// Converts interleaved `cpal` samples to `f32`, resamples to 16 kHz mono,
/// and pushes non-blockingly to `sink` under `source`.
pub fn push_cpal_samples<T>(
    sink: &AudioSampleSink,
    source: AudioSource,
    interleaved: &[T],
    sample_rate: u32,
    channels: u16,
) where
    T: cpal::Sample + cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    if interleaved.is_empty() || sample_rate == 0 || channels == 0 {
        return;
    }
    let floats: Vec<f32> = interleaved
        .iter()
        .map(|&s| <f32 as cpal::FromSample<T>>::from_sample_(s))
        .collect();
    push_interleaved_f32(sink, source, &floats, sample_rate, channels);
}

/// Starts a non-blocking `cpal` input stream on `device` pushing 16 kHz mono
/// samples to `sink` tagged with `source`.
pub(crate) fn start_cpal_input_stream(
    device: &cpal::Device,
    sink: AudioSampleSink,
    source: AudioSource,
    label: &str,
) -> Result<cpal::Stream, BrowserError> {
    let supported = device
        .default_input_config()
        .map_err(|err| BrowserError::EngineError {
            detail: format!("failed to query {label} input config: {err}"),
        })?;

    let sample_rate = supported.sample_rate();
    let sample_format = supported.sample_format();
    let stream_config: cpal::StreamConfig = supported.into();
    let channels = stream_config.channels;

    let stream = match sample_format {
        cpal::SampleFormat::F32 => build_typed_cpal_stream::<f32>(
            device,
            &stream_config,
            sink,
            source,
            sample_rate,
            channels,
            label,
        )?,
        cpal::SampleFormat::I16 => build_typed_cpal_stream::<i16>(
            device,
            &stream_config,
            sink,
            source,
            sample_rate,
            channels,
            label,
        )?,
        cpal::SampleFormat::I32 => build_typed_cpal_stream::<i32>(
            device,
            &stream_config,
            sink,
            source,
            sample_rate,
            channels,
            label,
        )?,
        cpal::SampleFormat::U16 => build_typed_cpal_stream::<u16>(
            device,
            &stream_config,
            sink,
            source,
            sample_rate,
            channels,
            label,
        )?,
        cpal::SampleFormat::I8 => build_typed_cpal_stream::<i8>(
            device,
            &stream_config,
            sink,
            source,
            sample_rate,
            channels,
            label,
        )?,
        cpal::SampleFormat::U8 => build_typed_cpal_stream::<u8>(
            device,
            &stream_config,
            sink,
            source,
            sample_rate,
            channels,
            label,
        )?,
        other => {
            return Err(BrowserError::EngineError {
                detail: format!("unsupported {label} sample format: {other:?}"),
            });
        }
    };

    stream.play().map_err(|err| BrowserError::EngineError {
        detail: format!("failed to start {label} audio stream: {err}"),
    })?;

    Ok(stream)
}

fn build_typed_cpal_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    sink: AudioSampleSink,
    source: AudioSource,
    sample_rate: u32,
    channels: u16,
    label: &str,
) -> Result<cpal::Stream, BrowserError>
where
    T: cpal::Sample + cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    device
        .build_input_stream(
            *config,
            move |data: &[T], _info: &cpal::InputCallbackInfo| {
                push_cpal_samples(&sink, source, data, sample_rate, channels);
            },
            |_err| {},
            None,
        )
        .map_err(|err| BrowserError::EngineError {
            detail: format!("failed to build {label} input stream: {err}"),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpal::Sample;

    fn f32_slice_to_le_bytes(samples: &[f32]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(samples.len() * 4);
        for &s in samples {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn push_planar_f32_le_bytes_averages_channels_resamples_and_routes_by_source() {
        let sink = AudioSampleSink::new(16_000);
        let ch0 = f32_slice_to_le_bytes(&vec![0.6_f32; 480]);
        let ch1 = f32_slice_to_le_bytes(&vec![0.2_f32; 480]);

        push_planar_f32_le_bytes(&sink, AudioSource::System, &[&ch0, &ch1], 48_000);

        assert_eq!(sink.len(AudioSource::System), 160);
        assert_eq!(sink.len(AudioSource::Microphone), 0);

        let mut out = vec![0.0_f32; 160];
        let read = sink.pop_into(AudioSource::System, &mut out);
        assert_eq!(read, 160);
        assert!((out[0] - 0.4).abs() < 1e-4);
        assert!((out[159] - 0.4).abs() < 1e-4);
    }

    #[test]
    fn push_cpal_samples_converts_i16_and_routes_to_microphone() {
        let sink = AudioSampleSink::new(16_000);
        let half = i16::from_sample(0.5_f32);
        let stereo_48k = vec![half; 480 * 2];

        push_cpal_samples(&sink, AudioSource::Microphone, &stereo_48k, 48_000, 2);

        assert_eq!(sink.len(AudioSource::Microphone), 160);
        assert_eq!(sink.len(AudioSource::System), 0);

        let mut out = vec![0.0_f32; 160];
        let read = sink.pop_into(AudioSource::Microphone, &mut out);
        assert_eq!(read, 160);
        assert!((out[0] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn default_audio_capture_starts_idle_and_stop_is_idempotent() {
        let mut capture = default_audio_capture();
        assert!(capture.stop().is_ok());
        assert!(capture.stop().is_ok());
    }

    #[test]
    fn push_helpers_handle_empty_and_zero_rate_inputs_safely() {
        let sink = AudioSampleSink::new(16_000);
        push_interleaved_f32(&sink, AudioSource::System, &[], 48_000, 2);
        push_interleaved_f32(&sink, AudioSource::System, &[0.5; 16], 0, 2);
        push_interleaved_f32(&sink, AudioSource::System, &[0.5; 16], 48_000, 0);
        push_planar_f32_le_bytes(&sink, AudioSource::System, &[], 48_000);
        push_planar_f32_le_bytes(&sink, AudioSource::System, &[&[0; 16]], 0);
        push_cpal_samples::<i16>(&sink, AudioSource::Microphone, &[], 48_000, 1);

        assert_eq!(sink.len(AudioSource::System), 0);
        assert_eq!(sink.len(AudioSource::Microphone), 0);
    }
}
