#![allow(clippy::unwrap_used, clippy::expect_used)]

use browser_core::{EngineActor, DEFAULT_ENGINE_CHANNEL_CAPACITY};
use browser_domain::{BrowserError, EngineCapabilities, TabId};
use browser_engine::{
    BrowserEngine, EngineInfo, MockEngine, NavigationOutcome, ScreenshotData, ScreenshotOptions,
    TabState, WindowSize,
};
use mcp_server::{McpServerConfig, McpServerHandle};
use page_bridge::{
    ActionOutcome, BridgeRequest, BridgeResponse, DragRequest, PressKeyRequest, RawBridgeElement,
    RawReadResult, RawSnapshot, ReadRequest, ScrollRequest, SelectRequest, SnapshotRequest,
    TypeRequest, WaitRequest,
};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, ORIGIN};
use reqwest::StatusCode;
use serde_json::{json, Value};

const TEST_TOKEN: &str = "find-handler-test-token";

struct FindMockEngine(MockEngine);

impl BrowserEngine for FindMockEngine {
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
    fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<NavigationOutcome, BrowserError> {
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
        let mut elements = vec![
            RawBridgeElement {
                bridge_id: "b_search_btn".to_owned(),
                role: "button".to_owned(),
                name: Some("Search".to_owned()),
                text: Some("Search".to_owned()),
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
                bridge_id: "b_search_input".to_owned(),
                role: "searchbox".to_owned(),
                name: Some("Search hotels".to_owned()),
                text: None,
                visible: true,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: false,
                input_type: Some("search".to_owned()),
                value: None,
                frame_id: None,
            },
            RawBridgeElement {
                bridge_id: "b_password".to_owned(),
                role: "textbox".to_owned(),
                name: Some("Password".to_owned()),
                text: None,
                visible: true,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: true,
                input_type: Some("password".to_owned()),
                value: Some("super-secret".to_owned()),
                frame_id: None,
            },
            RawBridgeElement {
                bridge_id: "b_hidden_token".to_owned(),
                role: "textbox".to_owned(),
                name: Some("csrf_token".to_owned()),
                text: None,
                visible: false,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: false,
                input_type: Some("hidden".to_owned()),
                value: Some("hidden-val".to_owned()),
                frame_id: None,
            },
            RawBridgeElement {
                bridge_id: "b_offscreen_link".to_owned(),
                role: "link".to_owned(),
                name: Some("Hidden Search Link".to_owned()),
                text: Some("Hidden Search Link".to_owned()),
                visible: false,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: false,
                input_type: None,
                value: None,
                frame_id: None,
            },
        ];
        for i in 0..25 {
            elements.push(RawBridgeElement {
                bridge_id: format!("b_item_{i}"),
                role: "listitem".to_owned(),
                name: Some(format!("Result {i}")),
                text: Some(format!("Result {i}")),
                visible: true,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: false,
                input_type: None,
                value: None,
                frame_id: None,
            });
        }
        Ok(RawSnapshot {
            url: "https://example.com/search".to_owned(),
            title: "Search".to_owned(),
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
    fn click(&mut self, tab_id: TabId, element_id: &str) -> Result<ActionOutcome, BrowserError> {
        self.0.click(tab_id, element_id)
    }
    fn hover(&mut self, tab_id: TabId, element_id: &str) -> Result<ActionOutcome, BrowserError> {
        self.0.hover(tab_id, element_id)
    }
    fn drag(
        &mut self,
        tab_id: TabId,
        request: &DragRequest,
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
        request: &PressKeyRequest,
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
    fn resize_window(&mut self, width: u32, height: u32) -> Result<WindowSize, BrowserError> {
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
        let mut this = Self {
            client,
            endpoint,
            origin,
            session_id: None,
            next_id: 1,
        };
        let (status, sid, _) = this
            .post(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "find-test", "version": "0.1.0" }
                }
            }))
            .await?;
        assert_eq!(status, StatusCode::OK);
        this.session_id = sid;
        this.next_id = 2;
        let (notif_status, _, _) = this
            .post(&json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            }))
            .await?;
        assert!(notif_status.is_success());
        Ok(this)
    }

    async fn post(
        &self,
        payload: &Value,
    ) -> Result<(StatusCode, Option<String>, Option<Value>), Box<dyn std::error::Error>> {
        let mut builder = self
            .client
            .post(&self.endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .header(AUTHORIZATION, format!("Bearer {TEST_TOKEN}"))
            .header(ORIGIN, &self.origin)
            .json(payload);
        if let Some(sid) = &self.session_id {
            builder = builder.header("mcp-session-id", sid);
        }
        let resp = builder.send().await?;
        let status = resp.status();
        let new_sid = resp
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
        } else if content_type.contains("text/event-stream") {
            let last = body
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(str::trim)
                .rfind(|line| !line.is_empty())
                .ok_or("SSE response contained no data events")?;
            Some(serde_json::from_str(last)?)
        } else {
            Some(serde_json::from_str(&body)?)
        };
        Ok((status, new_sid, parsed))
    }

    async fn call_tool(
        &mut self,
        name: &str,
        arguments: Value,
    ) -> Result<Value, Box<dyn std::error::Error>> {
        let id = self.next_id;
        self.next_id += 1;
        let (status, _, body) = self
            .post(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            }))
            .await?;
        assert_eq!(status, StatusCode::OK);
        let resp = body.ok_or("empty tool response")?;
        Ok(resp["result"].clone())
    }
}

#[tokio::test]
async fn page_find_finds_search_button_excludes_sensitive_and_filters(
) -> Result<(), Box<dyn std::error::Error>> {
    let (handle, _actor_join) = EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, || {
        FindMockEngine(MockEngine::new())
    })?;
    let server =
        McpServerHandle::bind_with_browser(McpServerConfig::new(TEST_TOKEN), handle).await?;
    let mut mcp = McpTestClient::connect(&server).await?;

    let opened = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com/search" }))
        .await?;
    let tab_id = opened["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("missing tab_id")?
        .to_owned();

    // 1. Find "Search" button by query + role
    let found_btn = mcp
        .call_tool(
            "page_find",
            json!({ "tab_id": tab_id, "query": "search", "role": "button" }),
        )
        .await?;
    assert_eq!(found_btn["isError"], false);
    let body = &found_btn["structuredContent"];
    assert_eq!(body["tab_id"], tab_id);
    assert_eq!(body["total_matches"], 1);
    assert_eq!(body["truncated"], false);
    let matches = body["elements"].as_array().ok_or("missing elements")?;
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0]["role"], "button");
    assert_eq!(matches[0]["name"], "Search");
    let search_el_id = matches[0]["element_id"]
        .as_str()
        .ok_or("missing element_id")?
        .to_owned();
    let rev = body["document_revision"]
        .as_u64()
        .ok_or("missing document_revision")?;

    // ElementId from page_find must be registered and clickable.
    let clicked = mcp
        .call_tool(
            "page_click",
            json!({
                "tab_id": tab_id,
                "element_id": search_el_id,
                "expected_revision": rev
            }),
        )
        .await?;
    assert_eq!(clicked["isError"], false);

    // 2. Password and hidden fields are NEVER returned (even with no filters or matching query)
    let all_no_filter = mcp
        .call_tool("page_find", json!({ "tab_id": tab_id, "limit": 50 }))
        .await?;
    assert_eq!(all_no_filter["isError"], false);
    let all_els = all_no_filter["structuredContent"]["elements"]
        .as_array()
        .ok_or("missing elements")?;
    assert!(
        all_els
            .iter()
            .all(|el| el["name"] != "Password" && el["name"] != "csrf_token"),
        "password and hidden fields must never be returned"
    );

    let pass_query = mcp
        .call_tool(
            "page_find",
            json!({ "tab_id": tab_id, "query": "password" }),
        )
        .await?;
    assert_eq!(pass_query["isError"], false);
    assert_eq!(pass_query["structuredContent"]["total_matches"], 0);
    assert_eq!(
        pass_query["structuredContent"]["elements"]
            .as_array()
            .map(Vec::len),
        Some(0)
    );

    // 3. visible_only filtering and text filtering
    let with_hidden = mcp
        .call_tool(
            "page_find",
            json!({ "tab_id": tab_id, "text": "Search", "visible_only": false }),
        )
        .await?;
    assert_eq!(with_hidden["structuredContent"]["total_matches"], 3);

    let visible_only = mcp
        .call_tool(
            "page_find",
            json!({ "tab_id": tab_id, "text": "Search", "visible_only": true }),
        )
        .await?;
    assert_eq!(visible_only["structuredContent"]["total_matches"], 2);

    // 4. Default limit (20) and truncation metadata
    let default_limited = mcp
        .call_tool("page_find", json!({ "tab_id": tab_id, "role": "listitem" }))
        .await?;
    assert_eq!(default_limited["isError"], false);
    assert_eq!(default_limited["structuredContent"]["total_matches"], 25);
    assert_eq!(default_limited["structuredContent"]["truncated"], true);
    assert_eq!(
        default_limited["structuredContent"]["elements"]
            .as_array()
            .map(Vec::len),
        Some(20)
    );

    // 5. Explicit limit bounds: 0 and 51 must be rejected
    let zero_limit = mcp
        .call_tool("page_find", json!({ "tab_id": tab_id, "limit": 0 }))
        .await?;
    assert_eq!(zero_limit["structuredContent"]["code"], "INVALID_ARGUMENT");

    let over_limit = mcp
        .call_tool("page_find", json!({ "tab_id": tab_id, "limit": 51 }))
        .await?;
    assert_eq!(over_limit["structuredContent"]["code"], "INVALID_ARGUMENT");

    server.shutdown().await;
    drop(mcp);
    Ok(())
}
