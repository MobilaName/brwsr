//! Streaming HTTPS model downloader with incremental SHA-256 verification.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::model::{MODEL_SHA256, MODEL_URL, VAD_SHA256, VAD_URL};

/// Incremental download progress reported while streaming a model file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    /// Total bytes written to the temporary file so far.
    pub downloaded_bytes: u64,
    /// Total expected bytes from the HTTP `Content-Length` header, if known.
    pub total_bytes: Option<u64>,
}

/// Typed, path-free error returned when downloading or verifying a model fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    /// Network or HTTP client error before/during streaming.
    HttpRequest(String),
    /// Server responded with a non-success HTTP status code.
    HttpStatus {
        /// HTTP status code returned by the server.
        status: u16,
    },
    /// Local filesystem I/O error (without leaking local filesystem paths).
    Io {
        /// Short operation label (e.g., `"create_dir"`, `"create_temp"`, `"write"`, `"rename"`).
        operation: &'static str,
        /// Standard I/O error kind.
        kind: std::io::ErrorKind,
    },
    /// Downloaded file digest did not match the pinned SHA-256 checksum.
    ChecksumMismatch {
        /// Expected lowercase hex SHA-256 digest.
        expected: String,
        /// Actual lowercase hex SHA-256 digest.
        actual: String,
    },
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HttpRequest(msg) => write!(f, "model download request failed: {msg}"),
            Self::HttpStatus { status } => {
                write!(f, "model download failed with HTTP status {status}")
            }
            Self::Io { operation, kind } => {
                write!(f, "model download I/O error during {operation}: {kind}")
            }
            Self::ChecksumMismatch { expected, actual } => write!(
                f,
                "model checksum mismatch (expected {expected}, got {actual})"
            ),
        }
    }
}

impl std::error::Error for DownloadError {}

struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or_else(|| Path::new(""))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Downloads the pinned TinyASR model from [`MODEL_URL`] to `dest`, verifying
/// its SHA-256 digest against [`MODEL_SHA256`] and decompressing the `.tzf.gz`
/// archive before atomically installing it.
pub async fn download_model(
    dest: &Path,
    on_progress: impl FnMut(DownloadProgress),
) -> Result<(), DownloadError> {
    download_gzip_model_from_url(MODEL_URL, MODEL_SHA256, dest, on_progress).await
}

/// Downloads and verifies both the pinned TinyASR `.tzf.gz` model and the
/// paired Silero VAD `.onnx.gz` model, decompressing each atomically to
/// `model_dest` and `vad_dest`.
pub async fn download_tinyasr_models(
    model_dest: &Path,
    vad_dest: &Path,
    mut on_progress: impl FnMut(DownloadProgress),
) -> Result<(), DownloadError> {
    download_gzip_model_from_url(MODEL_URL, MODEL_SHA256, model_dest, &mut on_progress).await?;
    download_gzip_model_from_url(VAD_URL, VAD_SHA256, vad_dest, on_progress).await
}

/// Downloads a model from `url` to `dest`, streaming to a sibling `.tmp` file,
/// verifying the SHA-256 digest against `expected_sha256`, and atomically
/// renaming to `dest`. Any error or task cancellation removes the `.tmp` file.
pub async fn download_model_from_url(
    url: &str,
    expected_sha256: &str,
    dest: &Path,
    on_progress: impl FnMut(DownloadProgress),
) -> Result<(), DownloadError> {
    let mut guard = stream_verified_temp_file(url, expected_sha256, dest, on_progress).await?;
    tokio::fs::rename(guard.path(), dest)
        .await
        .map_err(|err| io_err("rename", &err))?;
    guard.disarm();
    Ok(())
}

/// Downloads a gzipped model archive from `url`, verifies the SHA-256 digest of
/// the compressed stream against `expected_sha256`, decompresses it to a
/// sibling temporary file, and atomically renames the uncompressed model to `dest`.
pub async fn download_gzip_model_from_url(
    url: &str,
    expected_sha256: &str,
    dest: &Path,
    on_progress: impl FnMut(DownloadProgress),
) -> Result<(), DownloadError> {
    let gz_guard = stream_verified_temp_file(url, expected_sha256, dest, on_progress).await?;
    let gz_path = gz_guard.path().to_path_buf();
    let out_tmp = temp_sibling_path(dest);
    let mut out_guard = TempFileGuard::new(out_tmp.clone());

    tokio::task::spawn_blocking(move || decompress_gzip_file(&gz_path, &out_tmp))
        .await
        .map_err(|_| DownloadError::Io {
            operation: "decompress",
            kind: std::io::ErrorKind::Other,
        })??;

    tokio::fs::rename(out_guard.path(), dest)
        .await
        .map_err(|err| io_err("rename", &err))?;
    out_guard.disarm();
    drop(gz_guard);
    Ok(())
}

fn decompress_gzip_file(gz_path: &Path, out_path: &Path) -> Result<(), DownloadError> {
    let src = std::fs::File::open(gz_path).map_err(|err| io_err("decompress", &err))?;
    let mut decoder = GzDecoder::new(std::io::BufReader::new(src));
    let mut dst = std::fs::File::create(out_path).map_err(|err| io_err("decompress", &err))?;
    std::io::copy(&mut decoder, &mut dst).map_err(|err| io_err("decompress", &err))?;
    use std::io::Write as _;
    dst.flush().map_err(|err| io_err("flush", &err))?;
    dst.sync_all().map_err(|err| io_err("sync", &err))?;
    Ok(())
}

async fn stream_verified_temp_file(
    url: &str,
    expected_sha256: &str,
    dest: &Path,
    mut on_progress: impl FnMut(DownloadProgress),
) -> Result<TempFileGuard, DownloadError> {
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|err| io_err("create_dir", &err))?;
        }
    }

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|err| DownloadError::HttpRequest(err.without_url().to_string()))?;

    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|err| DownloadError::HttpRequest(err.without_url().to_string()))?;

    let status = response.status();
    if !status.is_success() {
        return Err(DownloadError::HttpStatus {
            status: status.as_u16(),
        });
    }

    let total_bytes = response.content_length();
    let tmp_path = temp_sibling_path(dest);
    let guard = TempFileGuard::new(tmp_path.clone());

    let mut file = tokio::fs::File::create(&tmp_path)
        .await
        .map_err(|err| io_err("create_temp", &err))?;

    let mut hasher = Sha256::new();
    let mut downloaded_bytes: u64 = 0;

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| DownloadError::HttpRequest(err.without_url().to_string()))?
    {
        file.write_all(&chunk)
            .await
            .map_err(|err| io_err("write", &err))?;
        hasher.update(&chunk);
        downloaded_bytes = downloaded_bytes.saturating_add(chunk.len() as u64);
        on_progress(DownloadProgress {
            downloaded_bytes,
            total_bytes,
        });
    }

    file.flush().await.map_err(|err| io_err("flush", &err))?;
    file.sync_all().await.map_err(|err| io_err("sync", &err))?;
    drop(file);

    let actual_sha256 = encode_hex(&hasher.finalize());
    if !actual_sha256.eq_ignore_ascii_case(expected_sha256) {
        return Err(DownloadError::ChecksumMismatch {
            expected: expected_sha256.to_ascii_lowercase(),
            actual: actual_sha256,
        });
    }

    Ok(guard)
}

fn temp_sibling_path(dest: &Path) -> PathBuf {
    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = dest
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("model.bin");
    dest.with_file_name(format!("{file_name}.tmp.{}.{seq}", std::process::id()))
}

fn io_err(operation: &'static str, err: &std::io::Error) -> DownloadError {
    DownloadError::Io {
        operation,
        kind: err.kind(),
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}
