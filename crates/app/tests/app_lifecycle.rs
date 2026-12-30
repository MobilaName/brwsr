//! Integration tests for application lifecycle, settings, and MCP auto-start (T28).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::net::TcpListener;
use std::time::{Duration, Instant};

use app::lifecycle::{AppConfig, AppRuntime, WhisperDownloadCoordinator, DEFAULT_DB_FILENAME};
use app::shell::{McpStatus, WhisperModelStatus};
use browser_engine::MockEngine;
use mcp_server::{ConnectionManifest, DEFAULT_MANIFEST_FILENAME};
use persistence::{Db, Settings};
use tempfile::tempdir;

fn use_ephemeral_port(dir: &std::path::Path) {
    let db = Db::open(dir.join(DEFAULT_DB_FILENAME)).unwrap();
    let mut settings = db.settings().get().unwrap();
    settings.mcp_port = None;
    db.settings().save(&settings).unwrap();
}

#[tokio::test]
async fn headless_boot_publishes_manifest_and_clean_shutdown_removes_it() {
    let dir = tempdir().unwrap();
    let config = AppConfig::new(dir.path());

    let runtime = AppRuntime::boot_headless(config, MockEngine::default)
        .await
        .expect("headless boot should succeed");

    let endpoint = match runtime.mcp_status() {
        McpStatus::Ready { endpoint } => endpoint.clone(),
        other => panic!("expected McpStatus::Ready, got {other:?}"),
    };
    assert_eq!(endpoint, "http://127.0.0.1:51214/mcp");

    let manifest_path = dir.path().join(DEFAULT_MANIFEST_FILENAME);
    assert!(manifest_path.exists(), "manifest must exist after boot");

    let manifest_raw = fs::read_to_string(&manifest_path).unwrap();
    let manifest: ConnectionManifest = serde_json::from_str(&manifest_raw).unwrap();
    assert_eq!(manifest.endpoint, endpoint);
    assert!(manifest.token_file.is_none());

    runtime
        .shutdown()
        .await
        .expect("clean shutdown should succeed");
    assert!(
        !manifest_path.exists(),
        "manifest must be removed on clean shutdown"
    );
}

#[tokio::test]
async fn mcp_disabled_in_settings_boots_stopped_without_manifest() {
    let dir = tempdir().unwrap();
    let db = Db::open(dir.path().join(DEFAULT_DB_FILENAME)).unwrap();
    db.settings()
        .save(&Settings {
            mcp_enabled: false,
            ..Settings::default()
        })
        .unwrap();
    drop(db);

    let runtime = AppRuntime::boot_headless(AppConfig::new(dir.path()), MockEngine::default)
        .await
        .expect("boot with mcp disabled should succeed");

    assert_eq!(runtime.mcp_status(), &McpStatus::Stopped);
    assert!(!dir.path().join(DEFAULT_MANIFEST_FILENAME).exists());

    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn settings_update_toggles_mcp_changes_port_and_persists_profile_location() {
    let dir = tempdir().unwrap();
    use_ephemeral_port(dir.path());
    let custom_profiles = dir.path().join("custom-profiles");

    let mut runtime = AppRuntime::boot_headless(AppConfig::new(dir.path()), MockEngine::default)
        .await
        .unwrap();
    let manifest_path = dir.path().join(DEFAULT_MANIFEST_FILENAME);
    assert!(manifest_path.exists());

    // Disable MCP via settings update.
    let mut updated = runtime.settings().clone();
    updated.mcp_enabled = false;
    updated.profile_root = Some(custom_profiles.clone());
    runtime.update_settings(updated).await.unwrap();

    assert_eq!(runtime.mcp_status(), &McpStatus::Stopped);
    assert!(!manifest_path.exists());

    // Reserve a free loopback port, then re-enable MCP on that fixed port.
    let free_port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let mut re_enabled = runtime.settings().clone();
    re_enabled.mcp_enabled = true;
    re_enabled.mcp_port = Some(free_port);
    runtime.update_settings(re_enabled).await.unwrap();

    let expected_endpoint = format!("http://127.0.0.1:{free_port}/mcp");
    assert_eq!(
        runtime.mcp_status(),
        &McpStatus::Ready {
            endpoint: expected_endpoint.clone(),
        }
    );
    assert!(manifest_path.exists());
    let manifest: ConnectionManifest =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest.endpoint, expected_endpoint);

    runtime.shutdown().await.unwrap();
    assert!(!manifest_path.exists());

    // Re-open DB and confirm settings persisted.
    let db = Db::open(dir.path().join(DEFAULT_DB_FILENAME)).unwrap();
    let persisted = db.settings().get().unwrap();
    assert!(persisted.mcp_enabled);
    assert_eq!(persisted.mcp_port, Some(free_port));
    assert_eq!(persisted.profile_root, Some(custom_profiles));
}

#[tokio::test]
async fn reset_auth_rotates_token_and_invalidates_old_token_over_http() {
    let dir = tempdir().unwrap();
    use_ephemeral_port(dir.path());
    let mut runtime = AppRuntime::boot_headless(AppConfig::new(dir.path()), MockEngine::default)
        .await
        .unwrap();

    let endpoint = match runtime.mcp_status() {
        McpStatus::Ready { endpoint } => endpoint.clone(),
        other => panic!("expected Ready, got {other:?}"),
    };

    let client = reqwest::Client::new();
    let init_body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "test-client", "version": "0.1.0" }
        }
    });

    // Unauthenticated access works by default.
    let resp = client
        .post(&endpoint)
        .header("Origin", "http://127.0.0.1")
        .header("Accept", "application/json, text/event-stream")
        .json(&init_body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);

    // Explicit reset_auth enables and rotates a bearer token.
    runtime.reset_auth().unwrap();
    let old_token = fs::read_to_string(runtime.token_file_path())
        .unwrap()
        .trim()
        .to_owned();

    runtime.reset_auth().unwrap();
    let new_token = fs::read_to_string(runtime.token_file_path())
        .unwrap()
        .trim()
        .to_owned();
    assert_ne!(new_token, old_token);

    let old_resp = client
        .post(&endpoint)
        .header("Authorization", format!("Bearer {old_token}"))
        .header("Origin", "http://127.0.0.1")
        .header("Accept", "application/json, text/event-stream")
        .json(&init_body)
        .send()
        .await
        .unwrap();
    assert_eq!(old_resp.status(), reqwest::StatusCode::UNAUTHORIZED);

    let new_resp = client
        .post(&endpoint)
        .header("Authorization", format!("Bearer {new_token}"))
        .header("Origin", "http://127.0.0.1")
        .header("Accept", "application/json, text/event-stream")
        .json(&init_body)
        .send()
        .await
        .unwrap();
    assert_eq!(new_resp.status(), reqwest::StatusCode::OK);

    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutdown_is_bounded_and_removes_manifest_with_active_http_connection() {
    let dir = tempdir().unwrap();
    use_ephemeral_port(dir.path());
    let mut config = AppConfig::new(dir.path());
    config.shutdown_timeout = Duration::from_millis(120);

    let runtime = AppRuntime::boot_headless(config, MockEngine::default)
        .await
        .unwrap();
    let endpoint = match runtime.mcp_status() {
        McpStatus::Ready { endpoint } => endpoint.clone(),
        other => panic!("expected Ready, got {other:?}"),
    };
    let manifest_path = dir.path().join(DEFAULT_MANIFEST_FILENAME);
    assert!(manifest_path.exists());

    // Open a raw TCP connection to the MCP listener and hold it open without sending a complete request.
    let addr = endpoint
        .trim_start_matches("http://")
        .trim_end_matches("/mcp");
    let _held_conn = std::net::TcpStream::connect(addr).unwrap();

    let start = Instant::now();
    runtime.shutdown().await.unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "shutdown must complete within bounded timeout, took {:?}",
        start.elapsed()
    );
    assert!(!manifest_path.exists());
}

#[tokio::test]
async fn update_settings_failure_on_occupied_port_preserves_previous_state() {
    let dir = tempdir().unwrap();
    use_ephemeral_port(dir.path());
    let mut runtime = AppRuntime::boot_headless(AppConfig::new(dir.path()), MockEngine::default)
        .await
        .unwrap();

    let original_settings = runtime.settings().clone();
    let original_status = runtime.mcp_status().clone();
    let manifest_path = dir.path().join(DEFAULT_MANIFEST_FILENAME);
    let original_manifest = fs::read_to_string(&manifest_path).unwrap();

    // Hold a loopback port open so binding to it fails with AddrInUse.
    let occupied_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let occupied_port = occupied_listener.local_addr().unwrap().port();

    let mut failing_settings = original_settings.clone();
    failing_settings.mcp_port = Some(occupied_port);

    let err = runtime
        .update_settings(failing_settings)
        .await
        .expect_err("binding occupied port must fail");
    assert!(matches!(err, app::lifecycle::AppError::McpServer(_)));

    assert_eq!(runtime.settings(), &original_settings);
    assert_eq!(runtime.mcp_status(), &original_status);
    assert_eq!(
        fs::read_to_string(&manifest_path).unwrap(),
        original_manifest
    );

    drop(occupied_listener);
    let db = Db::open(dir.path().join(DEFAULT_DB_FILENAME)).unwrap();
    assert_eq!(db.settings().get().unwrap(), original_settings);
    drop(db);

    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn boot_wires_transcription_handle_into_mcp_and_reports_status() {
    let dir = tempdir().unwrap();
    use_ephemeral_port(dir.path());
    let runtime = AppRuntime::boot_headless(AppConfig::new(dir.path()), MockEngine::default)
        .await
        .expect("headless boot should succeed");

    assert!(
        runtime.transcription().is_some(),
        "AppRuntime must expose a TranscriptionHandle after boot"
    );

    let endpoint = match runtime.mcp_status() {
        McpStatus::Ready { endpoint } => endpoint.clone(),
        other => panic!("expected McpStatus::Ready, got {other:?}"),
    };

    let client = reqwest::Client::new();
    let init_resp = client
        .post(&endpoint)
        .header("Origin", "http://127.0.0.1")
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "test-client", "version": "0.1.0" }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(init_resp.status(), reqwest::StatusCode::OK);
    let session_id = init_resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .expect("mcp-session-id header")
        .to_owned();

    let _ = client
        .post(&endpoint)
        .header("Origin", "http://127.0.0.1")
        .header("Accept", "application/json, text/event-stream")
        .header("mcp-session-id", &session_id)
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }))
        .send()
        .await
        .unwrap();

    let status_resp = client
        .post(&endpoint)
        .header("Origin", "http://127.0.0.1")
        .header("Accept", "application/json, text/event-stream")
        .header("mcp-session-id", &session_id)
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "transcription_status",
                "arguments": {}
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(status_resp.status(), reqwest::StatusCode::OK);
    let body_text = status_resp.text().await.unwrap();
    let data_line = body_text
        .lines()
        .rev()
        .find(|l| l.starts_with("data: "))
        .map(|l| l.trim_start_matches("data: "))
        .unwrap_or(body_text.as_str());
    let rpc: serde_json::Value = serde_json::from_str(data_line).unwrap();
    assert!(
        !rpc["result"]["isError"].as_bool().unwrap_or(false),
        "transcription_status should succeed: {rpc}"
    );
    let payload: serde_json::Value =
        serde_json::from_str(rpc["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["model_name"], transcription::MODEL_NAME);
    assert_eq!(payload["state"], "idle");
    assert_eq!(payload["model_ready"], false);

    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutdown_stops_active_transcription_session() {
    use transcription::{
        AudioSource, MockAudioCapture, MockTranscriber, TranscriptionSessionState,
        TranscriptionWorker, WorkerConfig,
    };

    let dir = tempdir().unwrap();
    use_ephemeral_port(dir.path());
    let capture = MockAudioCapture::new();
    let transcriber = MockTranscriber::new();
    let handle = TranscriptionWorker::spawn(
        Box::new(capture),
        Box::new(transcriber),
        WorkerConfig::default(),
    )
    .unwrap();

    let runtime = AppRuntime::boot_headless_with_transcription(
        AppConfig::new(dir.path()),
        MockEngine::default,
        handle.clone(),
    )
    .await
    .expect("boot_headless_with_transcription should succeed");

    let started = handle
        .start(AudioSource::System, None, None)
        .await
        .expect("mock transcription start should succeed");
    assert_eq!(started.state, TranscriptionSessionState::Running);

    runtime
        .shutdown()
        .await
        .expect("shutdown should stop active transcription session");

    let after = handle
        .status()
        .await
        .expect("worker handle should still answer status");
    assert_eq!(after.state, TranscriptionSessionState::Idle);
    assert!(after.session_id.is_none());
}

#[tokio::test]
async fn app_runtime_reports_whisper_model_path_and_readiness() {
    let dir = tempdir().unwrap();
    use_ephemeral_port(dir.path());
    let runtime = AppRuntime::boot_headless(AppConfig::new(dir.path()), MockEngine::default)
        .await
        .unwrap();

    let expected_path = transcription::resolve_model_path(dir.path());
    assert_eq!(runtime.whisper_model_path(), expected_path.as_path());
    assert!(!runtime.is_whisper_model_ready());
    assert_eq!(
        runtime.initial_whisper_status(),
        WhisperModelStatus::Missing
    );

    fs::create_dir_all(expected_path.parent().unwrap()).unwrap();
    fs::write(&expected_path, b"tzf-bytes").unwrap();
    // Both TinyASR .tzf and Silero VAD .onnx are required for readiness.
    assert!(!runtime.is_whisper_model_ready());
    let vad_path = transcription::resolve_vad_path_for_model(&expected_path);
    fs::write(&vad_path, b"vad-bytes").unwrap();
    assert!(runtime.is_whisper_model_ready());
    assert_eq!(runtime.initial_whisper_status(), WhisperModelStatus::Ready);

    runtime.shutdown().await.unwrap();
}

async fn spawn_mock_model_server(status_line: &str, body: Vec<u8>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let status_line = status_line.to_owned();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let status_line = status_line.clone();
            let body = body.clone();
            tokio::spawn(async move {
                let mut req_buf = [0u8; 2048];
                let _ = socket.read(&mut req_buf).await;
                let header = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                let _ = socket.flush().await;
            });
        }
    });

    format!("http://{addr}/en-es-it-pt.tzf")
}

#[tokio::test]
async fn whisper_download_coordinator_single_flight_downloads_and_updates_mcp_model_ready() {
    let dir = tempdir().unwrap();
    use_ephemeral_port(dir.path());
    let runtime = AppRuntime::boot_headless(AppConfig::new(dir.path()), MockEngine::default)
        .await
        .unwrap();

    let payload = b"mock-ggml-model-payload-for-lifecycle-test".to_vec();
    let expected_sha = "58ad20b8ef273228b5421dd0668d126c2b9aceab44b1e2771865e84e5960d060";
    let url = spawn_mock_model_server("200 OK", payload).await;

    let mut coordinator =
        WhisperDownloadCoordinator::with_source(runtime.whisper_model_path(), url, expected_sha);
    let (status_tx, mut status_rx) = tokio::sync::mpsc::channel(16);

    assert!(coordinator.start(status_tx.clone()));
    assert!(
        !coordinator.start(status_tx.clone()),
        "duplicate trigger while in-flight must be ignored (single-flight)"
    );

    let mut saw_downloading = false;
    let mut saw_ready = false;
    while let Some(status) = tokio::time::timeout(Duration::from_secs(5), status_rx.recv())
        .await
        .expect("status update should arrive")
    {
        match status {
            WhisperModelStatus::Downloading { .. } => saw_downloading = true,
            WhisperModelStatus::Ready => {
                saw_ready = true;
                break;
            }
            other => panic!("unexpected whisper status: {other:?}"),
        }
    }

    assert!(saw_downloading, "expected at least one Downloading update");
    assert!(saw_ready, "expected Ready terminal update");

    // Provide paired Silero VAD file so full TinyASR readiness is satisfied.
    let vad_path = transcription::resolve_vad_path_for_model(runtime.whisper_model_path());
    fs::write(&vad_path, b"mock-vad-bytes").unwrap();
    assert!(runtime.is_whisper_model_ready());

    // Verify MCP transcription_status now sees model_ready: true without restart.
    let endpoint = match runtime.mcp_status() {
        McpStatus::Ready { endpoint } => endpoint.clone(),
        other => panic!("expected Ready, got {other:?}"),
    };
    let client = reqwest::Client::new();
    let init_resp = client
        .post(&endpoint)
        .header("Origin", "http://127.0.0.1")
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "test-client", "version": "0.1.0" }
            }
        }))
        .send()
        .await
        .unwrap();
    let session_id = init_resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .unwrap()
        .to_owned();
    let _ = client
        .post(&endpoint)
        .header("Origin", "http://127.0.0.1")
        .header("Accept", "application/json, text/event-stream")
        .header("mcp-session-id", &session_id)
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }))
        .send()
        .await
        .unwrap();
    let status_resp = client
        .post(&endpoint)
        .header("Origin", "http://127.0.0.1")
        .header("Accept", "application/json, text/event-stream")
        .header("mcp-session-id", &session_id)
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "transcription_status", "arguments": {} }
        }))
        .send()
        .await
        .unwrap();
    let body_text = status_resp.text().await.unwrap();
    let data_line = body_text
        .lines()
        .rev()
        .find(|l| l.starts_with("data: "))
        .map(|l| l.trim_start_matches("data: "))
        .unwrap_or(body_text.as_str());
    let rpc: serde_json::Value = serde_json::from_str(data_line).unwrap();
    let payload: serde_json::Value =
        serde_json::from_str(rpc["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["model_ready"], true);

    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn whisper_download_coordinator_surfaces_sanitized_error_and_allows_retry() {
    let dir = tempdir().unwrap();
    let model_path = transcription::resolve_model_path(dir.path());
    let err_url = spawn_mock_model_server("404 Not Found", b"missing".to_vec()).await;

    let mut coordinator =
        WhisperDownloadCoordinator::with_source(&model_path, err_url, "0".repeat(64));
    let (status_tx, mut status_rx) = tokio::sync::mpsc::channel(16);

    assert!(coordinator.start(status_tx.clone()));
    let mut error_msg = None;
    while let Some(status) = tokio::time::timeout(Duration::from_secs(5), status_rx.recv())
        .await
        .unwrap()
    {
        if let WhisperModelStatus::Error { message } = status {
            error_msg = Some(message);
            break;
        }
    }
    let message = error_msg.expect("expected Error status on HTTP 404");
    assert!(
        message.contains("404"),
        "unexpected error message: {message}"
    );
    assert!(
        !message.contains(&dir.path().display().to_string()),
        "error message must not leak local filesystem paths: {message}"
    );
    assert!(!model_path.exists());

    // Retry with a valid source after failure.
    let payload = b"mock-ggml-model-payload-for-lifecycle-test".to_vec();
    let expected_sha = "58ad20b8ef273228b5421dd0668d126c2b9aceab44b1e2771865e84e5960d060";
    let ok_url = spawn_mock_model_server("200 OK", payload).await;
    let mut retry_coordinator =
        WhisperDownloadCoordinator::with_source(&model_path, ok_url, expected_sha);
    assert!(retry_coordinator.start(status_tx.clone()));

    let mut saw_ready = false;
    while let Some(status) = tokio::time::timeout(Duration::from_secs(5), status_rx.recv())
        .await
        .unwrap()
    {
        if matches!(status, WhisperModelStatus::Ready) {
            saw_ready = true;
            break;
        }
    }
    assert!(saw_ready);
    assert!(transcription::is_model_ready(&model_path));
}

#[tokio::test]
async fn whisper_download_coordinator_abort_cancels_in_flight_and_cleans_temp_files() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir = tempdir().unwrap();
    let model_path = transcription::resolve_model_path(dir.path());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        if let Ok((mut socket, _)) = listener.accept().await {
            let mut req_buf = [0u8; 2048];
            let _ = socket.read(&mut req_buf).await;
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\npartial")
                .await;
            let _ = socket.flush().await;
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    });

    let url = format!("http://{addr}/model.bin");
    let mut coordinator = WhisperDownloadCoordinator::with_source(&model_path, url, "b".repeat(64));
    let (status_tx, mut status_rx) = tokio::sync::mpsc::channel(16);

    assert!(coordinator.start(status_tx));
    let first = tokio::time::timeout(Duration::from_secs(5), status_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(first, WhisperModelStatus::Downloading { .. }));

    // Give the download task a moment to create the temp file and write the partial chunk.
    tokio::time::sleep(Duration::from_millis(50)).await;
    coordinator.abort().await;
    server.abort();

    assert!(!model_path.exists());
    let models_dir = model_path.parent().unwrap();
    let entries: Vec<_> = fs::read_dir(models_dir)
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert!(
        entries.is_empty(),
        "expected no leftover temp files after abort, found: {entries:?}"
    );
}

#[tokio::test]
async fn boot_persists_transcription_sessions_in_app_db() {
    let dir = tempdir().unwrap();
    use_ephemeral_port(dir.path());

    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let db = persistence::Db::open(dir.path().join("brwsr.db")).unwrap();
    db.transcription()
        .create_session(&persistence::NewTranscriptionSession {
            session_id: "tx-5".to_owned(),
            state: "idle".to_owned(),
            source: "both".to_owned(),
            language: Some("en".to_owned()),
            tab_id: None,
            started_at: now_unix,
        })
        .unwrap();
    drop(db);

    let runtime = AppRuntime::boot_headless(AppConfig::new(dir.path()), MockEngine::default)
        .await
        .expect("headless boot should succeed");
    let handle = runtime
        .transcription()
        .expect("AppRuntime must expose a TranscriptionHandle");
    let status = handle.status().await.unwrap();

    assert_eq!(
        status
            .recent_sessions
            .iter()
            .map(|s| s.session_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tx-5"]
    );

    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn boot_with_browser_opens_portable_vault_and_shutdown_locks_it() {
    use browser_core::{EngineActor, DEFAULT_ENGINE_CHANNEL_CAPACITY};
    use credentials::VaultStatus;

    let dir = tempdir().unwrap();
    use_ephemeral_port(dir.path());

    let (browser, engine_thread) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, MockEngine::default).unwrap();

    let runtime = AppRuntime::boot_with_browser(AppConfig::new(dir.path()), browser)
        .await
        .expect("boot_with_browser should succeed");

    let creds = runtime.credentials();
    assert_eq!(
        creds.vault_status(),
        VaultStatus::Uninitialized,
        "desktop boot must use uninitialized PortableVault, not Legacy KeyringStore"
    );

    creds.initialize_vault("ValidPin#2026").unwrap();
    assert_eq!(creds.vault_status(), VaultStatus::Unlocked);
    assert!(
        dir.path().join("vault.brwsr").exists(),
        "initializing vault must create <app_data_dir>/vault.brwsr"
    );

    runtime.shutdown().await.expect("shutdown should succeed");
    assert_eq!(
        creds.vault_status(),
        VaultStatus::Locked,
        "shutdown must lock and zeroize the portable vault"
    );

    // Re-booting against the same app_data_dir must open the existing vault in Locked state,
    // expose non-secret metadata, and unlock with the existing PIN.
    let (browser2, engine_thread2) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, MockEngine::default).unwrap();
    let runtime2 = AppRuntime::boot_with_browser(AppConfig::new(dir.path()), browser2)
        .await
        .expect("second boot_with_browser should succeed");
    assert_eq!(runtime2.db_path(), dir.path().join(DEFAULT_DB_FILENAME));
    assert_eq!(runtime2.credentials().vault_status(), VaultStatus::Locked);
    runtime2.credentials().unlock("ValidPin#2026").unwrap();
    assert_eq!(runtime2.credentials().vault_status(), VaultStatus::Unlocked);
    runtime2.shutdown().await.unwrap();

    let _ = engine_thread.join();
    let _ = engine_thread2.join();
}
