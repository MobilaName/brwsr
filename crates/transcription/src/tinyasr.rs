//! Local TinyASR inference backend (`en-es-it-pt.tzf` + `silero_vad.onnx`).

use std::path::PathBuf;

use browser_domain::BrowserError;

use crate::capture::{TranscribedChunk, TranscriberBackend};
use crate::{is_model_ready, resolve_vad_path_for_model, MODEL_FILENAME, VAD_FILENAME};

const MAX_INFERENCE_THREADS: usize = 4;

/// [`TranscriberBackend`] backed by `tinyasr` (`en-es-it-pt.tzf` + `silero_vad.onnx`).
///
/// The models are loaded lazily on the worker thread via [`TranscriberBackend::prepare`]
/// so constructing this struct does not block the caller thread.
pub struct TinyAsrTranscriber {
    model_path: PathBuf,
    vad_path: PathBuf,
    models: Option<tinyasr::Models>,
}

impl TinyAsrTranscriber {
    /// Creates a new [`TinyAsrTranscriber`] resolving the paired Silero VAD
    /// model via [`resolve_vad_path_for_model`].
    pub fn new(model_path: PathBuf) -> Self {
        let vad_path = resolve_vad_path_for_model(&model_path);
        Self::with_paths(model_path, vad_path)
    }

    /// Creates a new [`TinyAsrTranscriber`] with explicit ASR `.tzf` and Silero
    /// VAD `.onnx` paths.
    pub fn with_paths(model_path: PathBuf, vad_path: PathBuf) -> Self {
        Self {
            model_path,
            vad_path,
            models: None,
        }
    }

    fn ensure_models(&mut self) -> Result<&tinyasr::Models, BrowserError> {
        if self.models.is_none() {
            if !is_model_ready(&self.model_path) {
                return Err(BrowserError::EngineError {
                    detail: format!(
                        "tinyasr model {MODEL_FILENAME} is missing or empty; run scripts/fetch-tinyasr-model.sh"
                    ),
                });
            }
            if !is_model_ready(&self.vad_path) {
                return Err(BrowserError::EngineError {
                    detail: format!(
                        "tinyasr VAD model {VAD_FILENAME} is missing or empty; run scripts/fetch-tinyasr-model.sh"
                    ),
                });
            }

            let asr_bytes =
                std::fs::read(&self.model_path).map_err(|err| BrowserError::EngineError {
                    detail: format!(
                        "failed to read tinyasr model {MODEL_FILENAME}: {}",
                        err.kind()
                    ),
                })?;
            let vad_bytes =
                std::fs::read(&self.vad_path).map_err(|err| BrowserError::EngineError {
                    detail: format!(
                        "failed to read tinyasr VAD model {VAD_FILENAME}: {}",
                        err.kind()
                    ),
                })?;

            let mut models = tinyasr::Models::load(tinyasr::Files {
                asr: &asr_bytes,
                vad: &vad_bytes,
            })
            .map_err(|err| BrowserError::EngineError {
                detail: format!("failed to initialize tinyasr model {MODEL_FILENAME}: {err}"),
            })?;

            let threads = std::thread::available_parallelism()
                .map(|count| count.get().min(MAX_INFERENCE_THREADS))
                .unwrap_or(1);
            models.set_threads(threads);

            self.models = Some(models);
        }

        self.models
            .as_ref()
            .ok_or_else(|| BrowserError::EngineError {
                detail: format!("tinyasr model {MODEL_FILENAME} unavailable"),
            })
    }
}

impl TranscriberBackend for TinyAsrTranscriber {
    fn prepare(&mut self) -> Result<(), BrowserError> {
        self.ensure_models()?;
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

        let models = self.ensure_models()?;
        let langs: Vec<&str> = language
            .map(str::trim)
            .filter(|lang| !lang.is_empty())
            .into_iter()
            .collect();

        let tx =
            tinyasr::Transcription::new(models, samples_16k_mono, &langs, tinyasr::DEFAULT_BEAM);

        let mut chunks = Vec::new();
        for piece in tx {
            if let Some(chunk) = piece_to_chunk(&piece) {
                chunks.push(chunk);
            }
        }

        Ok(chunks)
    }
}

fn piece_to_chunk(words: &[tinyasr::Word]) -> Option<TranscribedChunk> {
    let mut text = String::new();
    for word in words {
        if !text.is_empty() && !word.join {
            text.push(' ');
        }
        text.push_str(&word.text);
    }

    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }

    let start_ms = secs_to_ms(words.first().map(|w| w.start).unwrap_or(0.0));
    let end_ms = secs_to_ms(words.last().map(|w| w.end).unwrap_or(0.0)).max(start_ms);

    Some(TranscribedChunk {
        start_ms,
        end_ms,
        text: trimmed.to_owned(),
    })
}

fn secs_to_ms(secs: f32) -> u64 {
    if !secs.is_finite() || secs <= 0.0 {
        return 0;
    }
    (f64::from(secs) * 1000.0).round() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send<T: Send>() {}

    #[test]
    fn tinyasr_transcriber_is_send() {
        assert_send::<TinyAsrTranscriber>();
    }

    #[test]
    fn piece_to_chunk_formats_words_respecting_join_and_timestamps() {
        let words = vec![
            tinyasr::Word {
                text: "Hello".to_owned(),
                start: 0.25,
                end: 0.60,
                join: false,
            },
            tinyasr::Word {
                text: ",".to_owned(),
                start: 0.60,
                end: 0.65,
                join: true,
            },
            tinyasr::Word {
                text: "world!".to_owned(),
                start: 0.70,
                end: 1.25,
                join: false,
            },
        ];

        let chunk = piece_to_chunk(&words).expect("non-empty piece should produce chunk");
        assert_eq!(chunk.start_ms, 250);
        assert_eq!(chunk.end_ms, 1250);
        assert_eq!(chunk.text, "Hello, world!");
    }

    #[test]
    fn transcribe_empty_slice_returns_empty_without_loading_models() {
        let mut tx = TinyAsrTranscriber::with_paths(
            PathBuf::from("/nonexistent/model.tzf"),
            PathBuf::from("/nonexistent/silero_vad.onnx"),
        );
        let chunks = tx.transcribe(&[], None).expect("empty slice is a no-op");
        assert!(chunks.is_empty());
    }

    #[test]
    fn prepare_rejects_empty_and_invalid_model_files_without_leaking_path() {
        let dir = std::env::temp_dir().join(format!(
            "tinyasr_invalid_model_secret_{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let empty_path = dir.join("empty.tzf");
        let vad_path = dir.join(VAD_FILENAME);
        std::fs::write(&empty_path, b"").unwrap();
        std::fs::write(&vad_path, b"not-a-valid-onnx").unwrap();

        let mut empty_tx = TinyAsrTranscriber::with_paths(empty_path, vad_path.clone());
        let empty_err = empty_tx.prepare().expect_err("empty file must fail");
        match empty_err {
            BrowserError::EngineError { detail } => {
                assert!(!detail.contains("tinyasr_invalid_model_secret_"));
            }
            other => panic!("expected EngineError, got {other:?}"),
        }

        let corrupt_path = dir.join(MODEL_FILENAME);
        std::fs::write(&corrupt_path, b"not-a-valid-tzf-model").unwrap();
        let mut corrupt_tx = TinyAsrTranscriber::with_paths(corrupt_path, vad_path);
        let corrupt_err = corrupt_tx.prepare().expect_err("corrupt file must fail");
        match corrupt_err {
            BrowserError::EngineError { detail } => {
                assert!(!detail.contains("tinyasr_invalid_model_secret_"));
            }
            other => panic!("expected EngineError, got {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
