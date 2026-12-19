use mcp_server::{
    ConnectionManifest, ManifestError, ManifestHandle, McpServerConfig, McpServerHandle,
    TokenStore, DEFAULT_MANIFEST_FILENAME, DEFAULT_TOKEN_FILENAME,
};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, ORIGIN};
use reqwest::StatusCode;
use serde_json::{json, Value};
use tempfile::TempDir;

#[test]
fn token_store_generates_persists_with_0600_and_rotates() -> Result<(), Box<dyn std::error::Error>>
{
    let app_data = TempDir::new()?;
    let store = TokenStore::in_app_data_dir(app_data.path());
    assert_eq!(store.path(), app_data.path().join(DEFAULT_TOKEN_FILENAME));

    let token1 = store.load_or_create()?;
    assert_eq!(token1.len(), 64);
    assert!(token1
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));

    // Subsequent load returns the persisted token.
    let token1_reloaded = store.load_or_create()?;
    assert_eq!(token1_reloaded, token1);

    // File permissions must be 0600 on Unix.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(store.path())?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Even if an existing token file had looser permissions, rotation replaces
    // it atomically with a 0600 file.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(store.path(), std::fs::Permissions::from_mode(0o644))?;
    }

    // Rotation produces a new distinct token and persists it with 0600.
    let token2 = store.rotate()?;
    assert_eq!(token2.len(), 64);
    assert_ne!(token2, token1);
    assert_eq!(store.load_or_create()?, token2);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(store.path())?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    Ok(())
}

#[test]
fn token_store_rejects_empty_or_whitespace_token_file() -> Result<(), Box<dyn std::error::Error>> {
    let app_data = TempDir::new()?;
    let store = TokenStore::in_app_data_dir(app_data.path());

    for bad in ["", "   \n\t  "] {
        std::fs::write(store.path(), bad)?;
        assert!(matches!(
            store.load_or_create(),
            Err(ManifestError::EmptyTokenFile)
        ));
    }

    Ok(())
}

#[test]
fn connection_manifest_matches_golden_excludes_token_and_cleans_up(
) -> Result<(), Box<dyn std::error::Error>> {
    let app_data = TempDir::new()?;
    let store = TokenStore::in_app_data_dir(app_data.path());
    let token = store.load_or_create()?;

    let manifest = ConnectionManifest::new("http://127.0.0.1:43127/mcp", DEFAULT_TOKEN_FILENAME);
    let handle = ManifestHandle::publish(app_data.path(), &manifest)?;
    assert_eq!(
        handle.path(),
        app_data.path().join(DEFAULT_MANIFEST_FILENAME)
    );
    assert!(handle.path().exists());

    let written_raw = std::fs::read_to_string(handle.path())?;
    let golden_raw = include_str!("fixtures/connection_manifest_golden.json");
    let written_json: Value = serde_json::from_str(&written_raw)?;
    let golden_json: Value = serde_json::from_str(golden_raw)?;
    assert_eq!(written_json, golden_json);
    assert_eq!(written_raw.trim_end(), golden_raw.trim_end());

    // Token must never appear in the manifest.
    assert!(!written_raw.contains(&token));
    assert!(written_json.get("token").is_none());
    assert!(written_json.get("bearer_token").is_none());

    // Explicit removal cleans up the manifest file.
    let manifest_path = handle.path().to_path_buf();
    handle.remove()?;
    assert!(!manifest_path.exists());

    // Dropping the handle also removes a stale manifest.
    {
        let drop_handle = ManifestHandle::publish(app_data.path(), &manifest)?;
        assert!(drop_handle.path().exists());
    }
    assert!(!manifest_path.exists());

    Ok(())
}

fn init_payload() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "manifest-token-test", "version": "0.1.0" }
        }
    })
}

#[tokio::test]
async fn server_token_rotation_invalidates_old_token_and_shutdown_cleans_manifest(
) -> Result<(), Box<dyn std::error::Error>> {
    let app_data = TempDir::new()?;
    let store = TokenStore::in_app_data_dir(app_data.path());
    let token1 = store.load_or_create()?;

    let mut server = McpServerHandle::bind_loopback(McpServerConfig::new(token1.clone())).await?;
    let manifest = ConnectionManifest::new(server.endpoint_url(), DEFAULT_TOKEN_FILENAME);
    let manifest_handle = ManifestHandle::publish(app_data.path(), &manifest)?;
    let manifest_path = manifest_handle.path().to_path_buf();
    server.attach_manifest(manifest_handle);
    assert!(manifest_path.exists());

    let client = reqwest::Client::new();
    let endpoint = server.endpoint_url();
    let origin = format!("http://{}", server.addr());

    // Old token succeeds before rotation.
    let resp = client
        .post(&endpoint)
        .header(ACCEPT, "application/json, text/event-stream")
        .header(CONTENT_TYPE, "application/json")
        .header(ORIGIN, &origin)
        .header(AUTHORIZATION, format!("Bearer {token1}"))
        .json(&init_payload())
        .send()
        .await?;
    assert_eq!(resp.status(), StatusCode::OK);

    // Reject empty/whitespace token rotation.
    assert!(server.rotate_token("   ").is_err());

    // Rotate token in store and on live server.
    let token2 = store.rotate()?;
    assert_ne!(token2, token1);
    server.rotate_token(token2.clone())?;

    // Old token is now rejected with 401 UNAUTHORIZED.
    let resp_old = client
        .post(&endpoint)
        .header(ACCEPT, "application/json, text/event-stream")
        .header(CONTENT_TYPE, "application/json")
        .header(ORIGIN, &origin)
        .header(AUTHORIZATION, format!("Bearer {token1}"))
        .json(&init_payload())
        .send()
        .await?;
    assert_eq!(resp_old.status(), StatusCode::UNAUTHORIZED);
    let body_old: Value = resp_old.json().await?;
    assert_eq!(body_old["error"]["data"]["code"], "UNAUTHORIZED");

    // New token succeeds.
    let resp_new = client
        .post(&endpoint)
        .header(ACCEPT, "application/json, text/event-stream")
        .header(CONTENT_TYPE, "application/json")
        .header(ORIGIN, &origin)
        .header(AUTHORIZATION, format!("Bearer {token2}"))
        .json(&init_payload())
        .send()
        .await?;
    assert_eq!(resp_new.status(), StatusCode::OK);

    // Shutdown removes the published manifest file.
    server.shutdown().await;
    assert!(!manifest_path.exists());

    Ok(())
}
