//! Audio channel downmixing, 16 kHz resampling, and RMS energy silence gating.

use crate::TRANSCRIPTION_SAMPLE_RATE;

/// Default RMS energy threshold below which a chunk is treated as silence.
pub const DEFAULT_RMS_THRESHOLD: f32 = 0.01;

/// Downmixes interleaved multi-channel PCM samples to mono by averaging channels.
pub fn downmix_to_mono(interleaved: &[f32], channels: u16) -> Vec<f32> {
    let ch = usize::from(channels);
    if ch == 0 || interleaved.is_empty() {
        return Vec::new();
    }
    if ch == 1 {
        return interleaved.to_vec();
    }

    let inv_ch = 1.0 / (ch as f32);
    interleaved
        .chunks_exact(ch)
        .map(|frame| frame.iter().copied().sum::<f32>() * inv_ch)
        .collect()
}

/// Resamples interleaved PCM audio at `input_sample_rate` and `channels` to 16 kHz mono `f32`.
pub fn resample_to_16k(interleaved: &[f32], input_sample_rate: u32, channels: u16) -> Vec<f32> {
    if input_sample_rate == 0 {
        return Vec::new();
    }
    let mono = downmix_to_mono(interleaved, channels);
    if mono.is_empty() || input_sample_rate == TRANSCRIPTION_SAMPLE_RATE {
        return mono;
    }

    let out_len = ((mono.len() as u64).saturating_mul(u64::from(TRANSCRIPTION_SAMPLE_RATE))
        / u64::from(input_sample_rate)) as usize;
    if out_len == 0 {
        return Vec::new();
    }

    let step = f64::from(input_sample_rate) / f64::from(TRANSCRIPTION_SAMPLE_RATE);
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = (i as f64) * step;
        let idx = src_pos.floor() as usize;
        let frac = (src_pos - (idx as f64)) as f32;
        let s0 = mono.get(idx).copied().unwrap_or(0.0);
        let s1 = mono.get(idx + 1).copied().unwrap_or(s0);
        out.push(s0 + (s1 - s0) * frac);
    }
    out
}

/// Computes the root-mean-square (RMS) energy of `samples`.
pub fn rms_energy(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples.iter().map(|&s| s * s).sum();
    (sum_sq / (samples.len() as f32)).sqrt()
}

/// Returns `true` if `samples` has RMS energy at or above `threshold`.
pub fn is_speech_rms(samples: &[f32], threshold: f32) -> bool {
    !samples.is_empty() && rms_energy(samples) >= threshold
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downmix_stereo_averages_left_and_right_channels() {
        let stereo = [1.0_f32, -1.0, 0.5, 0.25, 0.0, 0.8];
        let mono = downmix_to_mono(&stereo, 2);
        assert_eq!(mono, vec![0.0, 0.375, 0.4]);
    }

    #[test]
    fn resample_48khz_stereo_to_16khz_mono_reduces_sample_count_by_three() {
        // 480 stereo frames (960 floats) at 48 kHz = 10 ms -> 160 mono samples at 16 kHz
        let mut stereo_48k = Vec::with_capacity(480 * 2);
        for i in 0..480 {
            let v = (i as f32) / 480.0;
            stereo_48k.push(v);
            stereo_48k.push(v);
        }

        let resampled = resample_to_16k(&stereo_48k, 48_000, 2);
        assert_eq!(resampled.len(), 160);
        assert!((resampled[0] - 0.0).abs() < 1e-5);
        assert!((resampled[80] - (240.0 / 480.0)).abs() < 1e-3);
    }

    #[test]
    fn resample_44100hz_mono_to_16khz_mono_produces_expected_length() {
        // 1 second at 44.1 kHz -> 16,000 samples at 16 kHz
        let mono_44k = vec![0.25_f32; 44_100];
        let resampled = resample_to_16k(&mono_44k, 44_100, 1);
        assert_eq!(resampled.len(), 16_000);
        assert!((resampled[0] - 0.25).abs() < 1e-5);
        assert!((resampled[15_999] - 0.25).abs() < 1e-5);
    }

    #[test]
    fn rms_gate_rejects_silence_and_accepts_speech_level_signal() {
        let silence = vec![0.0_f32; 160];
        assert_eq!(rms_energy(&silence), 0.0);
        assert!(!is_speech_rms(&silence, DEFAULT_RMS_THRESHOLD));

        let quiet_noise = vec![0.002_f32; 160];
        assert!(!is_speech_rms(&quiet_noise, DEFAULT_RMS_THRESHOLD));

        let speech = vec![0.1_f32; 160];
        assert!((rms_energy(&speech) - 0.1).abs() < 1e-5);
        assert!(is_speech_rms(&speech, DEFAULT_RMS_THRESHOLD));
        assert!(!is_speech_rms(&[], 0.0));
        assert_eq!(rms_energy(&[]), 0.0);
    }

    #[test]
    fn resample_handles_passthrough_and_degenerate_inputs() {
        assert!(downmix_to_mono(&[1.0, 2.0], 0).is_empty());
        assert!(downmix_to_mono(&[], 2).is_empty());
        assert!(resample_to_16k(&[1.0, 2.0], 0, 1).is_empty());
        assert_eq!(
            resample_to_16k(&[0.2, -0.4], TRANSCRIPTION_SAMPLE_RATE, 1),
            vec![0.2, -0.4]
        );
    }
}
