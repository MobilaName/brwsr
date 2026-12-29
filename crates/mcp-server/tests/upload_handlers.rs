#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::sync::Arc;

use browser_core::{EngineActor, DEFAULT_ENGINE_CHANNEL_CAPACITY};
use browser_domain::{Capability, EngineCapabilities, UploadApprover, UploadPolicy};
use browser_engine::MockEngine;
use mcp_server::{McpServerConfig, McpServerHandle};
use page_bridge::{RawBridgeElement, RawSnapshot, SnapshotRequest};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, ORIGIN};
use reqwest::StatusCode;
use serde_json::{json, Value};
use tempfile::tempdir;

const TEST_TOKEN: &str = "upload-handler-test-token";

fn extract_json_rpc_payload(content_type: &str, body: &str) -> Value {
    if content_type.contains("text/event-stream") {
        let last = body
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .expect("SSE response contained no data events");
        serde_json::from_str(last).expect("parse SSE json")
    } else {
        serde_json::from_str(body).expect("parse json")
    }
}

async fn post_mcp(
    client: &reqwest::Client,
    endpoint: &str,
    origin: &str,
    session_id: Option<&str>,
    payload: &Value,
) -> (StatusCode, Option<String>, Option<Value>) {
    let mut builder = client
        .post(endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header(AUTHORIZATION, format!("Bearer {TEST_TOKEN}"))
        .header(ORIGIN, origin)
        .json(payload);
    if let Some(sid) = session_id {
        builder = builder.header("mcp-session-id", sid);
    }
    let resp = builder.send().await.expect("send mcp request");
    let status = resp.status();
    let new_sid = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let ct = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let body = resp.text().await.expect("read body");
    let parsed = if body.trim().is_empty() {
        None
    } else {
        Some(extract_json_rpc_payload(&ct, &body))
    };
    (status, new_sid, parsed)
}

async fn init_session(client: &reqwest::Client, endpoint: &str, origin: &str) -> String {
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "upload-test", "version": "0.1.0" }
        }
    });
    let (status, sid, _) = post_mcp(client, endpoint, origin, None, &init_req).await;
    assert_eq!(status, StatusCode::OK);
    let sid = sid.expect("session id");
    let notif = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let (ns, _, _) = post_mcp(client, endpoint, origin, Some(&sid), &notif).await;
    assert!(ns.is_success());
    sid
}

async fn call_tool(
    client: &reqwest::Client,
    endpoint: &str,
    origin: &str,
    sid: &str,
    id: u64,
    name: &str,
    arguments: Value,
) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": arguments
        }
    });
    let (status, _, body) = post_mcp(client, endpoint, origin, Some(sid), &req).await;
    assert_eq!(status, StatusCode::OK);
    body.expect("tool call body")["result"].clone()
}

fn upload_fixture_snapshot() -> RawSnapshot {
    RawSnapshot {
        url: "https://example.com/upload".to_owned(),
        title: "Upload".to_owned(),
        elements: vec![
            RawBridgeElement {
                bridge_id: "b_file".to_owned(),
                role: "textbox".to_owned(),
                name: Some("Resume".to_owned()),
                text: None,
                visible: true,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: false,
                input_type: Some("file".to_owned()),
                value: None,
                frame_id: None,
            },
            RawBridgeElement {
                bridge_id: "b_btn".to_owned(),
                role: "button".to_owned(),
                name: Some("Submit".to_owned()),
                text: Some("Submit".to_owned()),
                visible: true,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: false,
                input_type: None,
                value: None,
                frame_id: None,
            },
        ],
        truncated: false,
        warnings: Vec::new(),
    }
}

fn default_snapshot_req() -> SnapshotRequest {
    SnapshotRequest {
        include_non_interactive: false,
        max_elements: 50,
        max_text_len: 100,
        max_depth: 10,
        root_element_id: None,
        viewport_only: false,
        focus: None,
    }
}

#[tokio::test]
async fn mcp_page_upload_file_valid_traversal_non_file_and_human_approval() {
    let root = tempdir().unwrap();
    let allowed = root.path().join("allowed");
    fs::create_dir(&allowed).unwrap();
    let f1 = allowed.join("one.txt");
    let f2 = allowed.join("two.png");
    let secret = root.path().join("secret.txt");
    fs::write(&f1, b"first").unwrap();
    fs::write(&f2, b"second").unwrap();
    fs::write(&secret, b"top-secret").unwrap();

    let allowed_clone = allowed.clone();
    let (handle, actor_thread) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, move || {
            MockEngine::new()
                .with_upload_policy(UploadPolicy::allow_dirs(vec![allowed_clone]))
                .with_default_snapshot(upload_fixture_snapshot())
        })
        .unwrap();

    let tab = handle
        .create_tab(Some("https://example.com/upload"))
        .await
        .unwrap();
    let snap = handle
        .capture_snapshot(tab.tab_id, None, None, &default_snapshot_req())
        .await
        .unwrap();
    let file_el = snap.elements[0].element_id;
    let btn_el = snap.elements[1].element_id;
    let rev = snap.document_revision.value();

    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle.clone())
            .await
            .unwrap();
    let endpoint = server.endpoint_url();
    let origin = format!("http://{}", server.addr());
    let client = reqwest::Client::new();
    let sid = init_session(&client, &endpoint, &origin).await;

    // 1. Valid single-file upload
    let ok_single = call_tool(
        &client,
        &endpoint,
        &origin,
        &sid,
        2,
        "page_upload_file",
        json!({
            "tab_id": tab.tab_id.as_str(),
            "element_id": file_el.as_str(),
            "expected_revision": rev,
            "paths": [f1.to_string_lossy()],
        }),
    )
    .await;
    assert_ne!(ok_single["isError"], json!(true));
    assert_eq!(ok_single["structuredContent"]["performed"], json!(true));

    // 2. Valid multi-file upload
    let ok_multi = call_tool(
        &client,
        &endpoint,
        &origin,
        &sid,
        3,
        "page_upload_file",
        json!({
            "tab_id": tab.tab_id.as_str(),
            "element_id": file_el.as_str(),
            "expected_revision": rev,
            "paths": [f1.to_string_lossy(), f2.to_string_lossy()],
        }),
    )
    .await;
    assert_ne!(ok_multi["isError"], json!(true));
    assert_eq!(ok_multi["structuredContent"]["performed"], json!(true));

    // 3. Path traversal escaping allowed directory -> PERMISSION_DENIED (no path leaked)
    let traversal = allowed.join("..").join("secret.txt");
    let denied = call_tool(
        &client,
        &endpoint,
        &origin,
        &sid,
        4,
        "page_upload_file",
        json!({
            "tab_id": tab.tab_id.as_str(),
            "element_id": file_el.as_str(),
            "expected_revision": rev,
            "paths": [traversal.to_string_lossy()],
        }),
    )
    .await;
    assert_eq!(denied["isError"], json!(true));
    assert_eq!(
        denied["structuredContent"]["code"],
        json!("PERMISSION_DENIED")
    );
    assert!(!denied["structuredContent"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("secret.txt"));

    // 4. Non-file input -> INVALID_ARGUMENT
    let non_file = call_tool(
        &client,
        &endpoint,
        &origin,
        &sid,
        5,
        "page_upload_file",
        json!({
            "tab_id": tab.tab_id.as_str(),
            "element_id": btn_el.as_str(),
            "expected_revision": rev,
            "paths": [f1.to_string_lossy()],
        }),
    )
    .await;
    assert_eq!(non_file["isError"], json!(true));
    assert_eq!(
        non_file["structuredContent"]["code"],
        json!("INVALID_ARGUMENT")
    );

    // 5. Empty paths list -> INVALID_ARGUMENT
    let empty_paths = call_tool(
        &client,
        &endpoint,
        &origin,
        &sid,
        6,
        "page_upload_file",
        json!({
            "tab_id": tab.tab_id.as_str(),
            "element_id": file_el.as_str(),
            "expected_revision": rev,
            "paths": [],
        }),
    )
    .await;
    assert_eq!(empty_paths["isError"], json!(true));
    assert_eq!(
        empty_paths["structuredContent"]["code"],
        json!("INVALID_ARGUMENT")
    );

    server.shutdown().await;
    drop(handle);
    actor_thread.join().unwrap();
}

#[tokio::test]
async fn mcp_page_upload_file_prompt_approver_and_capability_gating() {
    let root = tempdir().unwrap();
    let f1 = root.path().join("approved.txt");
    fs::write(&f1, b"ok").unwrap();

    // A. Prompt policy with human approval callback returning true
    let (handle, actor_thread) = EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, || {
        let approver: UploadApprover = Arc::new(|paths| paths.len() == 1);
        MockEngine::new()
            .with_upload_policy(UploadPolicy::prompt())
            .with_upload_approver(approver)
            .with_default_snapshot(upload_fixture_snapshot())
    })
    .unwrap();

    let tab = handle.create_tab(None).await.unwrap();
    let snap = handle
        .capture_snapshot(tab.tab_id, None, None, &default_snapshot_req())
        .await
        .unwrap();
    let file_el = snap.elements[0].element_id;

    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle.clone())
            .await
            .unwrap();
    let endpoint = server.endpoint_url();
    let origin = format!("http://{}", server.addr());
    let client = reqwest::Client::new();
    let sid = init_session(&client, &endpoint, &origin).await;

    let ok = call_tool(
        &client,
        &endpoint,
        &origin,
        &sid,
        2,
        "page_upload_file",
        json!({
            "tab_id": tab.tab_id.as_str(),
            "element_id": file_el.as_str(),
            "expected_revision": snap.document_revision.value(),
            "paths": [f1.to_string_lossy()],
        }),
    )
    .await;
    assert_ne!(ok["isError"], json!(true));
    assert_eq!(ok["structuredContent"]["performed"], json!(true));

    server.shutdown().await;
    drop(handle);
    actor_thread.join().unwrap();

    // B. Engine without Capability::FileUpload -> UNSUPPORTED_CAPABILITY
    let (handle2, actor2_thread) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, || {
            MockEngine::with_capabilities(EngineCapabilities::declare([
                Capability::Tabs,
                Capability::Snapshot,
            ]))
            .with_default_snapshot(upload_fixture_snapshot())
        })
        .unwrap();
    let tab2 = handle2.create_tab(None).await.unwrap();
    let snap2 = handle2
        .capture_snapshot(tab2.tab_id, None, None, &default_snapshot_req())
        .await
        .unwrap();
    let server2 =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle2.clone())
            .await
            .unwrap();
    let ep2 = server2.endpoint_url();
    let origin2 = format!("http://{}", server2.addr());
    let sid2 = init_session(&client, &ep2, &origin2).await;

    let unsupported = call_tool(
        &client,
        &ep2,
        &origin2,
        &sid2,
        3,
        "page_upload_file",
        json!({
            "tab_id": tab2.tab_id.as_str(),
            "element_id": snap2.elements[0].element_id.as_str(),
            "expected_revision": snap2.document_revision.value(),
            "paths": [f1.to_string_lossy()],
        }),
    )
    .await;
    assert_eq!(unsupported["isError"], json!(true));
    assert_eq!(
        unsupported["structuredContent"]["code"],
        json!("UNSUPPORTED_CAPABILITY")
    );

    server2.shutdown().await;
    drop(handle2);
    actor2_thread.join().unwrap();
}
