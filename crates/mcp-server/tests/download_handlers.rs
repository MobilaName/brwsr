#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use browser_core::{EngineActor, DEFAULT_ENGINE_CHANNEL_CAPACITY};
use browser_domain::{
    BrowserError, Capability, DeterministicRandom, DownloadId, DownloadInfo, DownloadPolicy,
    DownloadState, EngineCapabilities, TabId,
};
use browser_engine::{BrowserEngine, EngineInfo, MockEngine, NavigationOutcome, TabState};
use mcp_server::{McpServerConfig, McpServerHandle};
use page_bridge::{
    ActionOutcome, BridgeRequest, BridgeResponse, DragRequest, PressKeyRequest, RawReadResult,
    RawSnapshot, ReadRequest, ScrollRequest, SelectRequest, SnapshotRequest, TypeRequest,
    WaitRequest,
};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, ORIGIN};
use reqwest::StatusCode;
use serde_json::{json, Value};

const TEST_TOKEN: &str = "download-handler-test-token";

#[derive(Default)]
struct DownloadStateFixture {
    policy: Option<DownloadPolicy>,
    downloads: Vec<DownloadInfo>,
}

struct DownloadMockEngine {
    inner: MockEngine,
    state: Arc<Mutex<DownloadStateFixture>>,
}

impl DownloadMockEngine {
    fn new(state: Arc<Mutex<DownloadStateFixture>>) -> Self {
        Self {
            inner: MockEngine::new().with_seed(42),
            state,
        }
    }
}

impl BrowserEngine for DownloadMockEngine {
    fn capabilities(&self) -> EngineCapabilities {
        self.inner.capabilities()
    }
    fn engine_info(&self) -> EngineInfo {
        self.inner.engine_info()
    }
    fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
        self.inner.create_tab(initial_url)
    }
    fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
        self.inner.close_tab(tab_id)
    }
    fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
        self.inner.focus_tab(tab_id)
    }
    fn list_tabs(&self) -> Result<Vec<TabState>, BrowserError> {
        self.inner.list_tabs()
    }
    fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<NavigationOutcome, BrowserError> {
        self.inner.navigate(tab_id, url)
    }
    fn reload(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.inner.reload(tab_id)
    }
    fn go_back(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.inner.go_back(tab_id)
    }
    fn go_forward(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.inner.go_forward(tab_id)
    }
    fn tab_state(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
        self.inner.tab_state(tab_id)
    }
    fn eval_bridge(
        &mut self,
        tab_id: TabId,
        request: &BridgeRequest,
    ) -> Result<BridgeResponse, BrowserError> {
        self.inner.eval_bridge(tab_id, request)
    }
    fn capture_snapshot(
        &mut self,
        tab_id: TabId,
        options: &SnapshotRequest,
    ) -> Result<RawSnapshot, BrowserError> {
        self.inner.capture_snapshot(tab_id, options)
    }
    fn read_page(
        &mut self,
        tab_id: TabId,
        options: &ReadRequest,
    ) -> Result<RawReadResult, BrowserError> {
        self.inner.read_page(tab_id, options)
    }
    fn click(&mut self, tab_id: TabId, element_id: &str) -> Result<ActionOutcome, BrowserError> {
        self.inner.click(tab_id, element_id)
    }
    fn hover(&mut self, tab_id: TabId, element_id: &str) -> Result<ActionOutcome, BrowserError> {
        self.inner.hover(tab_id, element_id)
    }
    fn drag(
        &mut self,
        tab_id: TabId,
        request: &DragRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.inner.drag(tab_id, request)
    }
    fn type_text(
        &mut self,
        tab_id: TabId,
        request: &TypeRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.inner.type_text(tab_id, request)
    }
    fn press_key(
        &mut self,
        tab_id: TabId,
        request: &PressKeyRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.inner.press_key(tab_id, request)
    }
    fn scroll(
        &mut self,
        tab_id: TabId,
        request: &ScrollRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.inner.scroll(tab_id, request)
    }
    fn select(
        &mut self,
        tab_id: TabId,
        request: &SelectRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.inner.select(tab_id, request)
    }
    fn wait(
        &mut self,
        tab_id: TabId,
        request: &WaitRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.inner.wait(tab_id, request)
    }
    fn capture_screenshot(
        &mut self,
        tab_id: TabId,
        options: &browser_engine::ScreenshotOptions,
    ) -> Result<browser_engine::ScreenshotData, BrowserError> {
        self.inner.capture_screenshot(tab_id, options)
    }
    fn resize_window(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<browser_engine::WindowSize, BrowserError> {
        self.inner.resize_window(width, height)
    }
    fn respond_dialog(
        &mut self,
        tab_id: TabId,
        response: &browser_domain::DialogResponse,
    ) -> Result<(), BrowserError> {
        self.inner.respond_dialog(tab_id, response)
    }
    fn list_downloads(&self) -> Result<Vec<DownloadInfo>, BrowserError> {
        let state = self.state.lock().unwrap();
        if let Some(ref policy) = state.policy {
            if !policy.is_allowed() {
                return Err(BrowserError::PermissionDenied {
                    action: "page_downloads".to_owned(),
                });
            }
        }
        Ok(state.downloads.clone())
    }
    fn cancel_download(&mut self, download_id: DownloadId) -> Result<DownloadInfo, BrowserError> {
        let mut state = self.state.lock().unwrap();
        if let Some(ref policy) = state.policy {
            if !policy.is_allowed() {
                return Err(BrowserError::PermissionDenied {
                    action: "page_downloads".to_owned(),
                });
            }
        }
        let entry = state
            .downloads
            .iter_mut()
            .find(|d| d.download_id == download_id)
            .ok_or_else(|| BrowserError::InvalidArgument {
                message: format!("download not found: {download_id}"),
            })?;
        if entry.state == DownloadState::InProgress {
            entry.state = DownloadState::Cancelled;
            entry.path = None;
            return Ok(entry.clone());
        }
        Err(BrowserError::InvalidArgument {
            message: format!("download {download_id} is already {}", entry.state),
        })
    }
}

fn extract_json_rpc_payload(content_type: &str, body: &str) -> Value {
    if content_type.contains("text/event-stream") {
        let last = body
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .expect("SSE data line");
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
            "clientInfo": { "name": "dl-test", "version": "0.1.0" }
        }
    });
    let (status, sid, _) = post_mcp(client, endpoint, origin, None, &init_req).await;
    assert_eq!(status, StatusCode::OK);
    let sid = sid.expect("session id");
    let notif = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let (st, _, _) = post_mcp(client, endpoint, origin, Some(&sid), &notif).await;
    assert!(st.is_success());
    sid
}

async fn call_tool(
    client: &reqwest::Client,
    endpoint: &str,
    origin: &str,
    sid: &str,
    id: u64,
    name: &str,
    args: Value,
) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": args,
        }
    });
    let (status, _, body) = post_mcp(client, endpoint, origin, Some(sid), &req).await;
    assert_eq!(status, StatusCode::OK);
    body.expect("call_tool body")["result"].clone()
}

#[tokio::test]
async fn page_downloads_list_wait_cancel_validation_and_policy() {
    let mut rng = DeterministicRandom::new(101);
    let dl_wait = DownloadId::generate(&mut rng);
    let dl_cancel = DownloadId::generate(&mut rng);
    let state = Arc::new(Mutex::new(DownloadStateFixture {
        policy: Some(DownloadPolicy::Allow),
        downloads: vec![
            DownloadInfo {
                download_id: dl_wait,
                tab_id: None,
                filename: "report.pdf".to_owned(),
                mime_type: Some("application/pdf".to_owned()),
                state: DownloadState::InProgress,
                bytes_received: 512,
                path: None,
            },
            DownloadInfo {
                download_id: dl_cancel,
                tab_id: None,
                filename: "video.mp4".to_owned(),
                mime_type: Some("video/mp4".to_owned()),
                state: DownloadState::InProgress,
                bytes_received: 1024,
                path: None,
            },
        ],
    }));

    let state_for_engine = Arc::clone(&state);
    let (handle, engine_thread) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, move || {
            DownloadMockEngine::new(state_for_engine)
        })
        .unwrap();

    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle.clone())
            .await
            .unwrap();
    let endpoint = server.endpoint_url();
    let origin = format!("http://{}", server.addr());
    let client = reqwest::Client::new();
    let sid = init_session(&client, &endpoint, &origin).await;

    // 1. list
    let res = call_tool(
        &client,
        &endpoint,
        &origin,
        &sid,
        2,
        "page_downloads",
        json!({ "action": "list" }),
    )
    .await;
    assert_ne!(res["isError"], json!(true));
    let sc = &res["structuredContent"];
    assert_eq!(sc["action"], "list");
    assert_eq!(sc["downloads"].as_array().unwrap().len(), 2);
    assert_eq!(sc["downloads"][0]["filename"], "report.pdf");
    assert!(sc["downloads"][0].get("path").is_none());

    // 2. wait (completes asynchronously)
    let state_bg = Arc::clone(&state);
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        let mut g = state_bg.lock().unwrap();
        g.downloads[0].state = DownloadState::Completed;
        g.downloads[0].bytes_received = 4096;
        g.downloads[0].path = Some("/tmp/brwsr-downloads/report.pdf".to_owned());
    });
    let res = call_tool(
        &client,
        &endpoint,
        &origin,
        &sid,
        3,
        "page_downloads",
        json!({
            "action": "wait",
            "download_id": dl_wait.as_str(),
            "timeout_ms": 2000
        }),
    )
    .await;
    assert_ne!(res["isError"], json!(true));
    assert_eq!(res["structuredContent"]["action"], "wait");
    assert_eq!(res["structuredContent"]["download"]["state"], "completed");
    assert_eq!(
        res["structuredContent"]["download"]["path"],
        "/tmp/brwsr-downloads/report.pdf"
    );

    // 3. cancel
    let res = call_tool(
        &client,
        &endpoint,
        &origin,
        &sid,
        4,
        "page_downloads",
        json!({
            "action": "cancel",
            "download_id": dl_cancel.as_str()
        }),
    )
    .await;
    assert_ne!(res["isError"], json!(true));
    assert_eq!(res["structuredContent"]["action"], "cancel");
    assert_eq!(res["structuredContent"]["download"]["state"], "cancelled");

    // 4. argument validation errors
    let bad_missing_id = call_tool(
        &client,
        &endpoint,
        &origin,
        &sid,
        5,
        "page_downloads",
        json!({ "action": "wait" }),
    )
    .await;
    assert_eq!(bad_missing_id["isError"], json!(true));
    assert_eq!(
        bad_missing_id["structuredContent"]["code"],
        "INVALID_ARGUMENT"
    );

    let bad_list_with_id = call_tool(
        &client,
        &endpoint,
        &origin,
        &sid,
        6,
        "page_downloads",
        json!({ "action": "list", "download_id": dl_wait.as_str() }),
    )
    .await;
    assert_eq!(bad_list_with_id["isError"], json!(true));
    assert_eq!(
        bad_list_with_id["structuredContent"]["code"],
        "INVALID_ARGUMENT"
    );

    // 5. policy denial -> PERMISSION_DENIED
    state.lock().unwrap().policy = Some(DownloadPolicy::Deny);
    let denied = call_tool(
        &client,
        &endpoint,
        &origin,
        &sid,
        7,
        "page_downloads",
        json!({ "action": "list" }),
    )
    .await;
    assert_eq!(denied["isError"], json!(true));
    assert_eq!(denied["structuredContent"]["code"], "PERMISSION_DENIED");

    server.shutdown().await;
    drop(handle);
    engine_thread.join().unwrap();
}

#[tokio::test]
async fn page_downloads_reports_unsupported_capability_when_engine_lacks_downloads() {
    let (handle, engine_thread) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, || {
            MockEngine::with_capabilities(EngineCapabilities::declare([Capability::Tabs]))
        })
        .unwrap();

    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle.clone())
            .await
            .unwrap();
    let endpoint = server.endpoint_url();
    let origin = format!("http://{}", server.addr());
    let client = reqwest::Client::new();
    let sid = init_session(&client, &endpoint, &origin).await;

    let res = call_tool(
        &client,
        &endpoint,
        &origin,
        &sid,
        2,
        "page_downloads",
        json!({ "action": "list" }),
    )
    .await;
    assert_eq!(res["isError"], json!(true));
    assert_eq!(res["structuredContent"]["code"], "UNSUPPORTED_CAPABILITY");

    server.shutdown().await;
    drop(handle);
    engine_thread.join().unwrap();
}
