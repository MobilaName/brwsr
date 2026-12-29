//! Model path resolution for the pinned TinyASR `en-es-it-pt` and Silero VAD models.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Pinned TinyASR model identifier.
pub const MODEL_NAME: &str = "en-es-it-pt";

/// Pinned TinyASR uncompressed model filename.
pub const MODEL_FILENAME: &str = "en-es-it-pt.tzf";

/// Pinned gzipped download URL for the `en-es-it-pt` TinyASR model.
pub const MODEL_URL: &str =
    "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/en-es-it-pt.tzf.gz";

/// Expected lowercase hex SHA-256 digest for the downloaded `en-es-it-pt.tzf.gz` archive.
pub const MODEL_SHA256: &str = "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20";

/// Pinned Silero VAD ONNX filename.
pub const VAD_FILENAME: &str = "silero_vad.onnx";

/// Pinned gzipped download URL for `silero_vad.onnx.gz`.
pub const VAD_URL: &str =
    "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/silero_vad.onnx.gz";

/// Expected lowercase hex SHA-256 digest for the downloaded `silero_vad.onnx.gz` archive.
pub const VAD_SHA256: &str = "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13";

/// Optional environment variable overriding the TinyASR `.tzf` model file path.
pub const MODEL_ENV_VAR: &str = "BRWSR_TINYASR_MODEL_PATH";

/// Optional environment variable overriding the Silero VAD `.onnx` file path.
pub const VAD_ENV_VAR: &str = "BRWSR_TINYASR_VAD_PATH";

/// Resolves the TinyASR model path from `BRWSR_TINYASR_MODEL_PATH` if set and
/// non-empty, otherwise `<app_data_dir>/models/en-es-it-pt.tzf`.
pub fn resolve_model_path(app_data_dir: &Path) -> PathBuf {
    let env_val = std::env::var_os(MODEL_ENV_VAR);
    resolve_model_path_with_env(app_data_dir, env_val.as_deref())
}

/// Deterministic helper for resolving the model path given an optional env override.
pub fn resolve_model_path_with_env(app_data_dir: &Path, env_override: Option<&OsStr>) -> PathBuf {
    if let Some(path) = non_empty_env_path(env_override) {
        return path;
    }
    app_data_dir.join("models").join(MODEL_FILENAME)
}

/// Resolves the Silero VAD path from `BRWSR_TINYASR_VAD_PATH` if set and
/// non-empty, otherwise as a sibling `silero_vad.onnx` next to `model_path`.
pub fn resolve_vad_path_for_model(model_path: &Path) -> PathBuf {
    let env_val = std::env::var_os(VAD_ENV_VAR);
    resolve_vad_path_for_model_with_env(model_path, env_val.as_deref())
}

/// Deterministic helper for resolving the Silero VAD path next to `model_path`.
pub fn resolve_vad_path_for_model_with_env(
    model_path: &Path,
    env_override: Option<&OsStr>,
) -> PathBuf {
    if let Some(path) = non_empty_env_path(env_override) {
        return path;
    }
    match model_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(VAD_FILENAME),
        _ => PathBuf::from(VAD_FILENAME),
    }
}

fn non_empty_env_path(env_override: Option<&OsStr>) -> Option<PathBuf> {
    let raw = env_override?;
    if raw.to_string_lossy().trim().is_empty() {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}

/// Returns `true` when `path` points to an existing, non-empty regular file.
pub fn is_model_ready(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && meta.len() > 0)
        .unwrap_or(false)
}

/// Returns `true` when both the TinyASR model and its paired Silero VAD model are ready.
pub fn are_models_ready(model_path: &Path) -> bool {
    is_model_ready(model_path) && is_model_ready(&resolve_vad_path_for_model(model_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_constants_match_pinned_tinyasr_en_es_it_pt_and_silero_vad() {
        assert_eq!(MODEL_NAME, "en-es-it-pt");
        assert_eq!(MODEL_FILENAME, "en-es-it-pt.tzf");
        assert_eq!(
            crate::MODEL_URL,
            "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/en-es-it-pt.tzf.gz"
        );
        assert_eq!(
            crate::MODEL_SHA256,
            "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20"
        );
        assert_eq!(VAD_FILENAME, "silero_vad.onnx");
        assert_eq!(
            VAD_URL,
            "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/silero_vad.onnx.gz"
        );
        assert_eq!(
            VAD_SHA256,
            "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13"
        );
    }

    #[test]
    fn resolve_model_path_uses_app_data_dir_when_env_unset_or_empty() {
        let app_data = Path::new("/tmp/brwsr-data");
        let expected = PathBuf::from("/tmp/brwsr-data/models/en-es-it-pt.tzf");

        assert_eq!(resolve_model_path_with_env(app_data, None), expected);
        assert_eq!(
            resolve_model_path_with_env(app_data, Some(OsStr::new(""))),
            expected
        );
        assert_eq!(
            resolve_model_path_with_env(app_data, Some(OsStr::new("   "))),
            expected
        );
    }

    #[test]
    fn resolve_vad_path_defaults_to_sibling_of_model_unless_overridden() {
        let model_path = Path::new("/custom/models/en-es-it-pt.tzf");
        assert_eq!(
            resolve_vad_path_for_model_with_env(model_path, None),
            PathBuf::from("/custom/models/silero_vad.onnx")
        );
        assert_eq!(
            resolve_vad_path_for_model_with_env(model_path, Some(OsStr::new("  "))),
            PathBuf::from("/custom/models/silero_vad.onnx")
        );
        assert_eq!(
            resolve_vad_path_for_model_with_env(model_path, Some(OsStr::new("/vad/custom.onnx"))),
            PathBuf::from("/vad/custom.onnx")
        );
    }

    #[test]
    fn resolve_model_path_prefers_non_empty_env_override() {
        let app_data = Path::new("/tmp/brwsr-data");
        let custom = Path::new("/custom/models/my-model.bin");

        assert_eq!(
            resolve_model_path_with_env(app_data, Some(custom.as_os_str())),
            custom
        );
    }

    #[test]
    fn is_model_ready_requires_existing_non_empty_file() {
        let dir = std::env::temp_dir().join(format!(
            "ai_browser_transcription_model_test_{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let missing = dir.join("missing.bin");
        assert!(!is_model_ready(&missing));
        assert!(!is_model_ready(&dir));

        let empty_file = dir.join("empty.bin");
        std::fs::write(&empty_file, b"").unwrap();
        assert!(!is_model_ready(&empty_file));

        let valid_file = dir.join(MODEL_FILENAME);
        std::fs::write(&valid_file, b"ggml").unwrap();
        assert!(is_model_ready(&valid_file));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
