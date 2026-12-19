//! Local `whisper.cpp` inference backend via `whisper-rs`.

use std::path::PathBuf;

use browser_domain::BrowserError;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::capture::{TranscribedChunk, TranscriberBackend};
use crate::{is_model_ready, MODEL_FILENAME};

/// [`TranscriberBackend`] backed by `whisper.cpp` (`ggml-large-v3-turbo-q5_0.bin`).
///
/// The model is loaded lazily on the worker thread via [`TranscriberBackend::prepare`]
/// so constructing this struct does not block the caller thread.
pub struct WhisperCppTranscriber {
    model_path: PathBuf,
    context: Option<WhisperContext>,
}

impl WhisperCppTranscriber {
    /// Creates a new [`WhisperCppTranscriber`] configured to load `model_path`.
    pub fn new(model_path: PathBuf) -> Self {
        Self {
            model_path,
            context: None,
        }
    }

    fn ensure_context(&mut self) -> Result<&WhisperContext, BrowserError> {
        if self.context.is_none() {
            if !is_model_ready(&self.model_path) {
                return Err(BrowserError::EngineError {
                    detail: format!(
                        "whisper model {MODEL_FILENAME} is missing or empty; run scripts/fetch-whisper-model.sh"
                    ),
                });
            }

            let path_str = self
                .model_path
                .to_str()
                .ok_or_else(|| BrowserError::EngineError {
                    detail: format!("whisper model {MODEL_FILENAME} path is not valid UTF-8"),
                })?;

            let mut params = WhisperContextParameters::new();
            params.use_gpu(cfg!(target_os = "macos"));

            let ctx = WhisperContext::new_with_params(path_str, params).map_err(|err| {
                BrowserError::EngineError {
                    detail: format!("failed to initialize whisper model {MODEL_FILENAME}: {err}"),
                }
            })?;
            self.context = Some(ctx);
        }

        self.context
            .as_ref()
            .ok_or_else(|| BrowserError::EngineError {
                detail: format!("whisper model {MODEL_FILENAME} context unavailable"),
            })
    }
}

impl TranscriberBackend for WhisperCppTranscriber {
    fn prepare(&mut self) -> Result<(), BrowserError> {
        self.ensure_context()?;
        Ok(())
    }

    fn transcribe(
        &mut self,
        samples_16k_mono: &[f32],
        language: Option<&str>,
    ) -> Result<Vec<TranscribedChunk>, BrowserError> {
        if samples_16k_mono.is_empty() {
            return Ok(Vec::new());
        }

        let ctx = self.ensure_context()?;
        let mut state = ctx
            .create_state()
            .map_err(|err| BrowserError::EngineError {
                detail: format!("failed to create whisper state: {err}"),
            })?;

        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_no_context(true);
        params.set_language(language);

        state
            .full(params, samples_16k_mono)
            .map_err(|err| BrowserError::EngineError {
                detail: format!("whisper inference failed: {err}"),
            })?;

        let mut chunks = Vec::new();
        for segment in state.as_iter() {
            let text = segment
                .to_str_lossy()
                .map_err(|err| BrowserError::EngineError {
                    detail: format!("failed to decode whisper segment: {err}"),
                })?;
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let start_ms = u64::try_from(segment.start_timestamp().max(0))
                .unwrap_or(0)
                .saturating_mul(10);
            let end_ms = u64::try_from(segment.end_timestamp().max(0))
                .unwrap_or(0)
                .saturating_mul(10);
            chunks.push(TranscribedChunk {
                start_ms,
                end_ms: end_ms.max(start_ms),
                text: trimmed.to_owned(),
            });
        }

        Ok(chunks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepare_rejects_empty_and_invalid_model_files_without_leaking_path() {
        let dir = std::env::temp_dir().join(format!(
            "whisper_invalid_model_secret_{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let empty_path = dir.join("empty.bin");
        std::fs::write(&empty_path, b"").unwrap();
        let mut empty_tx = WhisperCppTranscriber::new(empty_path);
        let empty_err = empty_tx.prepare().expect_err("empty file must fail");
        match empty_err {
            BrowserError::EngineError { detail } => {
                assert!(!detail.contains("whisper_invalid_model_secret_"));
            }
            other => panic!("expected EngineError, got {other:?}"),
        }

        let corrupt_path = dir.join(MODEL_FILENAME);
        std::fs::write(&corrupt_path, b"not-a-valid-ggml-model").unwrap();
        let mut corrupt_tx = WhisperCppTranscriber::new(corrupt_path);
        let corrupt_err = corrupt_tx.prepare().expect_err("corrupt file must fail");
        match corrupt_err {
            BrowserError::EngineError { detail } => {
                assert!(!detail.contains("whisper_invalid_model_secret_"));
            }
            other => panic!("expected EngineError, got {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
