use std::time::Duration;

use browser_core::{BrowserHandle, EngineActor, DEFAULT_ENGINE_CHANNEL_CAPACITY};
use browser_domain::{BrowserError, Capability, EngineCapabilities, TabId};
use browser_engine::{
    BrowserEngine, EngineInfo, MockEngine, NavigationOutcome, ScreenshotData, ScreenshotOptions,
    SelectRequest, TabState,
};
use mcp_server::{McpServerConfig, McpServerHandle};
use page_bridge::{
    ActionOutcome, BridgeRequest, BridgeResponse, RawBridgeElement, RawSnapshot, ScrollRequest,
    SnapshotRequest, TypeRequest, WaitRequest,
};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, ORIGIN};
use reqwest::StatusCode;
use serde_json::{json, Value};

const TEST_TOKEN: &str = "tool-handlers-test-token-0123456789";

fn extract_json_rpc_payload(
    content_type: &str,
    body: &str,
) -> Result<Value, Box<dyn std::error::Error>> {
    if content_type.contains("text/event-stream") {
        let last = body
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .ok_or("SSE response contained no data events")?;
        Ok(serde_json::from_str(last)?)
    } else {
        Ok(serde_json::from_str(body)?)
    }
}

async fn post_mcp(
    client: &reqwest::Client,
    endpoint: &str,
    origin: &str,
    session_id: Option<&str>,
    payload: &Value,
) -> Result<(StatusCode, Option<String>, Option<Value>), Box<dyn std::error::Error>> {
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
    let resp = builder.send().await?;
    let status = resp.status();
    let new_session_id = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let body = resp.text().await?;
    let parsed = if body.trim().is_empty() {
        None
    } else {
        Some(extract_json_rpc_payload(&content_type, &body)?)
    };
    Ok((status, new_session_id, parsed))
}

struct McpTestClient {
    client: reqwest::Client,
    endpoint: String,
    origin: String,
    session_id: Option<String>,
    next_id: u64,
}

impl McpTestClient {
    async fn connect(server: &McpServerHandle) -> Result<Self, Box<dyn std::error::Error>> {
        let client = reqwest::Client::new();
        let endpoint = server.endpoint_url();
        let origin = format!("http://{}", server.addr());

        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "handler-test", "version": "0.1.0" }
            }
        });
        let (status, session_id, _) =
            post_mcp(&client, &endpoint, &origin, None, &init_req).await?;
        assert_eq!(status, StatusCode::OK);

        let notif = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        });
        let (notif_status, _, _) =
            post_mcp(&client, &endpoint, &origin, session_id.as_deref(), &notif).await?;
        assert!(notif_status.is_success());

        Ok(Self {
            client,
            endpoint,
            origin,
            session_id,
            next_id: 2,
        })
    }

    async fn call_tool(
        &mut self,
        name: &str,
        arguments: Value,
    ) -> Result<Value, Box<dyn std::error::Error>> {
        let id = self.next_id;
        self.next_id += 1;
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments
            }
        });
        let (status, _, body) = post_mcp(
            &self.client,
            &self.endpoint,
            &self.origin,
            self.session_id.as_deref(),
            &req,
        )
        .await?;
        assert_eq!(status, StatusCode::OK);
        let json = body.ok_or("tools/call returned empty body")?;
        Ok(json["result"].clone())
    }
}

fn spawn_mock_server(
) -> Result<(BrowserHandle, std::thread::JoinHandle<()>), Box<dyn std::error::Error>> {
    Ok(EngineActor::spawn_thread(
        DEFAULT_ENGINE_CHANNEL_CAPACITY,
        MockEngine::new,
    )?)
}

#[tokio::test]
async fn slice1_status_and_tab_lifecycle_handlers() -> Result<(), Box<dyn std::error::Error>> {
    let (handle, _actor_join) = spawn_mock_server()?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    // browser_status
    let status = mcp.call_tool("browser_status", json!({})).await?;
    assert_eq!(status["isError"], false);
    assert_eq!(status["structuredContent"]["ready"], true);
    assert_eq!(status["structuredContent"]["engine"]["name"], "mock");
    assert!(status["structuredContent"]["capabilities"].is_array());

    // tabs_list initially empty
    let list = mcp.call_tool("tabs_list", json!({})).await?;
    assert_eq!(list["isError"], false);
    assert_eq!(list["structuredContent"]["tabs"], json!([]));

    // tabs_open with disallowed scheme -> INVALID_ARGUMENT
    let bad_open = mcp
        .call_tool("tabs_open", json!({ "url": "file:///etc/passwd" }))
        .await?;
    assert_eq!(bad_open["isError"], true);
    assert_eq!(bad_open["structuredContent"]["code"], "INVALID_ARGUMENT");

    // tabs_open with valid URL
    let opened = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com" }))
        .await?;
    assert_eq!(opened["isError"], false);
    let tab_id = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();
    assert!(tab_id.starts_with("tab_"));
    assert_eq!(opened["structuredContent"]["url"], "https://example.com/");

    // tabs_list shows 1 tab
    let list = mcp.call_tool("tabs_list", json!({})).await?;
    assert_eq!(
        list["structuredContent"]["tabs"].as_array().map(Vec::len),
        Some(1)
    );

    // tabs_close succeeds, second close returns TAB_NOT_FOUND
    let closed = mcp
        .call_tool("tabs_close", json!({ "tab_id": tab_id }))
        .await?;
    assert_eq!(closed["isError"], false);

    let closed_again = mcp
        .call_tool("tabs_close", json!({ "tab_id": tab_id }))
        .await?;
    assert_eq!(closed_again["isError"], true);
    assert_eq!(closed_again["structuredContent"]["code"], "TAB_NOT_FOUND");

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn slice2_navigation_handlers_success_and_errors() -> Result<(), Box<dyn std::error::Error>> {
    let (handle, _actor_join) = spawn_mock_server()?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let opened = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com/start" }))
        .await?;
    let tab_id = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();

    // page_navigate success
    let nav = mcp
        .call_tool(
            "page_navigate",
            json!({ "tab_id": tab_id, "url": "https://example.com/next" }),
        )
        .await?;
    assert_eq!(nav["isError"], false);
    assert_eq!(nav["structuredContent"]["url"], "https://example.com/next");
    assert_eq!(nav["structuredContent"]["navigated"], true);
    let rev_after_nav = nav["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("missing revision")?;
    assert!(rev_after_nav >= 2);

    // page_back success
    let back = mcp
        .call_tool("page_back", json!({ "tab_id": tab_id }))
        .await?;
    assert_eq!(back["isError"], false);
    assert_eq!(
        back["structuredContent"]["url"],
        "https://example.com/start"
    );
    assert_eq!(back["structuredContent"]["navigated"], true);

    // page_back at beginning of history -> navigated: false
    let back_noop = mcp
        .call_tool("page_back", json!({ "tab_id": tab_id }))
        .await?;
    assert_eq!(back_noop["isError"], false);
    assert_eq!(back_noop["structuredContent"]["navigated"], false);

    // page_forward success
    let fwd = mcp
        .call_tool("page_forward", json!({ "tab_id": tab_id }))
        .await?;
    assert_eq!(fwd["isError"], false);
    assert_eq!(fwd["structuredContent"]["url"], "https://example.com/next");
    assert_eq!(fwd["structuredContent"]["navigated"], true);

    // page_reload success
    let reload = mcp
        .call_tool("page_reload", json!({ "tab_id": tab_id }))
        .await?;
    assert_eq!(reload["isError"], false);
    assert_eq!(reload["structuredContent"]["navigated"], true);

    // Error paths: INVALID_ARGUMENT (bad scheme, bad tab_id)
    let bad_scheme = mcp
        .call_tool(
            "page_navigate",
            json!({ "tab_id": tab_id, "url": "javascript:alert(1)" }),
        )
        .await?;
    assert_eq!(bad_scheme["isError"], true);
    assert_eq!(bad_scheme["structuredContent"]["code"], "INVALID_ARGUMENT");

    let bad_tab = mcp
        .call_tool(
            "page_navigate",
            json!({ "tab_id": "not_a_tab", "url": "https://example.com" }),
        )
        .await?;
    assert_eq!(bad_tab["isError"], true);
    assert_eq!(bad_tab["structuredContent"]["code"], "INVALID_ARGUMENT");

    // Error path: TAB_NOT_FOUND
    let missing_tab = mcp
        .call_tool("page_reload", json!({ "tab_id": "tab_0000000000000000" }))
        .await?;
    assert_eq!(missing_tab["isError"], true);
    assert_eq!(missing_tab["structuredContent"]["code"], "TAB_NOT_FOUND");

    server.shutdown().await;

    // Error path: UNSUPPORTED_CAPABILITY
    let caps = EngineCapabilities::declare([Capability::Tabs]);
    let (no_nav_handle, _no_nav_join) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, move || {
            MockEngine::with_capabilities(caps)
        })?;
    let no_nav_server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), no_nav_handle).await?;
    let mut no_nav_mcp = McpTestClient::connect(&no_nav_server).await?;
    let opened = no_nav_mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com" }))
        .await?;
    let no_nav_tab = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();
    let unsup = no_nav_mcp
        .call_tool(
            "page_navigate",
            json!({ "tab_id": no_nav_tab, "url": "https://example.com/2" }),
        )
        .await?;
    assert_eq!(unsup["isError"], true);
    assert_eq!(unsup["structuredContent"]["code"], "UNSUPPORTED_CAPABILITY");

    no_nav_server.shutdown().await;
    Ok(())
}

fn sample_raw_snapshot() -> RawSnapshot {
    RawSnapshot {
        url: "https://example.com/form".to_owned(),
        title: "Login Form".to_owned(),
        elements: vec![
            RawBridgeElement {
                bridge_id: "b1".to_owned(),
                role: "textbox".to_owned(),
                name: Some("Username".to_owned()),
                text: None,
                visible: true,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: false,
                input_type: Some("text".to_owned()),
                value: Some("alice".to_owned()),
            },
            RawBridgeElement {
                bridge_id: "b2".to_owned(),
                role: "textbox".to_owned(),
                name: Some("Password".to_owned()),
                text: None,
                visible: true,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: true,
                input_type: Some("password".to_owned()),
                value: Some("super-secret-password".to_owned()),
            },
            RawBridgeElement {
                bridge_id: "b3".to_owned(),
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
            },
        ],
        truncated: false,
        warnings: Vec::new(),
    }
}

#[tokio::test]
async fn slice3_snapshot_interaction_wait_and_screenshot_handlers(
) -> Result<(), Box<dyn std::error::Error>> {
    let (handle, _actor_join) = EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, || {
        let mut engine = MockEngine::new();
        let tab = engine.create_tab(Some("https://example.com/form")).ok();
        if let Some(t) = tab {
            let _ = engine.set_tab_snapshot(t.tab_id, sample_raw_snapshot());
        }
        engine
    })?;
    // Create a tab through the handle so BrowserHandle's TabRegistry knows about it,
    // or better: seed snapshot via a wrapper engine that populates snapshot on navigate/create.
    let _ = handle;

    // Use a small wrapper around MockEngine that injects sample_raw_snapshot on create_tab.
    struct SeededMockEngine(MockEngine);
    impl BrowserEngine for SeededMockEngine {
        fn capabilities(&self) -> EngineCapabilities {
            self.0.capabilities()
        }
        fn engine_info(&self) -> EngineInfo {
            self.0.engine_info()
        }
        fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
            let state = self.0.create_tab(initial_url)?;
            self.0
                .set_tab_snapshot(state.tab_id, sample_raw_snapshot())?;
            self.0.tab_state(state.tab_id)
        }
        fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
            self.0.close_tab(tab_id)
        }
        fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
            self.0.focus_tab(tab_id)
        }
        fn list_tabs(&self) -> Result<Vec<TabState>, BrowserError> {
            self.0.list_tabs()
        }
        fn navigate(
            &mut self,
            tab_id: TabId,
            url: &str,
        ) -> Result<NavigationOutcome, BrowserError> {
            self.0.navigate(tab_id, url)
        }
        fn reload(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
            self.0.reload(tab_id)
        }
        fn go_back(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
            self.0.go_back(tab_id)
        }
        fn go_forward(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
            self.0.go_forward(tab_id)
        }
        fn tab_state(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
            self.0.tab_state(tab_id)
        }
        fn eval_bridge(
            &mut self,
            tab_id: TabId,
            request: &BridgeRequest,
        ) -> Result<BridgeResponse, BrowserError> {
            self.0.eval_bridge(tab_id, request)
        }
        fn capture_snapshot(
            &mut self,
            tab_id: TabId,
            options: &SnapshotRequest,
        ) -> Result<RawSnapshot, BrowserError> {
            self.0.capture_snapshot(tab_id, options)
        }
        fn click(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.click(tab_id, element_id)
        }
        fn type_text(
            &mut self,
            tab_id: TabId,
            request: &TypeRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.type_text(tab_id, request)
        }
        fn scroll(
            &mut self,
            tab_id: TabId,
            request: &ScrollRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.scroll(tab_id, request)
        }
        fn select(
            &mut self,
            tab_id: TabId,
            request: &SelectRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.select(tab_id, request)
        }
        fn wait(
            &mut self,
            tab_id: TabId,
            request: &WaitRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.wait(tab_id, request)
        }
        fn capture_screenshot(
            &mut self,
            tab_id: TabId,
            options: &ScreenshotOptions,
        ) -> Result<ScreenshotData, BrowserError> {
            self.0.capture_screenshot(tab_id, options)
        }

        fn resize_window(
            &mut self,
            width: u32,
            height: u32,
        ) -> Result<browser_engine::WindowSize, BrowserError> {
            self.0.resize_window(width, height)
        }
    }

    let (handle, _actor_join) = EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, || {
        SeededMockEngine(MockEngine::new())
    })?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let opened = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com/form" }))
        .await?;
    let tab_id = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();

    // 1. page_snapshot success + password value masked
    let snap = mcp
        .call_tool(
            "page_snapshot",
            json!({ "tab_id": tab_id, "include_non_interactive": false, "max_elements": 100 }),
        )
        .await?;
    assert_eq!(snap["isError"], false);
    let rev = snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("missing document_revision")?;
    let elements = snap["structuredContent"]["elements"]
        .as_array()
        .ok_or("missing elements")?;
    assert_eq!(elements.len(), 3);
    assert!(elements[1]["sensitive"].as_bool().unwrap_or(false));
    assert!(elements[1].get("value").is_none());
    let text_el = elements[0]["element_id"]
        .as_str()
        .ok_or("missing element_id")?
        .to_owned();
    let btn_el = elements[2]["element_id"]
        .as_str()
        .ok_or("missing element_id")?
        .to_owned();

    // page_snapshot bounds: 0 -> INVALID_ARGUMENT, 2001 -> RESOURCE_LIMIT
    let snap_zero = mcp
        .call_tool(
            "page_snapshot",
            json!({ "tab_id": tab_id, "max_elements": 0 }),
        )
        .await?;
    assert_eq!(snap_zero["structuredContent"]["code"], "INVALID_ARGUMENT");
    let snap_over = mcp
        .call_tool(
            "page_snapshot",
            json!({ "tab_id": tab_id, "max_elements": 2001 }),
        )
        .await?;
    assert_eq!(snap_over["structuredContent"]["code"], "RESOURCE_LIMIT");

    // 2. page_type success
    let typed = mcp
        .call_tool(
            "page_type",
            json!({
                "tab_id": tab_id,
                "element_id": text_el,
                "text": "hello-world",
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(typed["isError"], false);
    assert_eq!(typed["structuredContent"]["performed"], true);
    assert_eq!(typed["structuredContent"]["dom_changed"], true);

    // 3. page_click success
    let clicked = mcp
        .call_tool(
            "page_click",
            json!({
                "tab_id": tab_id,
                "element_id": btn_el,
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(clicked["isError"], false);
    assert_eq!(clicked["structuredContent"]["performed"], true);

    // page_click unknown element_id -> ELEMENT_NOT_FOUND
    let missing_el = mcp
        .call_tool(
            "page_click",
            json!({
                "tab_id": tab_id,
                "element_id": "el_0000000000000000",
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(missing_el["isError"], true);
    assert_eq!(missing_el["structuredContent"]["code"], "ELEMENT_NOT_FOUND");

    // page_click invalid revision 0 -> INVALID_ARGUMENT
    let zero_rev = mcp
        .call_tool(
            "page_click",
            json!({
                "tab_id": tab_id,
                "element_id": btn_el,
                "expected_revision": 0
            }),
        )
        .await?;
    assert_eq!(zero_rev["structuredContent"]["code"], "INVALID_ARGUMENT");

    // 4. page_scroll success + bounds
    let scrolled = mcp
        .call_tool(
            "page_scroll",
            json!({ "tab_id": tab_id, "direction": "down", "amount": 600 }),
        )
        .await?;
    assert_eq!(scrolled["isError"], false);
    assert_eq!(scrolled["structuredContent"]["performed"], true);

    let bad_scroll = mcp
        .call_tool(
            "page_scroll",
            json!({ "tab_id": tab_id, "direction": "down", "amount": 10001 }),
        )
        .await?;
    assert_eq!(bad_scroll["structuredContent"]["code"], "INVALID_ARGUMENT");

    // 5. page_wait success (dom_ready, navigation_complete, element_visible) + errors
    let wait_dom = mcp
        .call_tool(
            "page_wait",
            json!({ "tab_id": tab_id, "condition": "dom_ready" }),
        )
        .await?;
    assert_eq!(wait_dom["isError"], false);
    assert_eq!(wait_dom["structuredContent"]["performed"], true);

    let wait_el = mcp
        .call_tool(
            "page_wait",
            json!({
                "tab_id": tab_id,
                "condition": "element_visible",
                "element_id": btn_el,
                "timeout_ms": 5000
            }),
        )
        .await?;
    assert_eq!(wait_el["isError"], false);

    let wait_missing_el_arg = mcp
        .call_tool(
            "page_wait",
            json!({ "tab_id": tab_id, "condition": "element_visible" }),
        )
        .await?;
    assert_eq!(
        wait_missing_el_arg["structuredContent"]["code"],
        "INVALID_ARGUMENT"
    );

    let wait_unknown_el = mcp
        .call_tool(
            "page_wait",
            json!({
                "tab_id": tab_id,
                "condition": "element_visible",
                "element_id": "el_0000000000000000"
            }),
        )
        .await?;
    assert_eq!(
        wait_unknown_el["structuredContent"]["code"],
        "ELEMENT_NOT_FOUND"
    );

    // 6. page_screenshot (png default + jpeg + invalid format)
    let shot_png = mcp
        .call_tool("page_screenshot", json!({ "tab_id": tab_id }))
        .await?;
    assert_eq!(shot_png["isError"], false);
    assert_eq!(shot_png["content"][0]["type"], "image");
    assert_eq!(shot_png["content"][0]["mimeType"], "image/png");
    assert!(!shot_png["content"][0]["data"]
        .as_str()
        .unwrap_or("")
        .is_empty());

    let shot_jpeg = mcp
        .call_tool(
            "page_screenshot",
            json!({ "tab_id": tab_id, "format": "jpeg" }),
        )
        .await?;
    assert_eq!(shot_jpeg["isError"], false);
    assert_eq!(shot_jpeg["content"][0]["mimeType"], "image/jpeg");

    let bad_shot = mcp
        .call_tool(
            "page_screenshot",
            json!({ "tab_id": tab_id, "format": "webp" }),
        )
        .await?;
    assert_eq!(bad_shot["structuredContent"]["code"], "INVALID_ARGUMENT");

    // 7. Navigation invalidates element IDs -> STALE_ELEMENT on click & type
    let _ = mcp
        .call_tool(
            "page_navigate",
            json!({ "tab_id": tab_id, "url": "https://example.com/after" }),
        )
        .await?;
    let stale_click = mcp
        .call_tool(
            "page_click",
            json!({
                "tab_id": tab_id,
                "element_id": btn_el,
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(stale_click["isError"], true);
    assert_eq!(stale_click["structuredContent"]["code"], "STALE_ELEMENT");

    let stale_type = mcp
        .call_tool(
            "page_type",
            json!({
                "tab_id": tab_id,
                "element_id": text_el,
                "text": "x",
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(stale_type["isError"], true);
    assert_eq!(stale_type["structuredContent"]["code"], "STALE_ELEMENT");

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn slice3_per_tab_serialization_timeout_and_engine_errors(
) -> Result<(), Box<dyn std::error::Error>> {
    struct FaultyEngine {
        inner: MockEngine,
        delay_nav: Duration,
    }

    impl BrowserEngine for FaultyEngine {
        fn capabilities(&self) -> EngineCapabilities {
            self.inner.capabilities()
        }
        fn engine_info(&self) -> EngineInfo {
            self.inner.engine_info()
        }
        fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
            let state = self.inner.create_tab(initial_url)?;
            self.inner
                .set_tab_snapshot(state.tab_id, sample_raw_snapshot())?;
            self.inner.tab_state(state.tab_id)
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
        fn navigate(
            &mut self,
            tab_id: TabId,
            url: &str,
        ) -> Result<NavigationOutcome, BrowserError> {
            if !self.delay_nav.is_zero() {
                std::thread::sleep(self.delay_nav);
            }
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
        fn click(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.click(tab_id, element_id)
        }
        fn type_text(
            &mut self,
            _tab_id: TabId,
            _request: &TypeRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            Err(BrowserError::PermissionDenied {
                action: "page_type".to_owned(),
            })
        }
        fn scroll(
            &mut self,
            tab_id: TabId,
            _request: &ScrollRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            Err(BrowserError::NavigationInProgress { tab_id })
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
            _tab_id: TabId,
            _request: &WaitRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            Err(BrowserError::EngineError {
                detail: "simulated bridge crash".to_owned(),
            })
        }
        fn capture_screenshot(
            &mut self,
            tab_id: TabId,
            options: &ScreenshotOptions,
        ) -> Result<ScreenshotData, BrowserError> {
            self.inner.capture_screenshot(tab_id, options)
        }

        fn resize_window(
            &mut self,
            width: u32,
            height: u32,
        ) -> Result<browser_engine::WindowSize, BrowserError> {
            self.inner.resize_window(width, height)
        }
    }

    let (handle, _join) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, || FaultyEngine {
            inner: MockEngine::new(),
            delay_nav: Duration::from_millis(80),
        })?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle.clone())
            .await?;
    let mut mcp1 = McpTestClient::connect(&server).await?;
    let mut mcp2 = McpTestClient::connect(&server).await?;

    let opened = mcp1
        .call_tool("tabs_open", json!({ "url": "https://example.com/start" }))
        .await?;
    let tab_id = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();
    let snap = mcp1
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let rev = snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("missing rev")?;
    let el_id = snap["structuredContent"]["elements"][0]["element_id"]
        .as_str()
        .ok_or("missing el_id")?
        .to_owned();

    // Error mappings: PERMISSION_DENIED, NAVIGATION_IN_PROGRESS, ENGINE_ERROR
    let perm = mcp1
        .call_tool(
            "page_type",
            json!({
                "tab_id": tab_id,
                "element_id": el_id,
                "text": "secret",
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(perm["structuredContent"]["code"], "PERMISSION_DENIED");

    let nav_busy = mcp1
        .call_tool(
            "page_scroll",
            json!({ "tab_id": tab_id, "direction": "down", "amount": 100 }),
        )
        .await?;
    assert_eq!(
        nav_busy["structuredContent"]["code"],
        "NAVIGATION_IN_PROGRESS"
    );

    let eng_err = mcp1
        .call_tool(
            "page_wait",
            json!({ "tab_id": tab_id, "condition": "dom_ready" }),
        )
        .await?;
    assert_eq!(eng_err["structuredContent"]["code"], "ENGINE_ERROR");

    // Per-tab serialization + revision re-validation at execution time:
    // Start navigation (takes 80ms) and concurrently dispatch page_click with old `rev`.
    // Navigation commits first on the tab queue; click re-validates revision and returns STALE_ELEMENT.
    let nav_fut = mcp1.call_tool(
        "page_navigate",
        json!({ "tab_id": tab_id, "url": "https://example.com/moved" }),
    );
    let click_fut = async {
        tokio::time::sleep(Duration::from_millis(10)).await;
        mcp2.call_tool(
            "page_click",
            json!({
                "tab_id": tab_id,
                "element_id": el_id,
                "expected_revision": rev
            }),
        )
        .await
    };
    let (nav_res, click_res) = tokio::join!(nav_fut, click_fut);
    assert_eq!(nav_res?["isError"], false);
    let click_json = click_res?;
    assert_eq!(click_json["isError"], true);
    assert_eq!(click_json["structuredContent"]["code"], "STALE_ELEMENT");

    server.shutdown().await;

    // TIMEOUT path via short command timeout on BrowserHandle
    let short_handle = handle.with_timeout(Duration::from_millis(20))?;
    let timeout_server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), short_handle).await?;
    let mut timeout_mcp = McpTestClient::connect(&timeout_server).await?;
    let timed_out = timeout_mcp
        .call_tool(
            "page_navigate",
            json!({ "tab_id": tab_id, "url": "https://example.com/slow" }),
        )
        .await?;
    assert_eq!(timed_out["isError"], true);
    assert_eq!(timed_out["structuredContent"]["code"], "TIMEOUT");

    timeout_server.shutdown().await;

    // Unattached server (bind_loopback) returns ENGINE_ERROR on tool calls
    let unattached = McpServerHandle::bind_loopback(McpServerConfig::new(TEST_TOKEN)).await?;
    let mut unattached_mcp = McpTestClient::connect(&unattached).await?;
    let no_engine = unattached_mcp
        .call_tool("browser_status", json!({}))
        .await?;
    assert_eq!(no_engine["isError"], true);
    assert_eq!(no_engine["structuredContent"]["code"], "ENGINE_ERROR");

    unattached.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn browser_resize_enforces_minimum_320x480_and_resizes_window(
) -> Result<(), Box<dyn std::error::Error>> {
    let (handle, _actor_join) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, MockEngine::new)?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    // Exact minimum 320x480 succeeds.
    let min_res = mcp
        .call_tool("browser_resize", json!({ "width": 320, "height": 480 }))
        .await?;
    assert_ne!(min_res["isError"], true);
    assert_eq!(min_res["structuredContent"]["width"], 320);
    assert_eq!(min_res["structuredContent"]["height"], 480);

    // Larger valid size succeeds.
    let hd_res = mcp
        .call_tool("browser_resize", json!({ "width": 1440, "height": 900 }))
        .await?;
    assert_ne!(hd_res["isError"], true);
    assert_eq!(hd_res["structuredContent"]["width"], 1440);
    assert_eq!(hd_res["structuredContent"]["height"], 900);

    // Below minimum width (< 320) or height (< 480) is rejected.
    let small_w = mcp
        .call_tool("browser_resize", json!({ "width": 319, "height": 480 }))
        .await?;
    assert_eq!(small_w["isError"], true);
    assert_eq!(small_w["structuredContent"]["code"], "INVALID_ARGUMENT");

    let small_h = mcp
        .call_tool("browser_resize", json!({ "width": 320, "height": 479 }))
        .await?;
    assert_eq!(small_h["isError"], true);
    assert_eq!(small_h["structuredContent"]["code"], "INVALID_ARGUMENT");

    // Unknown fields are rejected.
    let extra = mcp
        .call_tool(
            "browser_resize",
            json!({ "width": 800, "height": 600, "extra": true }),
        )
        .await?;
    assert_eq!(extra["isError"], true);
    assert_eq!(extra["structuredContent"]["code"], "INVALID_ARGUMENT");

    server.shutdown().await;
    Ok(())
}
