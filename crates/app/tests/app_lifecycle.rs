//! Integration tests for application lifecycle, settings, and MCP auto-start (T28).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::net::TcpListener;
use std::time::{Duration, Instant};

use app::lifecycle::{AppConfig, AppRuntime, DEFAULT_DB_FILENAME};
use app::shell::McpStatus;
use browser_engine::MockEngine;
use mcp_server::{ConnectionManifest, DEFAULT_MANIFEST_FILENAME};
use persistence::{Db, Settings};
use tempfile::tempdir;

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
    assert!(endpoint.starts_with("http://127.0.0.1:"));
    assert!(endpoint.ends_with("/mcp"));

    let manifest_path = dir.path().join(DEFAULT_MANIFEST_FILENAME);
    assert!(manifest_path.exists(), "manifest must exist after boot");

    let manifest_raw = fs::read_to_string(&manifest_path).unwrap();
    let manifest: ConnectionManifest = serde_json::from_str(&manifest_raw).unwrap();
    assert_eq!(manifest.endpoint, endpoint);

    let token = fs::read_to_string(&manifest.token_file)
        .unwrap()
        .trim()
        .to_owned();
    assert!(!token.is_empty());
    assert!(
        !manifest_raw.contains(&token),
        "manifest must never contain the bearer token"
    );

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
    let mut runtime = AppRuntime::boot_headless(AppConfig::new(dir.path()), MockEngine::default)
        .await
        .unwrap();

    let endpoint = match runtime.mcp_status() {
        McpStatus::Ready { endpoint } => endpoint.clone(),
        other => panic!("expected Ready, got {other:?}"),
    };
    let old_token = fs::read_to_string(runtime.token_file_path())
        .unwrap()
        .trim()
        .to_owned();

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

    let resp = client
        .post(&endpoint)
        .header("Authorization", format!("Bearer {old_token}"))
        .header("Origin", "http://127.0.0.1")
        .header("Accept", "application/json, text/event-stream")
        .json(&init_body)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);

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
