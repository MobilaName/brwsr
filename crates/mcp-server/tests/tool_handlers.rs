use std::time::Duration;

use browser_core::{BrowserHandle, EngineActor, DEFAULT_ENGINE_CHANNEL_CAPACITY};
use browser_domain::{BrowserError, Capability, EngineCapabilities, TabId};
use browser_engine::{
    BrowserEngine, EngineInfo, MockEngine, NavigationOutcome, ScreenshotData, ScreenshotOptions,
    SelectRequest, TabState,
};
use mcp_server::{McpServerConfig, McpServerHandle};
use page_bridge::{
    ActionOutcome, BridgeRequest, BridgeResponse, RawBridgeElement, RawReadResult, RawSnapshot,
    ReadRequest, ScrollRequest, SnapshotRequest, TypeRequest, WaitRequest,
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
    assert_eq!(
        status["structuredContent"]["app_version"],
        env!("CARGO_PKG_VERSION")
    );
    assert!(!status["structuredContent"]["git_sha"]
        .as_str()
        .unwrap_or("")
        .is_empty());
    assert!(!status["structuredContent"]["build_time"]
        .as_str()
        .unwrap_or("")
        .is_empty());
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
                frame_id: None,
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
                frame_id: None,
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
                frame_id: None,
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
        fn resize_window(
            &mut self,
            width: u32,
            height: u32,
        ) -> Result<browser_engine::WindowSize, BrowserError> {
            self.0.resize_window(width, height)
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
        fn read_page(
            &mut self,
            tab_id: TabId,
            options: &ReadRequest,
        ) -> Result<RawReadResult, BrowserError> {
            self.0.read_page(tab_id, options)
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
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.drag(tab_id, request)
        }
        fn type_text(
            &mut self,
            tab_id: TabId,
            request: &TypeRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.type_text(tab_id, request)
        }
        fn press_key(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::PressKeyRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.press_key(tab_id, request)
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

        fn respond_dialog(
            &mut self,
            tab_id: TabId,
            response: &browser_domain::DialogResponse,
        ) -> Result<(), BrowserError> {
            self.0.respond_dialog(tab_id, response)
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

    // 3a. page_hover success, ELEMENT_NOT_FOUND, INVALID_ARGUMENT, STALE_ELEMENT
    let hovered = mcp
        .call_tool(
            "page_hover",
            json!({
                "tab_id": tab_id,
                "element_id": btn_el,
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(hovered["isError"], false);
    assert_eq!(hovered["structuredContent"]["performed"], true);

    let hover_missing = mcp
        .call_tool(
            "page_hover",
            json!({
                "tab_id": tab_id,
                "element_id": "el_0000000000000000",
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(hover_missing["isError"], true);
    assert_eq!(
        hover_missing["structuredContent"]["code"],
        "ELEMENT_NOT_FOUND"
    );

    let hover_zero_rev = mcp
        .call_tool(
            "page_hover",
            json!({
                "tab_id": tab_id,
                "element_id": btn_el,
                "expected_revision": 0
            }),
        )
        .await?;
    assert_eq!(
        hover_zero_rev["structuredContent"]["code"],
        "INVALID_ARGUMENT"
    );

    let hover_stale = mcp
        .call_tool(
            "page_hover",
            json!({
                "tab_id": tab_id,
                "element_id": btn_el,
                "expected_revision": rev + 1
            }),
        )
        .await?;
    assert_eq!(hover_stale["isError"], true);
    assert_eq!(hover_stale["structuredContent"]["code"], "STALE_ELEMENT");

    // 3b. page_press_key with element_id + modifiers
    let pressed = mcp
        .call_tool(
            "page_press_key",
            json!({
                "tab_id": tab_id,
                "key": "Enter",
                "modifiers": ["Meta"],
                "element_id": btn_el,
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(pressed["isError"], false);
    assert_eq!(pressed["structuredContent"]["performed"], true);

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

    // 5b. Extended page_wait conditions (text_present, text_gone, url_matches, element_enabled, network_idle)
    for (label, args) in [
        (
            "text_present",
            json!({ "tab_id": tab_id, "condition": "text_present", "text": "Submit" }),
        ),
        (
            "text_gone",
            json!({ "tab_id": tab_id, "condition": "text_gone", "text": "Loading..." }),
        ),
        (
            "url_matches",
            json!({ "tab_id": tab_id, "condition": "url_matches", "pattern": "example.com" }),
        ),
        (
            "element_enabled",
            json!({ "tab_id": tab_id, "condition": "element_enabled", "element_id": btn_el }),
        ),
        (
            "network_idle default",
            json!({ "tab_id": tab_id, "condition": "network_idle" }),
        ),
        (
            "network_idle explicit",
            json!({ "tab_id": tab_id, "condition": "network_idle", "idle_ms": 250, "timeout_ms": 3000 }),
        ),
    ] {
        let res = mcp.call_tool("page_wait", args).await?;
        assert_eq!(res["isError"], false, "{label} should succeed: {res}");
        assert_eq!(res["structuredContent"]["performed"], true);
    }

    // Extended page_wait timeout paths
    for (label, args) in [
        (
            "text_present timeout",
            json!({ "tab_id": tab_id, "condition": "text_present", "text": "NeverAppears", "timeout_ms": 50 }),
        ),
        (
            "text_gone timeout",
            json!({ "tab_id": tab_id, "condition": "text_gone", "text": "Submit", "timeout_ms": 50 }),
        ),
        (
            "url_matches timeout",
            json!({ "tab_id": tab_id, "condition": "url_matches", "pattern": "/nope", "timeout_ms": 50 }),
        ),
    ] {
        let res = mcp.call_tool("page_wait", args).await?;
        assert_eq!(
            res["structuredContent"]["code"], "TIMEOUT",
            "{label}: {res}"
        );
    }

    // Extended page_wait validation & element_not_found errors
    for (label, args, expected_code) in [
        (
            "text_present missing text",
            json!({ "tab_id": tab_id, "condition": "text_present" }),
            "INVALID_ARGUMENT",
        ),
        (
            "text_gone missing text",
            json!({ "tab_id": tab_id, "condition": "text_gone" }),
            "INVALID_ARGUMENT",
        ),
        (
            "url_matches missing pattern",
            json!({ "tab_id": tab_id, "condition": "url_matches" }),
            "INVALID_ARGUMENT",
        ),
        (
            "element_enabled missing element_id",
            json!({ "tab_id": tab_id, "condition": "element_enabled" }),
            "INVALID_ARGUMENT",
        ),
        (
            "element_enabled unknown element_id",
            json!({ "tab_id": tab_id, "condition": "element_enabled", "element_id": "el_0000000000000000" }),
            "ELEMENT_NOT_FOUND",
        ),
        (
            "network_idle too small",
            json!({ "tab_id": tab_id, "condition": "network_idle", "idle_ms": 50 }),
            "INVALID_ARGUMENT",
        ),
        (
            "network_idle too large",
            json!({ "tab_id": tab_id, "condition": "network_idle", "idle_ms": 5001 }),
            "RESOURCE_LIMIT",
        ),
    ] {
        let res = mcp.call_tool("page_wait", args).await?;
        assert_eq!(
            res["structuredContent"]["code"], expected_code,
            "{label}: {res}"
        );
    }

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

    // 6b. page_screenshot with element_id + expected_revision, full_page, and mutual exclusion
    let shot_el = mcp
        .call_tool(
            "page_screenshot",
            json!({
                "tab_id": tab_id,
                "element_id": btn_el,
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(shot_el["isError"], false);
    assert_eq!(shot_el["content"][0]["type"], "image");
    assert_eq!(shot_el["content"][0]["mimeType"], "image/png");

    let shot_full = mcp
        .call_tool(
            "page_screenshot",
            json!({ "tab_id": tab_id, "full_page": true }),
        )
        .await?;
    assert_eq!(shot_full["isError"], false);
    assert_eq!(shot_full["content"][0]["type"], "image");

    let shot_both = mcp
        .call_tool(
            "page_screenshot",
            json!({
                "tab_id": tab_id,
                "element_id": btn_el,
                "expected_revision": rev,
                "full_page": true
            }),
        )
        .await?;
    assert_eq!(shot_both["isError"], true);
    assert_eq!(shot_both["structuredContent"]["code"], "INVALID_ARGUMENT");

    let shot_missing_rev = mcp
        .call_tool(
            "page_screenshot",
            json!({
                "tab_id": tab_id,
                "element_id": btn_el
            }),
        )
        .await?;
    assert_eq!(shot_missing_rev["isError"], true);
    assert_eq!(
        shot_missing_rev["structuredContent"]["code"],
        "INVALID_ARGUMENT"
    );

    // 6c. page_screenshot with annotate: true returns image + annotation metadata matching snapshot
    let shot_annotated = mcp
        .call_tool(
            "page_screenshot",
            json!({ "tab_id": tab_id, "annotate": true }),
        )
        .await?;
    assert_eq!(shot_annotated["isError"], false);
    assert_eq!(shot_annotated["content"][0]["type"], "image");
    assert_eq!(shot_annotated["content"][1]["type"], "text");
    let meta: Value = serde_json::from_str(
        shot_annotated["content"][1]["text"]
            .as_str()
            .ok_or("annotation metadata text")?,
    )?;
    assert_eq!(meta["document_revision"], rev);
    let annotations = meta["annotations"].as_array().ok_or("annotations array")?;
    assert!(!annotations.is_empty());
    assert!(
        annotations.iter().any(|a| a["element_id"] == btn_el),
        "expected btn_el {btn_el} in annotations: {annotations:?}"
    );

    let shot_annotate_full = mcp
        .call_tool(
            "page_screenshot",
            json!({ "tab_id": tab_id, "annotate": true, "full_page": true }),
        )
        .await?;
    assert_eq!(shot_annotate_full["isError"], true);
    assert_eq!(
        shot_annotate_full["structuredContent"]["code"],
        "INVALID_ARGUMENT"
    );

    let shot_annotate_el = mcp
        .call_tool(
            "page_screenshot",
            json!({
                "tab_id": tab_id,
                "annotate": true,
                "element_id": btn_el,
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(shot_annotate_el["isError"], true);
    assert_eq!(
        shot_annotate_el["structuredContent"]["code"],
        "INVALID_ARGUMENT"
    );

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

        fn read_page(
            &mut self,
            tab_id: TabId,
            options: &ReadRequest,
        ) -> Result<RawReadResult, BrowserError> {
            self.inner.read_page(tab_id, options)
        }
        fn click(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.click(tab_id, element_id)
        }
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.drag(tab_id, request)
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
        fn press_key(
            &mut self,
            _tab_id: TabId,
            _request: &page_bridge::PressKeyRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            Err(BrowserError::PermissionDenied {
                action: "page_press_key".to_owned(),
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

        fn respond_dialog(
            &mut self,
            tab_id: TabId,
            response: &browser_domain::DialogResponse,
        ) -> Result<(), BrowserError> {
            self.inner.respond_dialog(tab_id, response)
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

#[tokio::test]
async fn credential_management_tools_save_list_update_without_leaking_secrets(
) -> Result<(), Box<dyn std::error::Error>> {
    use credentials::{CredentialService, MemoryStore};
    use persistence::Db;
    use std::sync::Arc;

    let store = Arc::new(MemoryStore::default());
    let svc = Arc::new(CredentialService::new(Db::open_in_memory()?, store));
    let mut cfg = McpServerConfig::new(TEST_TOKEN);
    cfg.credentials = Some(svc);

    let (handle, _actor_join) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, MockEngine::new)?;
    let server = McpServerHandle::bind_with_browser(cfg, handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let saved = mcp
        .call_tool(
            "credential_save",
            json!({
                "domain": "Example.com",
                "allowed_domains": ["sso.example.net"],
                "username": "alice@example.com",
                "label": "work",
                "password": "super-secret-password-1",
                "totp_secret": "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
            }),
        )
        .await?;
    assert_ne!(saved["isError"], true);
    let entry_id = saved["structuredContent"]["entry_id"]
        .as_str()
        .ok_or("missing entry_id")?
        .to_owned();
    assert!(!saved.to_string().contains("super-secret-password-1"));
    assert!(!saved.to_string().contains("GEZDGNBVGY3TQOJQ"));

    let listed = mcp
        .call_tool("credential_list", json!({ "domain": "example.com" }))
        .await?;
    assert_ne!(listed["isError"], true);
    let entries = listed["structuredContent"]["credentials"]
        .as_array()
        .ok_or("missing credentials array")?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["entry_id"], entry_id);
    assert_eq!(entries[0]["domain"], "example.com");
    assert_eq!(entries[0]["allowed_domains"], json!(["sso.example.net"]));
    assert_eq!(entries[0]["username"], "alice@example.com");
    assert_eq!(entries[0]["label"], "work");
    assert_eq!(entries[0]["has_password"], true);
    assert_eq!(entries[0]["has_totp"], true);
    assert!(!listed.to_string().contains("super-secret-password-1"));
    assert!(!listed.to_string().contains("GEZDGNBVGY3TQOJQ"));

    let updated = mcp
        .call_tool(
            "credential_update",
            json!({
                "entry_id": entry_id,
                "label": "personal",
                "generate_password": true
            }),
        )
        .await?;
    assert_ne!(updated["isError"], true);
    assert_eq!(updated["structuredContent"]["ok"], true);
    assert_eq!(updated["structuredContent"]["entry_id"], entry_id);

    let listed_after = mcp.call_tool("credential_list", json!({})).await?;
    assert_eq!(
        listed_after["structuredContent"]["credentials"][0]["label"],
        "personal"
    );

    // Unknown field is rejected.
    let bad = mcp
        .call_tool(
            "credential_save",
            json!({ "domain": "example.com", "unknown": 1 }),
        )
        .await?;
    assert_eq!(bad["isError"], true);
    assert_eq!(bad["structuredContent"]["code"], "INVALID_ARGUMENT");

    // credential_delete is not exposed over MCP.
    let del_req = json!({
        "jsonrpc": "2.0",
        "id": 999,
        "method": "tools/call",
        "params": { "name": "credential_delete", "arguments": { "entry_id": entry_id } }
    });
    let (_, _, del_body) = post_mcp(
        &mcp.client,
        &mcp.endpoint,
        &mcp.origin,
        mcp.session_id.as_deref(),
        &del_req,
    )
    .await?;
    assert_eq!(del_body.ok_or("missing body")?["error"]["code"], -32602);

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn credential_fill_types_username_password_otp_and_enforces_origin_and_revision(
) -> Result<(), Box<dyn std::error::Error>> {
    use credentials::{CredentialService, MemoryStore};
    use persistence::Db;
    use std::sync::{Arc, Mutex};

    struct RecordingMockEngine {
        inner: MockEngine,
        typed: Arc<Mutex<Vec<TypeRequest>>>,
    }
    impl BrowserEngine for RecordingMockEngine {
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
            let out = self.inner.navigate(tab_id, url)?;
            self.inner.set_tab_snapshot(tab_id, sample_raw_snapshot())?;
            Ok(out)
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
        fn click(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.click(tab_id, element_id)
        }
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.drag(tab_id, request)
        }
        fn type_text(
            &mut self,
            tab_id: TabId,
            request: &TypeRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.typed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(request.clone());
            self.inner.type_text(tab_id, request)
        }
        fn press_key(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::PressKeyRequest,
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

        fn respond_dialog(
            &mut self,
            tab_id: TabId,
            response: &browser_domain::DialogResponse,
        ) -> Result<(), BrowserError> {
            self.inner.respond_dialog(tab_id, response)
        }
    }

    let typed = Arc::new(Mutex::new(Vec::new()));
    let typed_clone = Arc::clone(&typed);
    let store = Arc::new(MemoryStore::default());
    let svc = Arc::new(CredentialService::new(Db::open_in_memory()?, store));
    let mut cfg = McpServerConfig::new(TEST_TOKEN);
    cfg.credentials = Some(svc);

    let (handle, _actor_join) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, move || {
            RecordingMockEngine {
                inner: MockEngine::new(),
                typed: typed_clone,
            }
        })?;
    let server = McpServerHandle::bind_with_browser(cfg, handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let saved = mcp
        .call_tool(
            "credential_save",
            json!({
                "domain": "example.com",
                "allowed_domains": ["sso.example.net"],
                "username": "alice@example.com",
                "password": "my-secret-password",
                "totp_secret": "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
            }),
        )
        .await?;
    let entry_id = saved["structuredContent"]["entry_id"]
        .as_str()
        .ok_or("missing entry_id")?
        .to_owned();

    let opened = mcp
        .call_tool("tabs_open", json!({ "url": "https://login.example.com/" }))
        .await?;
    let tab_id = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();
    let snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let rev = snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("missing rev")?;
    let elem_id = snap["structuredContent"]["elements"][1]["element_id"]
        .as_str()
        .ok_or("missing input element_id")?
        .to_owned();

    // Fill username, password, otp.
    for kind in ["username", "password", "otp"] {
        let res = mcp
            .call_tool(
                "credential_fill",
                json!({
                    "tab_id": tab_id,
                    "element_id": elem_id,
                    "expected_revision": rev,
                    "kind": kind,
                }),
            )
            .await?;
        assert_ne!(res["isError"], true, "fill {kind} failed: {res}");
        assert_eq!(
            res["structuredContent"],
            json!({ "ok": true, "kind": kind, "entry_id": entry_id })
        );
        assert!(!res.to_string().contains("my-secret-password"));
    }

    {
        let calls = typed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(calls.len(), 3);
        assert!(calls.iter().all(|c| c.clear_first));
        assert_eq!(calls[0].text, "alice@example.com");
        assert_eq!(calls[1].text, "my-secret-password");
        assert_eq!(calls[2].text.len(), 6);
        assert!(calls[2].text.chars().all(|c| c.is_ascii_digit()));
    }

    // Stale revision rejected.
    let stale = mcp
        .call_tool(
            "credential_fill",
            json!({
                "tab_id": tab_id,
                "element_id": elem_id,
                "expected_revision": rev + 99,
                "kind": "password",
            }),
        )
        .await?;
    assert_eq!(stale["isError"], true);
    assert_eq!(stale["structuredContent"]["code"], "STALE_ELEMENT");

    // Unknown field rejected.
    let extra = mcp
        .call_tool(
            "credential_fill",
            json!({
                "tab_id": tab_id,
                "element_id": elem_id,
                "expected_revision": rev,
                "kind": "password",
                "extra": 1
            }),
        )
        .await?;
    assert_eq!(extra["isError"], true);
    assert_eq!(extra["structuredContent"]["code"], "INVALID_ARGUMENT");

    // HTTP rejected.
    let http_tab = mcp
        .call_tool("tabs_open", json!({ "url": "http://example.com/" }))
        .await?;
    let http_tid = http_tab["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing http tab_id")?;
    let http_snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": http_tid }))
        .await?;
    let http_rev = http_snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("missing http rev")?;
    let http_elem = http_snap["structuredContent"]["elements"][1]["element_id"]
        .as_str()
        .ok_or("missing http elem")?;
    let http_err = mcp
        .call_tool(
            "credential_fill",
            json!({
                "tab_id": http_tid,
                "element_id": http_elem,
                "expected_revision": http_rev,
                "kind": "password",
            }),
        )
        .await?;
    assert_eq!(http_err["isError"], true);
    assert_eq!(http_err["structuredContent"]["code"], "PERMISSION_DENIED");

    // Domain override mismatch rejected.
    let evil_tab = mcp
        .call_tool("tabs_open", json!({ "url": "https://evil.io/" }))
        .await?;
    let evil_tid = evil_tab["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing evil tab_id")?;
    let evil_snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": evil_tid }))
        .await?;
    let evil_rev = evil_snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("missing evil rev")?;
    let evil_elem = evil_snap["structuredContent"]["elements"][1]["element_id"]
        .as_str()
        .ok_or("missing evil elem")?;
    let mismatch = mcp
        .call_tool(
            "credential_fill",
            json!({
                "tab_id": evil_tid,
                "element_id": evil_elem,
                "expected_revision": evil_rev,
                "kind": "password",
                "domain": "example.com"
            }),
        )
        .await?;
    assert_eq!(mismatch["isError"], true);
    assert_eq!(mismatch["structuredContent"]["code"], "PERMISSION_DENIED");

    // Ambiguity error when >1 matching entry without selector.
    mcp.call_tool(
        "credential_save",
        json!({
            "domain": "example.com",
            "username": "bob@example.com",
            "password": "bob-secret-password"
        }),
    )
    .await?;
    let ambig = mcp
        .call_tool(
            "credential_fill",
            json!({
                "tab_id": tab_id,
                "element_id": elem_id,
                "expected_revision": rev,
                "kind": "password",
            }),
        )
        .await?;
    assert_eq!(ambig["isError"], true);
    assert_eq!(ambig["structuredContent"]["code"], "INVALID_ARGUMENT");
    let msg = ambig["structuredContent"]["message"].as_str().unwrap_or("");
    assert!(msg.contains("alice@example.com") && msg.contains("bob@example.com"));
    assert!(!msg.contains("my-secret-password") && !msg.contains("bob-secret-password"));

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn page_press_key_validates_vocabulary_and_revision() -> Result<(), Box<dyn std::error::Error>>
{
    let (handle, actor) = EngineActor::spawn_thread(32, MockEngine::new)?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let opened = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com" }))
        .await?;
    let tab_id = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?;

    let snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let rev = snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("missing revision")?;

    // Valid key without element_id or modifiers
    let esc = mcp
        .call_tool(
            "page_press_key",
            json!({
                "tab_id": tab_id,
                "key": "Escape",
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(esc["isError"], false);
    assert_eq!(esc["structuredContent"]["performed"], true);

    // Valid modifier chord without element_id
    let chord = mcp
        .call_tool(
            "page_press_key",
            json!({
                "tab_id": tab_id,
                "key": "k",
                "modifiers": ["Meta"],
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(chord["isError"], false);
    assert_eq!(chord["structuredContent"]["performed"], true);

    // Invalid key -> INVALID_ARGUMENT
    let bad_key = mcp
        .call_tool(
            "page_press_key",
            json!({
                "tab_id": tab_id,
                "key": "NotARealKeyName",
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(bad_key["isError"], true);
    assert_eq!(bad_key["structuredContent"]["code"], "INVALID_ARGUMENT");

    // Invalid modifier -> INVALID_ARGUMENT
    let bad_mod = mcp
        .call_tool(
            "page_press_key",
            json!({
                "tab_id": tab_id,
                "key": "Enter",
                "modifiers": ["Hyper"],
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(bad_mod["isError"], true);
    assert_eq!(bad_mod["structuredContent"]["code"], "INVALID_ARGUMENT");

    // Stale revision -> STALE_ELEMENT
    let stale = mcp
        .call_tool(
            "page_press_key",
            json!({
                "tab_id": tab_id,
                "key": "Enter",
                "expected_revision": rev + 1
            }),
        )
        .await?;
    assert_eq!(stale["isError"], true);
    assert_eq!(stale["structuredContent"]["code"], "STALE_ELEMENT");

    server.shutdown().await;
    drop(mcp);
    actor.join().ok();
    Ok(())
}

#[tokio::test]
async fn page_select_option_validates_criteria_and_revision(
) -> Result<(), Box<dyn std::error::Error>> {
    struct SelectMockEngine(MockEngine);
    impl BrowserEngine for SelectMockEngine {
        fn engine_info(&self) -> EngineInfo {
            self.0.engine_info()
        }
        fn resize_window(
            &mut self,
            width: u32,
            height: u32,
        ) -> Result<browser_engine::WindowSize, BrowserError> {
            self.0.resize_window(width, height)
        }
        fn capabilities(&self) -> EngineCapabilities {
            self.0.capabilities()
        }
        fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
            self.0.create_tab(initial_url)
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
        fn read_page(
            &mut self,
            tab_id: TabId,
            options: &ReadRequest,
        ) -> Result<RawReadResult, BrowserError> {
            self.0.read_page(tab_id, options)
        }
        fn capture_snapshot(
            &mut self,
            tab_id: TabId,
            _options: &SnapshotRequest,
        ) -> Result<RawSnapshot, BrowserError> {
            let state = self.0.tab_state(tab_id)?;
            Ok(RawSnapshot {
                url: state.url,
                title: state.title,
                elements: vec![
                    RawBridgeElement {
                        bridge_id: "b_sel".to_owned(),
                        role: "combobox".to_owned(),
                        name: Some("Country".to_owned()),
                        text: None,
                        visible: true,
                        enabled: true,
                        checked: None,
                        selected: None,
                        sensitive: false,
                        input_type: Some("select".to_owned()),
                        value: Some("us".to_owned()),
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
            })
        }
        fn click(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.click(tab_id, element_id)
        }
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.drag(tab_id, request)
        }
        fn type_text(
            &mut self,
            tab_id: TabId,
            request: &TypeRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.type_text(tab_id, request)
        }
        fn press_key(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::PressKeyRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.press_key(tab_id, request)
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
            request.validate()?;
            if request.element_id != "b_sel" {
                return Err(BrowserError::InvalidArgument {
                    message: "element is not a select or listbox".to_owned(),
                });
            }
            if request.value.as_deref() == Some("mars") {
                return Err(BrowserError::InvalidArgument {
                    message: "matching option not found".to_owned(),
                });
            }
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

        fn respond_dialog(
            &mut self,
            tab_id: TabId,
            response: &browser_domain::DialogResponse,
        ) -> Result<(), BrowserError> {
            self.0.respond_dialog(tab_id, response)
        }
    }

    let (handle, actor) = EngineActor::spawn_thread(32, || SelectMockEngine(MockEngine::new()))?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let opened = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com" }))
        .await?;
    let tab_id = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?;

    let snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let rev = snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("missing revision")?;
    let select_id = snap["structuredContent"]["elements"][0]["element_id"]
        .as_str()
        .ok_or("missing select element_id")?;
    let btn_id = snap["structuredContent"]["elements"][1]["element_id"]
        .as_str()
        .ok_or("missing button element_id")?;

    // Valid select by value, label, and index
    for args in [
        json!({ "tab_id": tab_id, "element_id": select_id, "value": "us", "expected_revision": rev }),
        json!({ "tab_id": tab_id, "element_id": select_id, "label": "Canada", "expected_revision": rev }),
        json!({ "tab_id": tab_id, "element_id": select_id, "index": 0, "expected_revision": rev }),
    ] {
        let ok = mcp.call_tool("page_select_option", args).await?;
        assert_eq!(ok["isError"], false);
        assert_eq!(ok["structuredContent"]["performed"], true);
    }

    // Invalid option -> INVALID_ARGUMENT
    let bad_opt = mcp
        .call_tool(
            "page_select_option",
            json!({ "tab_id": tab_id, "element_id": select_id, "value": "mars", "expected_revision": rev }),
        )
        .await?;
    assert_eq!(bad_opt["isError"], true);
    assert_eq!(bad_opt["structuredContent"]["code"], "INVALID_ARGUMENT");

    // Non-select element -> INVALID_ARGUMENT
    let non_sel = mcp
        .call_tool(
            "page_select_option",
            json!({ "tab_id": tab_id, "element_id": btn_id, "index": 0, "expected_revision": rev }),
        )
        .await?;
    assert_eq!(non_sel["isError"], true);
    assert_eq!(non_sel["structuredContent"]["code"], "INVALID_ARGUMENT");

    // Missing all criteria -> INVALID_ARGUMENT
    let missing = mcp
        .call_tool(
            "page_select_option",
            json!({ "tab_id": tab_id, "element_id": select_id, "expected_revision": rev }),
        )
        .await?;
    assert_eq!(missing["isError"], true);
    assert_eq!(missing["structuredContent"]["code"], "INVALID_ARGUMENT");

    // Multiple criteria -> INVALID_ARGUMENT
    let both = mcp
        .call_tool(
            "page_select_option",
            json!({
                "tab_id": tab_id,
                "element_id": select_id,
                "value": "us",
                "label": "United States",
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(both["isError"], true);
    assert_eq!(both["structuredContent"]["code"], "INVALID_ARGUMENT");

    // Stale revision -> STALE_ELEMENT
    let stale = mcp
        .call_tool(
            "page_select_option",
            json!({
                "tab_id": tab_id,
                "element_id": select_id,
                "index": 0,
                "expected_revision": rev + 1
            }),
        )
        .await?;
    assert_eq!(stale["isError"], true);
    assert_eq!(stale["structuredContent"]["code"], "STALE_ELEMENT");

    server.shutdown().await;
    drop(mcp);
    actor.join().ok();
    Ok(())
}

#[tokio::test]
async fn page_drag_validates_target_delta_and_revision() -> Result<(), Box<dyn std::error::Error>> {
    struct DragMockEngine(MockEngine);
    impl BrowserEngine for DragMockEngine {
        fn engine_info(&self) -> EngineInfo {
            self.0.engine_info()
        }
        fn resize_window(
            &mut self,
            width: u32,
            height: u32,
        ) -> Result<browser_engine::WindowSize, BrowserError> {
            self.0.resize_window(width, height)
        }
        fn capabilities(&self) -> EngineCapabilities {
            self.0.capabilities()
        }
        fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
            let tab = self.0.create_tab(initial_url)?;
            let _ = self.0.set_tab_snapshot(
                tab.tab_id,
                RawSnapshot {
                    url: tab.url.clone(),
                    title: "Drag Fixture".to_owned(),
                    elements: vec![
                        RawBridgeElement {
                            bridge_id: "b_item".to_owned(),
                            role: "listitem".to_owned(),
                            name: Some("Task A".to_owned()),
                            text: None,
                            visible: true,
                            enabled: true,
                            checked: None,
                            selected: None,
                            sensitive: false,
                            input_type: None,
                            value: None,
                            frame_id: None,
                        },
                        RawBridgeElement {
                            bridge_id: "b_zone".to_owned(),
                            role: "region".to_owned(),
                            name: Some("Done List".to_owned()),
                            text: None,
                            visible: true,
                            enabled: true,
                            checked: None,
                            selected: None,
                            sensitive: false,
                            input_type: None,
                            value: None,
                            frame_id: None,
                        },
                        RawBridgeElement {
                            bridge_id: "b_slider".to_owned(),
                            role: "slider".to_owned(),
                            name: Some("Volume".to_owned()),
                            text: None,
                            visible: true,
                            enabled: true,
                            checked: None,
                            selected: None,
                            sensitive: false,
                            input_type: Some("range".to_owned()),
                            value: Some("20".to_owned()),
                            frame_id: None,
                        },
                    ],
                    truncated: false,
                    warnings: vec![],
                },
            );
            Ok(tab)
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
        fn read_page(
            &mut self,
            tab_id: TabId,
            options: &ReadRequest,
        ) -> Result<RawReadResult, BrowserError> {
            self.0.read_page(tab_id, options)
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
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.drag(tab_id, request)
        }
        fn type_text(
            &mut self,
            tab_id: TabId,
            request: &TypeRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.type_text(tab_id, request)
        }
        fn press_key(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::PressKeyRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.press_key(tab_id, request)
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

        fn respond_dialog(
            &mut self,
            tab_id: TabId,
            response: &browser_domain::DialogResponse,
        ) -> Result<(), BrowserError> {
            self.0.respond_dialog(tab_id, response)
        }
    }

    let (handle, actor) = EngineActor::spawn_thread(16, || DragMockEngine(MockEngine::new()))?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let opened = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com" }))
        .await?;
    let tab_id = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("tab_id")?
        .to_owned();

    let snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let rev = snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("document_revision")?;
    let elements = snap["structuredContent"]["elements"]
        .as_array()
        .ok_or("elements")?;
    let item_id = elements
        .iter()
        .find(|e| e["name"] == "Task A")
        .and_then(|e| e["element_id"].as_str())
        .ok_or("item_id")?
        .to_owned();
    let zone_id = elements
        .iter()
        .find(|e| e["name"] == "Done List")
        .and_then(|e| e["element_id"].as_str())
        .ok_or("zone_id")?
        .to_owned();
    let slider_id = elements
        .iter()
        .find(|e| e["role"] == "slider")
        .and_then(|e| e["element_id"].as_str())
        .ok_or("slider_id")?
        .to_owned();

    // Valid target_element_id drag and delta_x drag
    for args in [
        json!({ "tab_id": tab_id, "source_element_id": item_id, "target_element_id": zone_id, "expected_revision": rev }),
        json!({ "tab_id": tab_id, "source_element_id": slider_id, "delta_x": 50, "expected_revision": rev }),
    ] {
        let ok = mcp.call_tool("page_drag", args).await?;
        assert_eq!(ok["isError"], false, "unexpected error: {ok}");
        assert_eq!(ok["structuredContent"]["performed"], true);
    }

    // Invalid combinations and out-of-range delta -> INVALID_ARGUMENT
    for bad_args in [
        json!({ "tab_id": tab_id, "source_element_id": item_id, "expected_revision": rev }),
        json!({ "tab_id": tab_id, "source_element_id": item_id, "target_element_id": zone_id, "delta_x": 10, "expected_revision": rev }),
        json!({ "tab_id": tab_id, "source_element_id": slider_id, "delta_x": 4001, "expected_revision": rev }),
        json!({ "tab_id": tab_id, "source_element_id": slider_id, "delta_y": -4001, "expected_revision": rev }),
    ] {
        let err = mcp.call_tool("page_drag", bad_args).await?;
        assert_eq!(err["isError"], true);
        assert_eq!(err["structuredContent"]["code"], "INVALID_ARGUMENT");
    }

    // Stale revision -> STALE_ELEMENT
    let stale = mcp
        .call_tool(
            "page_drag",
            json!({
                "tab_id": tab_id,
                "source_element_id": item_id,
                "target_element_id": zone_id,
                "expected_revision": rev + 1
            }),
        )
        .await?;
    assert_eq!(stale["isError"], true);
    assert_eq!(stale["structuredContent"]["code"], "STALE_ELEMENT");

    server.shutdown().await;
    drop(mcp);
    actor.join().ok();
    Ok(())
}

#[tokio::test]
async fn page_dialog_respond_surfaces_pending_dialog_resolves_and_redacts_prompt_text(
) -> Result<(), Box<dyn std::error::Error>> {
    use browser_core::BrowserEvent;
    use browser_domain::{DialogAction, DialogInfo, DialogKind, DialogResponse};
    use std::sync::{Arc, Mutex};

    struct DialogMockEngine {
        inner: MockEngine,
        recorded: Arc<Mutex<Vec<DialogResponse>>>,
    }
    impl BrowserEngine for DialogMockEngine {
        fn capabilities(&self) -> browser_domain::EngineCapabilities {
            self.inner.capabilities()
        }
        fn engine_info(&self) -> browser_engine::EngineInfo {
            self.inner.engine_info()
        }
        fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
            let state = self.inner.create_tab(initial_url)?;
            self.inner.set_tab_snapshot(
                state.tab_id,
                RawSnapshot {
                    url: state.url.clone(),
                    title: "Dialog".to_owned(),
                    elements: vec![RawBridgeElement {
                        bridge_id: "b_prompt".to_owned(),
                        role: "button".to_owned(),
                        name: Some("Ask".to_owned()),
                        text: Some("Ask".to_owned()),
                        visible: true,
                        enabled: true,
                        checked: None,
                        selected: None,
                        sensitive: false,
                        input_type: None,
                        value: None,
                        frame_id: None,
                    }],
                    truncated: false,
                    warnings: Vec::new(),
                },
            )?;
            Ok(state)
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
        fn click(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            let outcome = self.inner.click(tab_id, element_id)?;
            self.inner.open_dialog(
                tab_id,
                DialogInfo::new(
                    DialogKind::Prompt,
                    "Enter verification code",
                    Some("0000".to_owned()),
                ),
            )?;
            Ok(outcome)
        }
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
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
            request: &page_bridge::PressKeyRequest,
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
        fn respond_dialog(
            &mut self,
            tab_id: TabId,
            response: &DialogResponse,
        ) -> Result<(), BrowserError> {
            if let Ok(mut guard) = self.recorded.lock() {
                guard.push(response.clone());
            }
            self.inner.respond_dialog(tab_id, response)
        }
    }

    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_clone = Arc::clone(&recorded);
    let (handle, actor) = EngineActor::spawn_thread(16, move || DialogMockEngine {
        inner: MockEngine::new(),
        recorded: recorded_clone,
    })?;

    let mut events = handle.event_bus().subscribe();
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let opened = mcp
        .call_tool("tabs_open", json!({ "url": "https://dialog.test" }))
        .await?;
    let tab_id = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("tab_id")?
        .to_owned();
    let _ = events.recv().await.ok_or("TabCreated event")?;

    // Snapshot and click the button to trigger a prompt dialog.
    let snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let rev = snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("document_revision")?;
    let el_id = snap["structuredContent"]["elements"][0]["element_id"]
        .as_str()
        .ok_or("element_id")?
        .to_owned();

    let click_res = mcp
        .call_tool(
            "page_click",
            json!({ "tab_id": tab_id, "element_id": el_id, "expected_revision": rev }),
        )
        .await?;
    assert_eq!(click_res["isError"], false);

    // tabs_list surfaces pending_dialog and emits BrowserEvent::DialogOpened.
    let list = mcp.call_tool("tabs_list", json!({})).await?;
    assert_eq!(list["isError"], false);
    assert_eq!(
        list["structuredContent"]["tabs"][0]["pending_dialog"]["kind"],
        "prompt"
    );
    assert_eq!(
        list["structuredContent"]["tabs"][0]["pending_dialog"]["message"],
        "Enter verification code"
    );
    assert_eq!(
        list["structuredContent"]["tabs"][0]["pending_dialog"]["default_value"],
        "0000"
    );

    let ev = events.recv().await.ok_or("DialogOpened event")?;
    assert!(matches!(
        ev,
        BrowserEvent::DialogOpened {
            dialog: DialogInfo {
                kind: DialogKind::Prompt,
                ..
            },
            ..
        }
    ));

    // page_snapshot surfaces pending dialog in warnings.
    let snap_with_dialog = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let warnings = snap_with_dialog["structuredContent"]["warnings"]
        .as_array()
        .ok_or("warnings")?;
    assert!(warnings.iter().any(|w| {
        w.as_str()
            .is_some_and(|s| s.contains("pending_dialog") && s.contains("Enter verification code"))
    }));

    // Invalid action -> INVALID_ARGUMENT.
    let bad_action = mcp
        .call_tool(
            "page_dialog_respond",
            json!({ "tab_id": tab_id, "action": "ignore" }),
        )
        .await?;
    assert_eq!(bad_action["isError"], true);
    assert_eq!(bad_action["structuredContent"]["code"], "INVALID_ARGUMENT");

    // Resolve with prompt_text and verify redaction in Debug.
    let secret = "top-secret-otp-999";
    let resolved = mcp
        .call_tool(
            "page_dialog_respond",
            json!({ "tab_id": tab_id, "action": "accept", "prompt_text": secret }),
        )
        .await?;
    assert_eq!(resolved["isError"], false);
    assert_eq!(resolved["structuredContent"]["resolved"], true);
    assert_eq!(resolved["structuredContent"]["action"], "accept");

    {
        let recorded_guard = recorded.lock().map_err(|_| "recorded mutex poisoned")?;
        assert_eq!(recorded_guard.len(), 1);
        assert_eq!(recorded_guard[0].action, DialogAction::Accept);
        assert_eq!(recorded_guard[0].prompt_text.as_deref(), Some(secret));
        let debug_str = format!("{:?}", recorded_guard[0]);
        assert!(
            !debug_str.contains(secret),
            "DialogResponse Debug must redact prompt_text: {debug_str}"
        );
        assert!(debug_str.contains("<redacted>"));
    }

    // Subsequent tabs_list has no pending_dialog.
    let list_after = mcp.call_tool("tabs_list", json!({})).await?;
    assert!(list_after["structuredContent"]["tabs"][0]
        .get("pending_dialog")
        .is_none());

    server.shutdown().await;
    drop(mcp);
    actor.join().ok();
    Ok(())
}

#[tokio::test]
async fn page_read_extracts_markdown_validates_bounds_and_root_element(
) -> Result<(), Box<dyn std::error::Error>> {
    let (handle, actor) = EngineActor::spawn_thread(16, MockEngine::new)?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let opened = mcp
        .call_tool(
            "tabs_open",
            json!({ "url": "https://docs.example.test/guide" }),
        )
        .await?;
    let tab_id_str = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("tab_id")?
        .to_owned();

    let read_res = mcp
        .call_tool(
            "page_read",
            json!({
                "tab_id": tab_id_str,
                "max_chars": 512,
                "include_links": false
            }),
        )
        .await?;
    assert_ne!(read_res["isError"], json!(true));
    assert_eq!(read_res["structuredContent"]["tab_id"], tab_id_str);
    assert_eq!(
        read_res["structuredContent"]["url"],
        "https://docs.example.test/guide"
    );
    assert_eq!(read_res["structuredContent"]["truncated"], false);
    assert!(read_res["structuredContent"]["markdown"].is_string());

    // Below min (256) -> INVALID_ARGUMENT
    let too_small = mcp
        .call_tool(
            "page_read",
            json!({
                "tab_id": tab_id_str,
                "max_chars": 100
            }),
        )
        .await?;
    assert_eq!(too_small["isError"], json!(true));
    assert_eq!(too_small["structuredContent"]["code"], "INVALID_ARGUMENT");

    // Above max (100_000) -> RESOURCE_LIMIT
    let too_large = mcp
        .call_tool(
            "page_read",
            json!({
                "tab_id": tab_id_str,
                "max_chars": 100_001
            }),
        )
        .await?;
    assert_eq!(too_large["isError"], json!(true));
    assert_eq!(too_large["structuredContent"]["code"], "RESOURCE_LIMIT");

    // root_element_id without expected_revision -> INVALID_ARGUMENT
    let missing_rev = mcp
        .call_tool(
            "page_read",
            json!({
                "tab_id": tab_id_str,
                "root_element_id": "el_0000000000000001"
            }),
        )
        .await?;
    assert_eq!(missing_rev["isError"], json!(true));
    assert_eq!(missing_rev["structuredContent"]["code"], "INVALID_ARGUMENT");

    server.shutdown().await;
    drop(mcp);
    actor.join().ok();
    Ok(())
}

#[tokio::test]
async fn page_snapshot_supports_root_element_id_viewport_only_and_rejects_stale(
) -> Result<(), Box<dyn std::error::Error>> {
    let recorded_reqs: std::sync::Arc<std::sync::Mutex<Vec<SnapshotRequest>>> =
        std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded_for_actor = std::sync::Arc::clone(&recorded_reqs);

    struct RecordingSeededEngine {
        inner: MockEngine,
        recorded: std::sync::Arc<std::sync::Mutex<Vec<SnapshotRequest>>>,
    }
    impl BrowserEngine for RecordingSeededEngine {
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
            request: &page_bridge::BridgeRequest,
        ) -> Result<page_bridge::BridgeResponse, BrowserError> {
            self.inner.eval_bridge(tab_id, request)
        }
        fn read_page(
            &mut self,
            tab_id: TabId,
            options: &ReadRequest,
        ) -> Result<RawReadResult, BrowserError> {
            self.inner.read_page(tab_id, options)
        }
        fn capture_snapshot(
            &mut self,
            tab_id: TabId,
            options: &SnapshotRequest,
        ) -> Result<RawSnapshot, BrowserError> {
            if let Ok(mut guard) = self.recorded.lock() {
                guard.push(options.clone());
            }
            self.inner.capture_snapshot(tab_id, options)
        }
        fn click(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.click(tab_id, element_id)
        }
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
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
            request: &page_bridge::PressKeyRequest,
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
            request: &page_bridge::SelectRequest,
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
        fn respond_dialog(
            &mut self,
            tab_id: TabId,
            response: &browser_domain::DialogResponse,
        ) -> Result<(), BrowserError> {
            self.inner.respond_dialog(tab_id, response)
        }
    }

    let (handle, actor) = EngineActor::spawn_thread(16, move || RecordingSeededEngine {
        inner: MockEngine::new(),
        recorded: recorded_for_actor,
    })?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let open = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.test/" }))
        .await?;
    let tab_id = open["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();

    // Baseline snapshot to get a valid element_id + document_revision.
    let snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    assert_eq!(snap["isError"], json!(false));
    let rev = snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("missing document_revision")?;
    let el_id = snap["structuredContent"]["elements"][0]["element_id"]
        .as_str()
        .ok_or("missing element_id")?
        .to_owned();

    // root_element_id without expected_revision -> INVALID_ARGUMENT
    let missing_rev = mcp
        .call_tool(
            "page_snapshot",
            json!({
                "tab_id": tab_id,
                "root_element_id": el_id
            }),
        )
        .await?;
    assert_eq!(missing_rev["isError"], json!(true));
    assert_eq!(missing_rev["structuredContent"]["code"], "INVALID_ARGUMENT");

    // Scoped snapshot with root_element_id + expected_revision + viewport_only succeeds.
    let scoped = mcp
        .call_tool(
            "page_snapshot",
            json!({
                "tab_id": tab_id,
                "root_element_id": el_id,
                "expected_revision": rev,
                "viewport_only": true
            }),
        )
        .await?;
    assert_eq!(scoped["isError"], json!(false));

    {
        let guard = recorded_reqs.lock().map_err(|_| "mutex poisoned")?;
        assert_eq!(guard.len(), 2);
        assert_eq!(guard[0].root_element_id, None);
        assert!(!guard[0].viewport_only);
        assert!(guard[1].root_element_id.is_some());
        assert!(guard[1].viewport_only);
    }

    // Navigating bumps revision and makes root_element_id stale -> STALE_ELEMENT.
    let nav = mcp
        .call_tool(
            "page_navigate",
            json!({ "tab_id": tab_id, "url": "https://example.test/next" }),
        )
        .await?;
    assert_eq!(nav["isError"], json!(false));

    let stale = mcp
        .call_tool(
            "page_snapshot",
            json!({
                "tab_id": tab_id,
                "root_element_id": el_id,
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(stale["isError"], json!(true));
    assert_eq!(stale["structuredContent"]["code"], "STALE_ELEMENT");

    server.shutdown().await;
    drop(mcp);
    actor.join().ok();
    Ok(())
}

#[tokio::test]
async fn page_snapshot_supports_since_revision_diff_and_fallback(
) -> Result<(), Box<dyn std::error::Error>> {
    let (handle, actor) = EngineActor::spawn_thread(16, MockEngine::new)?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let open = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.test/" }))
        .await?;
    let tab_id = open["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();

    // 1. Baseline snapshot caches the current revision.
    let snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    assert_eq!(snap["isError"], json!(false));
    let rev = snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("missing document_revision")?;

    // 2. Calling with since_revision = rev returns diff_mode: true without elements.
    let diff = mcp
        .call_tool(
            "page_snapshot",
            json!({ "tab_id": tab_id, "since_revision": rev }),
        )
        .await?;
    assert_eq!(diff["isError"], json!(false));
    let diff_body = &diff["structuredContent"];
    assert_eq!(diff_body["diff_mode"], json!(true));
    assert_eq!(diff_body["base_revision"], json!(rev));
    assert_eq!(diff_body["document_revision"], json!(rev));
    assert!(diff_body["added"].is_array());
    assert!(diff_body["changed"].is_array());
    assert!(diff_body["removed"].is_array());
    assert!(diff_body.get("elements").is_none());

    // 3. Calling with an uncached since_revision falls back to full snapshot with diff_fallback.
    let fallback = mcp
        .call_tool(
            "page_snapshot",
            json!({ "tab_id": tab_id, "since_revision": rev + 99 }),
        )
        .await?;
    assert_eq!(fallback["isError"], json!(false));
    let fb_body = &fallback["structuredContent"];
    assert_eq!(fb_body["diff_fallback"], json!("revision_unavailable"));
    assert!(fb_body["elements"].is_array());

    server.shutdown().await;
    drop(mcp);
    actor.join().ok();
    Ok(())
}

#[tokio::test]
async fn page_act_batch_executes_all_supported_steps_and_validates_bounds_and_capability(
) -> Result<(), Box<dyn std::error::Error>> {
    use credentials::{CredentialService, MemoryStore, SaveCredential, SecretValue};
    use persistence::Db;
    use std::sync::Arc;

    struct BatchMockEngine(MockEngine);
    impl BrowserEngine for BatchMockEngine {
        fn capabilities(&self) -> EngineCapabilities {
            self.0.capabilities()
        }
        fn engine_info(&self) -> EngineInfo {
            self.0.engine_info()
        }
        fn resize_window(
            &mut self,
            width: u32,
            height: u32,
        ) -> Result<browser_engine::WindowSize, BrowserError> {
            self.0.resize_window(width, height)
        }
        fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
            let state = self.0.create_tab(initial_url)?;
            self.0.set_tab_snapshot(
                state.tab_id,
                RawSnapshot {
                    url: state.url.clone(),
                    title: "Login".to_owned(),
                    elements: vec![
                        RawBridgeElement {
                            bridge_id: "b_user".to_owned(),
                            role: "textbox".to_owned(),
                            name: Some("Username".to_owned()),
                            text: None,
                            visible: true,
                            enabled: true,
                            checked: None,
                            selected: None,
                            sensitive: false,
                            input_type: Some("text".to_owned()),
                            value: None,
                            frame_id: None,
                        },
                        RawBridgeElement {
                            bridge_id: "b_pass".to_owned(),
                            role: "textbox".to_owned(),
                            name: Some("Password".to_owned()),
                            text: None,
                            visible: true,
                            enabled: true,
                            checked: None,
                            selected: None,
                            sensitive: true,
                            input_type: Some("password".to_owned()),
                            value: None,
                            frame_id: None,
                        },
                        RawBridgeElement {
                            bridge_id: "b_country".to_owned(),
                            role: "combobox".to_owned(),
                            name: Some("Country".to_owned()),
                            text: None,
                            visible: true,
                            enabled: true,
                            checked: None,
                            selected: None,
                            sensitive: false,
                            input_type: None,
                            value: None,
                            frame_id: None,
                        },
                        RawBridgeElement {
                            bridge_id: "b_submit".to_owned(),
                            role: "button".to_owned(),
                            name: Some("Sign in".to_owned()),
                            text: Some("Sign in".to_owned()),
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
                },
            )?;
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
        fn read_page(
            &mut self,
            tab_id: TabId,
            options: &ReadRequest,
        ) -> Result<RawReadResult, BrowserError> {
            self.0.read_page(tab_id, options)
        }
        fn click(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.click(tab_id, element_id)
        }
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.drag(tab_id, request)
        }
        fn type_text(
            &mut self,
            tab_id: TabId,
            request: &TypeRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.type_text(tab_id, request)
        }
        fn press_key(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::PressKeyRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.press_key(tab_id, request)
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
        fn respond_dialog(
            &mut self,
            tab_id: TabId,
            response: &browser_domain::DialogResponse,
        ) -> Result<(), BrowserError> {
            self.0.respond_dialog(tab_id, response)
        }
    }

    let (handle, actor) = EngineActor::spawn_thread(16, || BatchMockEngine(MockEngine::new()))?;
    let db = Db::open_in_memory()?;
    let store = Arc::new(MemoryStore::default());
    let creds = Arc::new(CredentialService::new(db, store));
    let _entry_id = creds.save(SaveCredential {
        domain: "example.com".to_owned(),
        allowed_domains: Vec::new(),
        username: Some("alice".to_owned()),
        label: Some("Example".to_owned()),
        password: Some(SecretValue::new("batch-secret-pw-999".to_owned())),
        generate_password: false,
        totp_secret: None,
    })?;

    let mut cfg = McpServerConfig::new(TEST_TOKEN);
    cfg.credentials = Some(creds);
    let server = McpServerHandle::bind_with_browser(cfg, handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let open = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com/login" }))
        .await?;
    let tab_id = open["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();

    let snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let rev = snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("missing document_revision")?;
    let elements = snap["structuredContent"]["elements"]
        .as_array()
        .ok_or("missing elements")?;
    let user_el = elements[0]["element_id"]
        .as_str()
        .ok_or("user_el")?
        .to_owned();
    let pass_el = elements[1]["element_id"]
        .as_str()
        .ok_or("pass_el")?
        .to_owned();
    let select_el = elements[2]["element_id"]
        .as_str()
        .ok_or("select_el")?
        .to_owned();
    let submit_el = elements[3]["element_id"]
        .as_str()
        .ok_or("submit_el")?
        .to_owned();

    // 1. Bounds validation: 0 steps -> INVALID_ARGUMENT
    let empty_err = mcp
        .call_tool(
            "page_act_batch",
            json!({ "tab_id": tab_id, "expected_revision": rev, "steps": [] }),
        )
        .await?;
    assert_eq!(empty_err["isError"], true);
    assert_eq!(empty_err["structuredContent"]["code"], "INVALID_ARGUMENT");

    // 2. Bounds validation: 21 steps -> INVALID_ARGUMENT
    let too_many: Vec<Value> = (0..21)
        .map(|_| json!({ "action": "click", "element_id": submit_el }))
        .collect();
    let over_err = mcp
        .call_tool(
            "page_act_batch",
            json!({ "tab_id": tab_id, "expected_revision": rev, "steps": too_many }),
        )
        .await?;
    assert_eq!(over_err["isError"], true);
    assert_eq!(over_err["structuredContent"]["code"], "INVALID_ARGUMENT");

    // 3. Full success across all 8 primitive types
    let batch = mcp
        .call_tool(
            "page_act_batch",
            json!({
                "tab_id": tab_id,
                "expected_revision": rev,
                "steps": [
                    { "action": "hover", "element_id": user_el },
                    { "action": "type", "element_id": user_el, "text": "alice-typed-text" },
                    { "action": "credential_fill", "element_id": pass_el, "kind": "password" },
                    { "action": "select_option", "element_id": select_el, "value": "us" },
                    { "action": "scroll", "direction": "down", "amount": 200 },
                    { "action": "press_key", "key": "Tab" },
                    { "action": "wait", "condition": "dom_ready", "timeout_ms": 1000 },
                    { "action": "click", "element_id": submit_el }
                ]
            }),
        )
        .await?;
    assert_eq!(batch["isError"], false);
    let body = &batch["structuredContent"];
    assert_eq!(body["completed_steps"], 8);
    assert_eq!(body["total_steps"], 8);
    assert_eq!(body["final_revision"], rev);
    assert_eq!(body["stopped_reason"], json!(null));
    let step_results = body["step_results"]
        .as_array()
        .ok_or("step_results array")?;
    assert_eq!(step_results.len(), 8);
    for (idx, step) in step_results.iter().enumerate() {
        assert_eq!(step["index"], idx);
        assert_eq!(step["performed"], true);
    }
    let serialized = serde_json::to_string(&batch)?;
    assert!(!serialized.contains("alice-typed-text"));
    assert!(!serialized.contains("batch-secret-pw-999"));

    server.shutdown().await;
    drop(mcp);
    actor.join().ok();

    // 4. Capability gating: without Capability::Input -> UNSUPPORTED_CAPABILITY
    let caps_no_input = EngineCapabilities::declare([Capability::Tabs, Capability::State]);
    let (no_input_handle, no_input_actor) =
        EngineActor::spawn_thread(16, move || MockEngine::with_capabilities(caps_no_input))?;
    let no_input_server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), no_input_handle)
            .await?;
    let mut no_input_mcp = McpTestClient::connect(&no_input_server).await?;
    let open2 = no_input_mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com" }))
        .await?;
    let tab2 = open2["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("tab2")?;
    let unsup = no_input_mcp
        .call_tool(
            "page_act_batch",
            json!({
                "tab_id": tab2,
                "expected_revision": 1,
                "steps": [{ "action": "scroll", "direction": "down", "amount": 100 }]
            }),
        )
        .await?;
    assert_eq!(unsup["isError"], true);
    assert_eq!(unsup["structuredContent"]["code"], "UNSUPPORTED_CAPABILITY");

    no_input_server.shutdown().await;
    drop(no_input_mcp);
    no_input_actor.join().ok();
    Ok(())
}

#[tokio::test]
async fn page_act_batch_aborts_mid_batch_on_error_and_stops_on_navigation(
) -> Result<(), Box<dyn std::error::Error>> {
    use std::sync::{Arc, Mutex};

    struct NavMockEngine {
        inner: MockEngine,
        actions_log: Arc<Mutex<Vec<String>>>,
        navigate_on_click_bridge_id: String,
    }

    impl BrowserEngine for NavMockEngine {
        fn capabilities(&self) -> EngineCapabilities {
            self.inner.capabilities()
        }
        fn engine_info(&self) -> EngineInfo {
            self.inner.engine_info()
        }
        fn resize_window(
            &mut self,
            width: u32,
            height: u32,
        ) -> Result<browser_engine::WindowSize, BrowserError> {
            self.inner.resize_window(width, height)
        }
        fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
            let state = self.inner.create_tab(initial_url)?;
            self.inner.set_tab_snapshot(
                state.tab_id,
                RawSnapshot {
                    url: state.url.clone(),
                    title: "Page".to_owned(),
                    elements: vec![
                        RawBridgeElement {
                            bridge_id: "b_input".to_owned(),
                            role: "textbox".to_owned(),
                            name: Some("Query".to_owned()),
                            text: None,
                            visible: true,
                            enabled: true,
                            checked: None,
                            selected: None,
                            sensitive: false,
                            input_type: Some("text".to_owned()),
                            value: None,
                            frame_id: None,
                        },
                        RawBridgeElement {
                            bridge_id: "b_nav_btn".to_owned(),
                            role: "button".to_owned(),
                            name: Some("Go".to_owned()),
                            text: Some("Go".to_owned()),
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
                },
            )?;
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
        fn click(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            if let Ok(mut log) = self.actions_log.lock() {
                log.push(format!("click:{element_id}"));
            }
            if element_id == self.navigate_on_click_bridge_id {
                let _ = self.inner.navigate(tab_id, "https://example.com/next")?;
                return Ok(ActionOutcome {
                    performed: true,
                    navigation_observed: true,
                    dom_changed: true,
                    effect: None,
                });
            }
            self.inner.click(tab_id, element_id)
        }
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            if let Ok(mut log) = self.actions_log.lock() {
                log.push(format!("hover:{element_id}"));
            }
            self.inner.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.drag(tab_id, request)
        }
        fn type_text(
            &mut self,
            tab_id: TabId,
            request: &TypeRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            if let Ok(mut log) = self.actions_log.lock() {
                log.push("type".to_owned());
            }
            self.inner.type_text(tab_id, request)
        }
        fn press_key(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::PressKeyRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            if let Ok(mut log) = self.actions_log.lock() {
                log.push("press_key".to_owned());
            }
            self.inner.press_key(tab_id, request)
        }
        fn scroll(
            &mut self,
            tab_id: TabId,
            request: &ScrollRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            if let Ok(mut log) = self.actions_log.lock() {
                log.push("scroll".to_owned());
            }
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
            if let Ok(mut log) = self.actions_log.lock() {
                log.push("wait".to_owned());
            }
            self.inner.wait(tab_id, request)
        }
        fn capture_screenshot(
            &mut self,
            tab_id: TabId,
            options: &ScreenshotOptions,
        ) -> Result<ScreenshotData, BrowserError> {
            self.inner.capture_screenshot(tab_id, options)
        }
        fn respond_dialog(
            &mut self,
            tab_id: TabId,
            response: &browser_domain::DialogResponse,
        ) -> Result<(), BrowserError> {
            self.inner.respond_dialog(tab_id, response)
        }
    }

    let actions_log = Arc::new(Mutex::new(Vec::new()));
    let log_for_engine = Arc::clone(&actions_log);
    let (handle, actor) = EngineActor::spawn_thread(16, move || NavMockEngine {
        inner: MockEngine::new(),
        actions_log: log_for_engine,
        navigate_on_click_bridge_id: "b_nav_btn".to_owned(),
    })?;

    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let open = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com" }))
        .await?;
    let tab_id = open["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();
    let snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let rev = snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("rev")?;
    let elements = snap["structuredContent"]["elements"]
        .as_array()
        .ok_or("elements")?;
    let input_el = elements[0]["element_id"]
        .as_str()
        .ok_or("input_el")?
        .to_owned();
    let nav_btn_el = elements[1]["element_id"]
        .as_str()
        .ok_or("nav_btn_el")?
        .to_owned();

    // 1. Mid-batch failure at step 1 (unknown element_id) -> step 2 must not run
    actions_log.lock().map_err(|_| "poisoned")?.clear();
    let fail_res = mcp
        .call_tool(
            "page_act_batch",
            json!({
                "tab_id": tab_id,
                "expected_revision": rev,
                "steps": [
                    { "action": "type", "element_id": input_el, "text": "hello" },
                    { "action": "click", "element_id": "el_0000000000000000" },
                    { "action": "scroll", "direction": "down", "amount": 100 }
                ]
            }),
        )
        .await?;
    assert_eq!(fail_res["isError"], true);
    let fail_body = &fail_res["structuredContent"];
    assert_eq!(fail_body["code"], "ELEMENT_NOT_FOUND");
    assert_eq!(fail_body["completed_steps"], 1);
    assert_eq!(fail_body["total_steps"], 3);
    assert_eq!(fail_body["failed_step_index"], 1);
    assert_eq!(fail_body["stopped_reason"], "error");
    assert_eq!(fail_body["final_revision"], rev);
    let fail_steps = fail_body["step_results"].as_array().ok_or("fail_steps")?;
    assert_eq!(fail_steps.len(), 2);
    assert_eq!(fail_steps[0]["performed"], true);
    assert_eq!(fail_steps[1]["performed"], false);
    assert_eq!(fail_steps[1]["error_code"], "ELEMENT_NOT_FOUND");
    assert_eq!(
        *actions_log.lock().map_err(|_| "poisoned")?,
        vec!["type".to_owned()]
    );

    // 2. stop_on_navigation (default true): step 1 triggers navigation, step 2 must not run
    actions_log.lock().map_err(|_| "poisoned")?.clear();
    let nav_stop = mcp
        .call_tool(
            "page_act_batch",
            json!({
                "tab_id": tab_id,
                "expected_revision": rev,
                "steps": [
                    { "action": "type", "element_id": input_el, "text": "search" },
                    { "action": "click", "element_id": nav_btn_el },
                    { "action": "scroll", "direction": "down", "amount": 100 }
                ]
            }),
        )
        .await?;
    assert_eq!(nav_stop["isError"], false);
    let nav_body = &nav_stop["structuredContent"];
    assert_eq!(nav_body["completed_steps"], 2);
    assert_eq!(nav_body["total_steps"], 3);
    assert_eq!(nav_body["stopped_reason"], "navigation");
    assert!(
        nav_body["final_revision"]
            .as_u64()
            .ok_or("final_revision")?
            > rev
    );
    assert_eq!(
        nav_body["step_results"]
            .as_array()
            .ok_or("step_results")?
            .len(),
        2
    );
    assert_eq!(
        *actions_log.lock().map_err(|_| "poisoned")?,
        vec!["type".to_owned(), "click:b_nav_btn".to_owned()]
    );

    // 3. stop_on_navigation: false -> continues after navigation step
    let snap2 = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let rev2 = snap2["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("rev2")?;
    let nav_btn_el2 = snap2["structuredContent"]["elements"][1]["element_id"]
        .as_str()
        .ok_or("nav_btn_el2")?
        .to_owned();
    actions_log.lock().map_err(|_| "poisoned")?.clear();
    let nav_continue = mcp
        .call_tool(
            "page_act_batch",
            json!({
                "tab_id": tab_id,
                "expected_revision": rev2,
                "stop_on_navigation": false,
                "steps": [
                    { "action": "click", "element_id": nav_btn_el2 },
                    { "action": "wait", "condition": "navigation_complete", "timeout_ms": 1000 }
                ]
            }),
        )
        .await?;
    assert_eq!(nav_continue["isError"], false);
    let cont_body = &nav_continue["structuredContent"];
    assert_eq!(cont_body["completed_steps"], 2);
    assert_eq!(cont_body["total_steps"], 2);
    assert_eq!(cont_body["stopped_reason"], json!(null));
    assert_eq!(
        *actions_log.lock().map_err(|_| "poisoned")?,
        vec!["click:b_nav_btn".to_owned(), "wait".to_owned()]
    );

    server.shutdown().await;
    drop(mcp);
    actor.join().ok();
    Ok(())
}

#[tokio::test]
async fn page_snapshot_honours_max_elements_20_across_mcp_and_builder(
) -> Result<(), Box<dyn std::error::Error>> {
    use browser_domain::SnapshotLimits;

    let (handle, _actor_join) = EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, || {
        struct ManyElementsMock(MockEngine);
        impl BrowserEngine for ManyElementsMock {
            fn capabilities(&self) -> EngineCapabilities {
                self.0.capabilities()
            }
            fn engine_info(&self) -> EngineInfo {
                self.0.engine_info()
            }
            fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
                self.0.create_tab(initial_url)
            }
            fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
                self.0.close_tab(tab_id)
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
            fn go_back(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
                self.0.go_back(tab_id)
            }
            fn go_forward(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
                self.0.go_forward(tab_id)
            }
            fn reload(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
                self.0.reload(tab_id)
            }
            fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
                self.0.focus_tab(tab_id)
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
                _options: &SnapshotRequest,
            ) -> Result<RawSnapshot, BrowserError> {
                let _ = self.0.tab_state(tab_id)?;
                let elements = (0..30)
                    .map(|i| RawBridgeElement {
                        bridge_id: format!("b_{i}"),
                        role: "button".to_owned(),
                        name: Some(format!("Btn {i}")),
                        text: Some(format!("Btn {i}")),
                        visible: true,
                        enabled: true,
                        checked: None,
                        selected: None,
                        sensitive: false,
                        input_type: None,
                        value: None,
                        frame_id: None,
                    })
                    .collect();
                Ok(RawSnapshot {
                    url: "https://example.com/many".to_owned(),
                    title: "Many".to_owned(),
                    elements,
                    truncated: false,
                    warnings: Vec::new(),
                })
            }
            fn read_page(
                &mut self,
                tab_id: TabId,
                request: &ReadRequest,
            ) -> Result<RawReadResult, BrowserError> {
                self.0.read_page(tab_id, request)
            }
            fn click(
                &mut self,
                tab_id: TabId,
                element_id: &str,
            ) -> Result<ActionOutcome, BrowserError> {
                self.0.click(tab_id, element_id)
            }
            fn hover(
                &mut self,
                tab_id: TabId,
                element_id: &str,
            ) -> Result<ActionOutcome, BrowserError> {
                self.0.hover(tab_id, element_id)
            }
            fn drag(
                &mut self,
                tab_id: TabId,
                request: &page_bridge::DragRequest,
            ) -> Result<ActionOutcome, BrowserError> {
                self.0.drag(tab_id, request)
            }
            fn type_text(
                &mut self,
                tab_id: TabId,
                request: &TypeRequest,
            ) -> Result<ActionOutcome, BrowserError> {
                self.0.type_text(tab_id, request)
            }
            fn press_key(
                &mut self,
                tab_id: TabId,
                request: &page_bridge::PressKeyRequest,
            ) -> Result<ActionOutcome, BrowserError> {
                self.0.press_key(tab_id, request)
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
            fn resize_window(
                &mut self,
                width: u32,
                height: u32,
            ) -> Result<browser_engine::WindowSize, BrowserError> {
                self.0.resize_window(width, height)
            }
            fn capture_screenshot(
                &mut self,
                tab_id: TabId,
                options: &ScreenshotOptions,
            ) -> Result<ScreenshotData, BrowserError> {
                self.0.capture_screenshot(tab_id, options)
            }
            fn respond_dialog(
                &mut self,
                tab_id: TabId,
                response: &browser_domain::DialogResponse,
            ) -> Result<(), BrowserError> {
                self.0.respond_dialog(tab_id, response)
            }
        }
        ManyElementsMock(MockEngine::new())
    })?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let opened = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com/many" }))
        .await?;
    let tab_id = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();

    let snap = mcp
        .call_tool(
            "page_snapshot",
            json!({ "tab_id": tab_id, "max_elements": 20 }),
        )
        .await?;
    assert_eq!(snap["isError"], false);
    assert_eq!(snap["structuredContent"]["truncated"], true);
    assert_eq!(
        snap["structuredContent"]["elements"]
            .as_array()
            .map(Vec::len),
        Some(20)
    );

    // Also verify SnapshotLimits::new(20, ...) directly.
    let limits = SnapshotLimits::new(20, 200, 10_000)?;
    assert_eq!(limits.max_elements, 20);

    server.shutdown().await;
    drop(mcp);
    Ok(())
}

#[tokio::test]
async fn page_click_and_type_surface_effect_and_mask_password_value_after(
) -> Result<(), Box<dyn std::error::Error>> {
    use page_bridge::{ActionEffect, AriaChange};

    let (handle, _actor_join) = EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, || {
        struct EffectMockEngine(MockEngine);
        impl BrowserEngine for EffectMockEngine {
            fn capabilities(&self) -> EngineCapabilities {
                self.0.capabilities()
            }
            fn engine_info(&self) -> EngineInfo {
                self.0.engine_info()
            }
            fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
                self.0.create_tab(initial_url)
            }
            fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
                self.0.close_tab(tab_id)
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
            fn go_back(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
                self.0.go_back(tab_id)
            }
            fn go_forward(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
                self.0.go_forward(tab_id)
            }
            fn reload(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
                self.0.reload(tab_id)
            }
            fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
                self.0.focus_tab(tab_id)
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
                _options: &SnapshotRequest,
            ) -> Result<RawSnapshot, BrowserError> {
                let _ = self.0.tab_state(tab_id)?;
                Ok(RawSnapshot {
                    url: "https://example.com/effect".to_owned(),
                    title: "Effect".to_owned(),
                    elements: vec![
                        RawBridgeElement {
                            bridge_id: "b_toggle".to_owned(),
                            role: "button".to_owned(),
                            name: Some("Open calendar".to_owned()),
                            text: Some("Open calendar".to_owned()),
                            visible: true,
                            enabled: true,
                            checked: None,
                            selected: None,
                            sensitive: false,
                            input_type: None,
                            value: None,
                            frame_id: None,
                        },
                        RawBridgeElement {
                            bridge_id: "b_text".to_owned(),
                            role: "textbox".to_owned(),
                            name: Some("City".to_owned()),
                            text: None,
                            visible: true,
                            enabled: true,
                            checked: None,
                            selected: None,
                            sensitive: false,
                            input_type: Some("text".to_owned()),
                            value: None,
                            frame_id: None,
                        },
                        RawBridgeElement {
                            bridge_id: "b_pass".to_owned(),
                            role: "textbox".to_owned(),
                            name: Some("Password".to_owned()),
                            text: None,
                            visible: true,
                            enabled: true,
                            checked: None,
                            selected: None,
                            sensitive: true,
                            input_type: Some("password".to_owned()),
                            value: None,
                            frame_id: None,
                        },
                    ],
                    truncated: false,
                    warnings: Vec::new(),
                })
            }
            fn read_page(
                &mut self,
                tab_id: TabId,
                request: &ReadRequest,
            ) -> Result<RawReadResult, BrowserError> {
                self.0.read_page(tab_id, request)
            }
            fn click(
                &mut self,
                _tab_id: TabId,
                _element_id: &str,
            ) -> Result<ActionOutcome, BrowserError> {
                Ok(ActionOutcome {
                    performed: true,
                    navigation_observed: false,
                    dom_changed: true,
                    effect: Some(ActionEffect {
                        target_state_changed: true,
                        aria_changes: vec![AriaChange {
                            target: Some("Open calendar".to_owned()),
                            attribute: "aria-expanded".to_owned(),
                            before: Some("false".to_owned()),
                            after: Some("true".to_owned()),
                        }],
                        value_after: None,
                        focus_changed: true,
                        new_popups: vec!["dialog".to_owned()],
                    }),
                })
            }
            fn hover(
                &mut self,
                tab_id: TabId,
                element_id: &str,
            ) -> Result<ActionOutcome, BrowserError> {
                self.0.hover(tab_id, element_id)
            }
            fn drag(
                &mut self,
                tab_id: TabId,
                request: &page_bridge::DragRequest,
            ) -> Result<ActionOutcome, BrowserError> {
                self.0.drag(tab_id, request)
            }
            fn type_text(
                &mut self,
                _tab_id: TabId,
                request: &TypeRequest,
            ) -> Result<ActionOutcome, BrowserError> {
                let value_after = if request.element_id == "b_pass" {
                    None
                } else {
                    Some(request.text.clone())
                };
                Ok(ActionOutcome {
                    performed: true,
                    navigation_observed: false,
                    dom_changed: true,
                    effect: Some(ActionEffect {
                        target_state_changed: true,
                        aria_changes: Vec::new(),
                        value_after,
                        focus_changed: true,
                        new_popups: Vec::new(),
                    }),
                })
            }
            fn press_key(
                &mut self,
                tab_id: TabId,
                request: &page_bridge::PressKeyRequest,
            ) -> Result<ActionOutcome, BrowserError> {
                self.0.press_key(tab_id, request)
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
            fn resize_window(
                &mut self,
                width: u32,
                height: u32,
            ) -> Result<browser_engine::WindowSize, BrowserError> {
                self.0.resize_window(width, height)
            }
            fn capture_screenshot(
                &mut self,
                tab_id: TabId,
                options: &ScreenshotOptions,
            ) -> Result<ScreenshotData, BrowserError> {
                self.0.capture_screenshot(tab_id, options)
            }
            fn respond_dialog(
                &mut self,
                tab_id: TabId,
                response: &browser_domain::DialogResponse,
            ) -> Result<(), BrowserError> {
                self.0.respond_dialog(tab_id, response)
            }
        }
        EffectMockEngine(MockEngine::new())
    })?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let opened = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com/effect" }))
        .await?;
    let tab_id = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();

    let snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let rev = snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("missing rev")?;
    let els = snap["structuredContent"]["elements"]
        .as_array()
        .ok_or("missing els")?;
    let toggle_el = els[0]["element_id"].as_str().ok_or("toggle")?.to_owned();
    let city_el = els[1]["element_id"].as_str().ok_or("city")?.to_owned();
    let pass_el = els[2]["element_id"].as_str().ok_or("pass")?.to_owned();

    let clicked = mcp
        .call_tool(
            "page_click",
            json!({ "tab_id": tab_id, "element_id": toggle_el, "expected_revision": rev }),
        )
        .await?;
    assert_eq!(clicked["isError"], false);
    assert_eq!(
        clicked["structuredContent"]["effect"]["target_state_changed"],
        true
    );
    assert_eq!(
        clicked["structuredContent"]["effect"]["aria_changes"][0]["attribute"],
        "aria-expanded"
    );
    assert_eq!(
        clicked["structuredContent"]["effect"]["new_popups"],
        json!(["dialog"])
    );

    let typed_city = mcp
        .call_tool(
            "page_type",
            json!({
                "tab_id": tab_id,
                "element_id": city_el,
                "text": "Amsterdam",
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(typed_city["isError"], false);
    assert_eq!(
        typed_city["structuredContent"]["effect"]["value_after"],
        "Amsterdam"
    );

    let typed_pass = mcp
        .call_tool(
            "page_type",
            json!({
                "tab_id": tab_id,
                "element_id": pass_el,
                "text": "secret-pass",
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(typed_pass["isError"], false);
    assert!(
        typed_pass["structuredContent"]["effect"]["value_after"].is_null(),
        "password value_after must be masked/null"
    );

    server.shutdown().await;
    drop(mcp);
    Ok(())
}

#[tokio::test]
async fn page_act_batch_forwards_per_step_effect_and_handles_stop_on_no_effect(
) -> Result<(), Box<dyn std::error::Error>> {
    use std::sync::{Arc, Mutex};

    use page_bridge::ActionEffect;

    let actions_log = Arc::new(Mutex::new(Vec::<String>::new()));
    let actions_clone = Arc::clone(&actions_log);
    let (handle, _actor_join) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, move || {
            struct NoEffectBatchMock {
                inner: MockEngine,
                actions_log: Arc<Mutex<Vec<String>>>,
            }
            impl BrowserEngine for NoEffectBatchMock {
                fn capabilities(&self) -> EngineCapabilities {
                    self.inner.capabilities()
                }
                fn engine_info(&self) -> EngineInfo {
                    self.inner.engine_info()
                }
                fn create_tab(
                    &mut self,
                    initial_url: Option<&str>,
                ) -> Result<TabState, BrowserError> {
                    self.inner.create_tab(initial_url)
                }
                fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
                    self.inner.close_tab(tab_id)
                }
                fn list_tabs(&self) -> Result<Vec<TabState>, BrowserError> {
                    self.inner.list_tabs()
                }
                fn navigate(
                    &mut self,
                    tab_id: TabId,
                    url: &str,
                ) -> Result<NavigationOutcome, BrowserError> {
                    self.inner.navigate(tab_id, url)
                }
                fn go_back(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
                    self.inner.go_back(tab_id)
                }
                fn go_forward(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
                    self.inner.go_forward(tab_id)
                }
                fn reload(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
                    self.inner.reload(tab_id)
                }
                fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
                    self.inner.focus_tab(tab_id)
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
                    _options: &SnapshotRequest,
                ) -> Result<RawSnapshot, BrowserError> {
                    let _ = self.inner.tab_state(tab_id)?;
                    Ok(RawSnapshot {
                        url: "https://example.com/batch".to_owned(),
                        title: "Batch".to_owned(),
                        elements: vec![
                            RawBridgeElement {
                                bridge_id: "b_effect".to_owned(),
                                role: "button".to_owned(),
                                name: Some("Effect".to_owned()),
                                text: Some("Effect".to_owned()),
                                visible: true,
                                enabled: true,
                                checked: None,
                                selected: None,
                                sensitive: false,
                                input_type: None,
                                value: None,
                                frame_id: None,
                            },
                            RawBridgeElement {
                                bridge_id: "b_noop".to_owned(),
                                role: "button".to_owned(),
                                name: Some("Noop".to_owned()),
                                text: Some("Noop".to_owned()),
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
                    })
                }
                fn read_page(
                    &mut self,
                    tab_id: TabId,
                    request: &ReadRequest,
                ) -> Result<RawReadResult, BrowserError> {
                    self.inner.read_page(tab_id, request)
                }
                fn click(
                    &mut self,
                    _tab_id: TabId,
                    element_id: &str,
                ) -> Result<ActionOutcome, BrowserError> {
                    if let Ok(mut log) = self.actions_log.lock() {
                        log.push(format!("click:{element_id}"));
                    }
                    let has_effect = element_id == "b_effect";
                    Ok(ActionOutcome {
                        performed: true,
                        navigation_observed: false,
                        dom_changed: has_effect,
                        effect: Some(ActionEffect {
                            target_state_changed: has_effect,
                            aria_changes: Vec::new(),
                            value_after: None,
                            focus_changed: false,
                            new_popups: Vec::new(),
                        }),
                    })
                }
                fn hover(
                    &mut self,
                    tab_id: TabId,
                    element_id: &str,
                ) -> Result<ActionOutcome, BrowserError> {
                    self.inner.hover(tab_id, element_id)
                }
                fn drag(
                    &mut self,
                    tab_id: TabId,
                    request: &page_bridge::DragRequest,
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
                    request: &page_bridge::PressKeyRequest,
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
                    _tab_id: TabId,
                    _request: &WaitRequest,
                ) -> Result<ActionOutcome, BrowserError> {
                    Ok(ActionOutcome {
                        performed: true,
                        navigation_observed: false,
                        dom_changed: false,
                        effect: None,
                    })
                }
                fn resize_window(
                    &mut self,
                    width: u32,
                    height: u32,
                ) -> Result<browser_engine::WindowSize, BrowserError> {
                    self.inner.resize_window(width, height)
                }
                fn capture_screenshot(
                    &mut self,
                    tab_id: TabId,
                    options: &ScreenshotOptions,
                ) -> Result<ScreenshotData, BrowserError> {
                    self.inner.capture_screenshot(tab_id, options)
                }
                fn respond_dialog(
                    &mut self,
                    tab_id: TabId,
                    response: &browser_domain::DialogResponse,
                ) -> Result<(), BrowserError> {
                    self.inner.respond_dialog(tab_id, response)
                }
            }
            NoEffectBatchMock {
                inner: MockEngine::new(),
                actions_log: actions_clone,
            }
        })?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let opened = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com/batch" }))
        .await?;
    let tab_id = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();

    let snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let rev = snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("missing rev")?;
    let els = snap["structuredContent"]["elements"]
        .as_array()
        .ok_or("missing els")?;
    let effect_el = els[0]["element_id"].as_str().ok_or("effect")?.to_owned();
    let noop_el = els[1]["element_id"].as_str().ok_or("noop")?.to_owned();

    // stop_on_no_effect: false runs all steps even when a step has no effect.
    let batch_explicit_false = mcp
        .call_tool(
            "page_act_batch",
            json!({
                "tab_id": tab_id,
                "expected_revision": rev,
                "stop_on_no_effect": false,
                "steps": [
                    { "action": "click", "element_id": effect_el },
                    { "action": "click", "element_id": noop_el }
                ]
            }),
        )
        .await?;
    assert_eq!(batch_explicit_false["isError"], false);
    assert_eq!(
        batch_explicit_false["structuredContent"]["completed_steps"],
        2
    );
    assert_eq!(
        batch_explicit_false["structuredContent"]["stopped_reason"],
        serde_json::Value::Null
    );

    // stop_on_no_effect: true continues when step has effect, stops when step has no effect.
    if let Ok(mut guard) = actions_log.lock() {
        guard.clear();
    }
    let batch_stop = mcp
        .call_tool(
            "page_act_batch",
            json!({
                "tab_id": tab_id,
                "expected_revision": rev,
                "stop_on_no_effect": true,
                "steps": [
                    { "action": "click", "element_id": effect_el },
                    { "action": "wait", "condition": "dom_ready", "timeout_ms": 500 },
                    { "action": "click", "element_id": noop_el },
                    { "action": "scroll", "direction": "down", "amount": 100 }
                ]
            }),
        )
        .await?;
    assert_eq!(batch_stop["isError"], false);
    let stop_body = &batch_stop["structuredContent"];
    assert_eq!(stop_body["completed_steps"], 3);
    assert_eq!(stop_body["total_steps"], 4);
    assert_eq!(stop_body["stopped_reason"], "no_effect");
    let stop_steps = stop_body["step_results"].as_array().ok_or("stop_steps")?;
    assert_eq!(stop_steps.len(), 3);
    assert_eq!(stop_steps[0]["effect"]["target_state_changed"], true);
    assert!(stop_steps[1].get("effect").is_none());
    assert_eq!(stop_steps[2]["effect"]["target_state_changed"], false);
    assert_eq!(
        *actions_log.lock().map_err(|_| "poisoned")?,
        vec!["click:b_effect".to_owned(), "click:b_noop".to_owned()]
    );

    server.shutdown().await;
    drop(mcp);
    Ok(())
}

#[tokio::test]
async fn portable_vault_locked_enforces_vault_locked_and_allows_credential_list(
) -> Result<(), Box<dyn std::error::Error>> {
    use credentials::{CredentialService, SaveCredential, SecretValue, VaultStatus};
    use std::sync::Arc;

    struct LockedVaultMockEngine(MockEngine);
    impl BrowserEngine for LockedVaultMockEngine {
        fn capabilities(&self) -> EngineCapabilities {
            self.0.capabilities()
        }
        fn engine_info(&self) -> EngineInfo {
            self.0.engine_info()
        }
        fn resize_window(
            &mut self,
            width: u32,
            height: u32,
        ) -> Result<browser_engine::WindowSize, BrowserError> {
            self.0.resize_window(width, height)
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
        fn read_page(
            &mut self,
            tab_id: TabId,
            options: &ReadRequest,
        ) -> Result<RawReadResult, BrowserError> {
            self.0.read_page(tab_id, options)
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
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.drag(tab_id, request)
        }
        fn type_text(
            &mut self,
            tab_id: TabId,
            request: &TypeRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.type_text(tab_id, request)
        }
        fn press_key(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::PressKeyRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.0.press_key(tab_id, request)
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
        fn respond_dialog(
            &mut self,
            tab_id: TabId,
            response: &browser_domain::DialogResponse,
        ) -> Result<(), BrowserError> {
            self.0.respond_dialog(tab_id, response)
        }
    }

    fn assert_vault_locked(res: &Value, context: &str) {
        assert_eq!(res["isError"], true, "{context} should fail: {res}");
        assert_eq!(
            res["structuredContent"]["code"], "VAULT_LOCKED",
            "{context} should return VAULT_LOCKED: {res}"
        );
    }

    let dir = tempfile::tempdir()?;
    let vault_path = dir.path().join("vault.brwsr");
    let svc = Arc::new(CredentialService::open_portable(&vault_path)?);
    svc.initialize_vault("Alpha#2026")?;

    let entry_id = svc.save(SaveCredential {
        domain: "example.com".to_owned(),
        allowed_domains: vec!["sso.example.net".to_owned()],
        username: Some("alice@example.com".to_owned()),
        label: Some("work".to_owned()),
        password: Some(SecretValue::new("locked-vault-secret-pw".to_owned())),
        generate_password: false,
        totp_secret: Some(SecretValue::new(
            "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".to_owned(),
        )),
    })?;
    svc.lock();
    assert_eq!(svc.vault_status(), VaultStatus::Locked);

    let mut cfg = McpServerConfig::new(TEST_TOKEN);
    cfg.credentials = Some(svc);

    let (handle, _actor_join) = EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, || {
        LockedVaultMockEngine(MockEngine::new())
    })?;
    let server = McpServerHandle::bind_with_browser(cfg, handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    // 1. credential_list succeeds while locked and exposes only non-secret metadata.
    let listed = mcp
        .call_tool("credential_list", json!({ "domain": "example.com" }))
        .await?;
    assert_ne!(listed["isError"], true, "credential_list failed: {listed}");
    let entries = listed["structuredContent"]["credentials"]
        .as_array()
        .ok_or("missing credentials array")?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["entry_id"], entry_id.to_string());
    assert_eq!(entries[0]["domain"], "example.com");
    assert_eq!(entries[0]["allowed_domains"], json!(["sso.example.net"]));
    assert_eq!(entries[0]["username"], "alice@example.com");
    assert_eq!(entries[0]["label"], "work");
    assert_eq!(entries[0]["has_password"], true);
    assert_eq!(entries[0]["has_totp"], true);
    let listed_raw = listed.to_string();
    assert!(!listed_raw.contains("locked-vault-secret-pw"));
    assert!(!listed_raw.contains("GEZDGNBVGY3TQOJQ"));

    // 2. credential_save and credential_update return VAULT_LOCKED while locked.
    let save_res = mcp
        .call_tool(
            "credential_save",
            json!({
                "domain": "other.example.com",
                "username": "bob@example.com",
                "password": "another-secret-password"
            }),
        )
        .await?;
    assert_vault_locked(&save_res, "credential_save");

    let update_res = mcp
        .call_tool(
            "credential_update",
            json!({
                "entry_id": entry_id.to_string(),
                "label": "updated"
            }),
        )
        .await?;
    assert_vault_locked(&update_res, "credential_update");

    // 3. credential_fill and page_act_batch (with credential_fill) return VAULT_LOCKED.
    let opened = mcp
        .call_tool("tabs_open", json!({ "url": "https://login.example.com/" }))
        .await?;
    let tab_id = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();
    let snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let rev = snap["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("missing document_revision")?;
    let elem_id = snap["structuredContent"]["elements"][1]["element_id"]
        .as_str()
        .ok_or("missing input element_id")?
        .to_owned();

    let fill_res = mcp
        .call_tool(
            "credential_fill",
            json!({
                "tab_id": tab_id,
                "element_id": elem_id,
                "expected_revision": rev,
                "kind": "password"
            }),
        )
        .await?;
    assert_vault_locked(&fill_res, "credential_fill");

    let batch_res = mcp
        .call_tool(
            "page_act_batch",
            json!({
                "tab_id": tab_id,
                "expected_revision": rev,
                "steps": [
                    { "action": "credential_fill", "element_id": elem_id, "kind": "password" }
                ]
            }),
        )
        .await?;
    assert_vault_locked(&batch_res, "page_act_batch(credential_fill)");
    assert_eq!(batch_res["structuredContent"]["stopped_reason"], "error");
    assert_eq!(
        batch_res["structuredContent"]["step_results"][0]["error_code"],
        "VAULT_LOCKED"
    );

    // 4. No vault unlock/lock/change_pin/migrate tools are exposed over MCP.
    let list_req = json!({
        "jsonrpc": "2.0",
        "id": 999,
        "method": "tools/list",
        "params": {}
    });
    let (list_status, _, list_body) = post_mcp(
        &mcp.client,
        &mcp.endpoint,
        &mcp.origin,
        mcp.session_id.as_deref(),
        &list_req,
    )
    .await?;
    assert_eq!(list_status, StatusCode::OK);
    let tools = list_body.ok_or("missing tools/list body")?["result"]["tools"]
        .as_array()
        .ok_or("tools must be an array")?
        .clone();
    for tool in &tools {
        let name = tool["name"].as_str().unwrap_or("");
        assert!(
            !name.contains("unlock")
                && !name.contains("lock")
                && !name.contains("pin")
                && !name.contains("migrate"),
            "unexpected vault management MCP tool exposed: {name}"
        );
    }

    server.shutdown().await;
    drop(mcp);
    Ok(())
}
