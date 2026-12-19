//! Model path resolution for the pinned `ggml-large-v3-turbo-q5_0` model.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Pinned Whisper model identifier.
pub const MODEL_NAME: &str = "ggml-large-v3-turbo-q5_0";

/// Pinned Whisper GGML model filename.
pub const MODEL_FILENAME: &str = "ggml-large-v3-turbo-q5_0.bin";

/// Pinned download URL for the `ggml-large-v3-turbo-q5_0` model.
pub const MODEL_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin";

/// Expected lowercase hex SHA-256 digest for `ggml-large-v3-turbo-q5_0.bin`.
pub const MODEL_SHA256: &str = "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2";

/// Optional environment variable overriding the model file path.
pub const MODEL_ENV_VAR: &str = "AGENT_BROWSER_WHISPER_MODEL_PATH";

/// Resolves the model path from `AGENT_BROWSER_WHISPER_MODEL_PATH` if set and
/// non-empty, otherwise `<app_data_dir>/models/ggml-large-v3-turbo-q5_0.bin`.
pub fn resolve_model_path(app_data_dir: &Path) -> PathBuf {
    let env_val = std::env::var_os(MODEL_ENV_VAR);
    resolve_model_path_with_env(app_data_dir, env_val.as_deref())
}

/// Deterministic helper for resolving the model path given an optional env override.
pub fn resolve_model_path_with_env(app_data_dir: &Path, env_override: Option<&OsStr>) -> PathBuf {
    if let Some(raw) = env_override {
        let s = raw.to_string_lossy();
        if !s.trim().is_empty() {
            return PathBuf::from(raw);
        }
    }
    app_data_dir.join("models").join(MODEL_FILENAME)
}

/// Returns `true` when `path` points to an existing, non-empty regular file.
pub fn is_model_ready(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && meta.len() > 0)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_constants_match_pinned_large_v3_turbo_q5_0() {
        assert_eq!(MODEL_NAME, "ggml-large-v3-turbo-q5_0");
        assert_eq!(MODEL_FILENAME, "ggml-large-v3-turbo-q5_0.bin");
        assert_eq!(
            crate::MODEL_URL,
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin"
        );
        assert_eq!(
            crate::MODEL_SHA256,
            "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2"
        );
    }

    #[test]
    fn resolve_model_path_uses_app_data_dir_when_env_unset_or_empty() {
        let app_data = Path::new("/tmp/agent-browser-data");
        let expected = PathBuf::from("/tmp/agent-browser-data/models/ggml-large-v3-turbo-q5_0.bin");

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
    fn resolve_model_path_prefers_non_empty_env_override() {
        let app_data = Path::new("/tmp/agent-browser-data");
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
