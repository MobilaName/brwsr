//! Offline integration tests for `transcription::download_model_from_url`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use transcription::{
    download_gzip_model_from_url, download_model_from_url, is_model_ready, DownloadError,
    DownloadProgress,
};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "ai_browser_{prefix}_{}_{}",
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

async fn spawn_mock_server(
    status_line: &str,
    body_chunks: Vec<Vec<u8>>,
    content_length: Option<usize>,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let status_line = status_line.to_string();

    tokio::spawn(async move {
        if let Ok((mut socket, _)) = listener.accept().await {
            let mut req_buf = [0u8; 2048];
            let _ = socket.read(&mut req_buf).await;

            let mut header = format!("HTTP/1.1 {status_line}\r\nConnection: close\r\n");
            if let Some(len) = content_length {
                header.push_str(&format!("Content-Length: {len}\r\n"));
            }
            header.push_str("\r\n");
            let _ = socket.write_all(header.as_bytes()).await;

            for chunk in body_chunks {
                let _ = socket.write_all(&chunk).await;
                let _ = socket.flush().await;
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            let _ = socket.shutdown().await;
        }
    });

    format!("http://{addr}/model.bin")
}

#[tokio::test]
async fn downloads_verifies_sha256_reports_progress_and_atomically_installs() {
    let dir = TempDirGuard::new("download_ok");
    let dest = dir.path().join("nested").join("models").join("model.bin");

    let chunk1 = b"hello ".to_vec();
    let chunk2 = b"whisper model!".to_vec();
    let mut full = Vec::new();
    full.extend_from_slice(&chunk1);
    full.extend_from_slice(&chunk2);
    let expected_sha = sha256_hex(&full);

    let url = spawn_mock_server("200 OK", vec![chunk1, chunk2], Some(full.len())).await;

    let mut progress_events: Vec<DownloadProgress> = Vec::new();
    download_model_from_url(&url, &expected_sha, &dest, |progress| {
        progress_events.push(progress);
    })
    .await
    .unwrap();

    assert!(is_model_ready(&dest));
    assert_eq!(std::fs::read(&dest).unwrap(), full);
    assert!(!progress_events.is_empty());
    let last = progress_events.last().unwrap();
    assert_eq!(last.downloaded_bytes, full.len() as u64);
    assert_eq!(last.total_bytes, Some(full.len() as u64));

    // No leftover .tmp files in the destination directory.
    let entries: Vec<_> = std::fs::read_dir(dest.parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["model.bin"]);
}

#[tokio::test]
async fn rejects_checksum_mismatch_and_cleans_up_temp_file() {
    let dir = TempDirGuard::new("download_bad_sha");
    let dest = dir.path().join("model.bin");

    let payload = b"corrupted payload".to_vec();
    let actual_sha = sha256_hex(&payload);
    let expected_sha = "0".repeat(64);
    let url = spawn_mock_server("200 OK", vec![payload.clone()], Some(payload.len())).await;

    let err = download_model_from_url(&url, &expected_sha, &dest, |_| {})
        .await
        .unwrap_err();

    assert_eq!(
        err,
        DownloadError::ChecksumMismatch {
            expected: expected_sha,
            actual: actual_sha,
        }
    );
    assert!(!dest.exists());

    let entries: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert!(entries.is_empty(), "expected no leftover temp files");
}

#[tokio::test]
async fn rejects_http_error_status_and_leaves_no_temp_file() {
    for (status_line, expected_code) in [("404 Not Found", 404), ("500 Internal Server Error", 500)]
    {
        let dir = TempDirGuard::new("download_http_err");
        let dest = dir.path().join("model.bin");
        let url = spawn_mock_server(status_line, vec![b"error".to_vec()], Some(5)).await;

        let err = download_model_from_url(&url, &"a".repeat(64), &dest, |_| {})
            .await
            .unwrap_err();

        assert_eq!(
            err,
            DownloadError::HttpStatus {
                status: expected_code
            }
        );
        assert!(!dest.exists());

        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(entries.is_empty(), "expected no leftover temp files");
    }
}

#[tokio::test]
async fn reports_none_total_bytes_when_content_length_absent() {
    let dir = TempDirGuard::new("download_no_len");
    let dest = dir.path().join("model.bin");

    let payload = b"streamed-without-content-length".to_vec();
    let expected_sha = sha256_hex(&payload);
    let url = spawn_mock_server("200 OK", vec![payload.clone()], None).await;

    let mut events = Vec::new();
    download_model_from_url(&url, &expected_sha, &dest, |progress| {
        events.push(progress);
    })
    .await
    .unwrap();

    assert_eq!(
        events.last().copied(),
        Some(DownloadProgress {
            downloaded_bytes: payload.len() as u64,
            total_bytes: None,
        })
    );
}

#[tokio::test]
async fn aborting_in_flight_download_cleans_up_temp_file() {
    let dir = TempDirGuard::new("download_abort");
    let dest = dir.path().join("model.bin");

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (first_chunk_tx, mut first_chunk_rx) = tokio::sync::mpsc::channel::<()>(1);

    let server = tokio::spawn(async move {
        if let Ok((mut socket, _)) = listener.accept().await {
            let mut req_buf = [0u8; 2048];
            let _ = socket.read(&mut req_buf).await;
            let header = "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\npartial";
            let _ = socket.write_all(header.as_bytes()).await;
            let _ = socket.flush().await;
            // Hold socket open until cancelled.
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        }
    });

    let url = format!("http://{addr}/model.bin");
    let dest_clone = dest.clone();
    let sha = "b".repeat(64);
    let handle = tokio::spawn(async move {
        download_model_from_url(&url, &sha, &dest_clone, move |_| {
            let _ = first_chunk_tx.try_send(());
        })
        .await
    });

    first_chunk_rx.recv().await.unwrap();
    handle.abort();
    let _ = handle.await;
    server.abort();

    assert!(!dest.exists());
    let entries: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert!(
        entries.is_empty(),
        "expected no leftover temp files after abort, found: {entries:?}"
    );
}

#[test]
fn download_error_display_is_human_readable_and_path_free() {
    let http_err = DownloadError::HttpStatus { status: 404 };
    assert_eq!(
        http_err.to_string(),
        "model download failed with HTTP status 404"
    );

    let req_err = DownloadError::HttpRequest("connection refused".to_string());
    assert_eq!(
        req_err.to_string(),
        "model download request failed: connection refused"
    );

    let io_err = DownloadError::Io {
        operation: "write",
        kind: std::io::ErrorKind::PermissionDenied,
    };
    assert!(io_err.to_string().contains("write"));

    let csum_err = DownloadError::ChecksumMismatch {
        expected: "aaa".to_string(),
        actual: "bbb".to_string(),
    };
    assert!(csum_err.to_string().contains("aaa"));
    assert!(csum_err.to_string().contains("bbb"));
}

#[tokio::test]
async fn concurrent_downloads_do_not_collide_on_temp_file() {
    let dir = TempDirGuard::new("download_concurrent");
    let dest = dir.path().join("model.bin");

    let payload_a = vec![0x41u8; 64 * 1024];
    let payload_b = vec![0x42u8; 64 * 1024];
    let sha_a = sha256_hex(&payload_a);
    let sha_b = sha256_hex(&payload_b);

    let url_a = spawn_mock_server(
        "200 OK",
        payload_a.chunks(4096).map(|c| c.to_vec()).collect(),
        Some(payload_a.len()),
    )
    .await;
    let url_b = spawn_mock_server(
        "200 OK",
        payload_b.chunks(4096).map(|c| c.to_vec()).collect(),
        Some(payload_b.len()),
    )
    .await;

    let dest_a = dest.clone();
    let dest_b = dest.clone();
    let (res_a, res_b) = tokio::join!(
        download_model_from_url(&url_a, &sha_a, &dest_a, |_| {}),
        download_model_from_url(&url_b, &sha_b, &dest_b, |_| {}),
    );

    assert!(res_a.is_ok(), "download A failed: {res_a:?}");
    assert!(res_b.is_ok(), "download B failed: {res_b:?}");
    assert!(is_model_ready(&dest));
}

#[tokio::test]
async fn downloads_verifies_sha256_and_decompresses_gzip_model() {
    use flate2::{write::GzEncoder, Compression};
    use std::io::Write as _;

    let dir = TempDirGuard::new("download_gzip_ok");
    let dest = dir.path().join("models").join("en-es-it-pt.tzf");

    let raw_payload = b"tinyasr-uncompressed-model-bytes-repeated-for-gzip".repeat(64);
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&raw_payload).unwrap();
    let gz_payload = encoder.finish().unwrap();
    let expected_sha = sha256_hex(&gz_payload);

    let url = spawn_mock_server(
        "200 OK",
        gz_payload.chunks(256).map(|c| c.to_vec()).collect(),
        Some(gz_payload.len()),
    )
    .await;

    let mut progress_events = Vec::new();
    download_gzip_model_from_url(&url, &expected_sha, &dest, |progress| {
        progress_events.push(progress);
    })
    .await
    .unwrap();

    assert!(is_model_ready(&dest));
    assert_eq!(std::fs::read(&dest).unwrap(), raw_payload);
    let last = progress_events.last().unwrap();
    assert_eq!(last.downloaded_bytes, gz_payload.len() as u64);
    assert_eq!(last.total_bytes, Some(gz_payload.len() as u64));

    let entries: Vec<_> = std::fs::read_dir(dest.parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["en-es-it-pt.tzf"]);
}

#[tokio::test]
async fn rejects_corrupt_gzip_stream_and_cleans_up_temp_files() {
    let dir = TempDirGuard::new("download_gzip_corrupt");
    let dest = dir.path().join("en-es-it-pt.tzf");

    let bogus_gz = b"not-valid-gzip-stream".to_vec();
    let expected_sha = sha256_hex(&bogus_gz);
    let url = spawn_mock_server("200 OK", vec![bogus_gz.clone()], Some(bogus_gz.len())).await;

    let err = download_gzip_model_from_url(&url, &expected_sha, &dest, |_| {})
        .await
        .unwrap_err();

    assert!(matches!(
        err,
        DownloadError::Io {
            operation: "decompress",
            ..
        }
    ));
    assert!(!dest.exists());

    let entries: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert!(entries.is_empty(), "expected no leftover temp files");
}
