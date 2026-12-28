use std::collections::HashMap;
use std::fs;
use std::path::Path;

use browser_domain::{BrowserError, EngineCapabilities, TabId};
use browser_engine::{
    BrowserEngine, EngineInfo, MockEngine, NavigationOutcome, ScreenshotData, ScreenshotOptions,
    SelectRequest, TabState,
};
use mcp_server::{ConnectionManifest, DEFAULT_MANIFEST_FILENAME};
use page_bridge::{
    ActionOutcome, BridgeRequest, BridgeResponse, RawReadResult, RawSnapshot, ReadRequest,
    ScrollRequest, SnapshotRequest, TypeRequest, WaitRequest,
};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, ORIGIN};
use reqwest::StatusCode;
use serde_json::{json, Value};

/// Minimal MCP Streamable HTTP client for security integration tests.
pub struct McpTestClient {
    client: reqwest::Client,
    pub endpoint: String,
    pub origin: String,
    pub token: Option<String>,
    session_id: String,
    next_id: u64,
}

impl McpTestClient {
    pub fn for_server(server: &mcp_server::McpServerHandle, token: Option<&str>) -> Self {
        let endpoint = server.endpoint_url();
        let origin = format!("http://{}", server.addr());
        Self {
            client: reqwest::Client::new(),
            endpoint,
            origin,
            token: token.map(str::to_owned),
            session_id: String::new(),
            next_id: 1,
        }
    }

    pub fn from_manifest_dir(
        dir: &Path,
    ) -> Result<(Self, ConnectionManifest), Box<dyn std::error::Error>> {
        let manifest_raw = fs::read_to_string(dir.join(DEFAULT_MANIFEST_FILENAME))?;
        let manifest: ConnectionManifest = serde_json::from_str(&manifest_raw)?;
        let token = manifest
            .token_file
            .as_deref()
            .map(|p| fs::read_to_string(p).map(|s| s.trim().to_owned()))
            .transpose()?;
        let origin = manifest.endpoint.trim_end_matches("/mcp").to_owned();
        let client = Self {
            client: reqwest::Client::new(),
            endpoint: manifest.endpoint.clone(),
            origin,
            token,
            session_id: String::new(),
            next_id: 1,
        };
        Ok((client, manifest))
    }

    pub async fn initialize(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let id = self.next_id;
        self.next_id += 1;
        let mut req = self
            .client
            .post(&self.endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .header(ORIGIN, &self.origin)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "security-test", "version": "0.1.0" }
                }
            }));
        if let Some(token) = &self.token {
            req = req.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        let resp = req.send().await?;
        assert_eq!(resp.status(), StatusCode::OK);
        self.session_id = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .ok_or("missing mcp-session-id")?
            .to_owned();

        let mut notif_req = self
            .client
            .post(&self.endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .header(ORIGIN, &self.origin)
            .header("mcp-session-id", &self.session_id)
            .json(&json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            }));
        if let Some(token) = &self.token {
            notif_req = notif_req.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        let notif = notif_req.send().await?;
        assert!(notif.status().is_success());
        Ok(())
    }

    pub async fn call_tool(
        &mut self,
        name: &str,
        arguments: Value,
    ) -> Result<Value, Box<dyn std::error::Error>> {
        let id = self.next_id;
        self.next_id += 1;
        let mut req = self
            .client
            .post(&self.endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .header(ORIGIN, &self.origin)
            .header("mcp-session-id", &self.session_id)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            }));
        if let Some(token) = &self.token {
            req = req.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        let resp = req.send().await?;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.text().await?;
        parse_mcp_body(&body)
    }
}

fn parse_mcp_body(body: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let trimmed = body.trim();
    if trimmed.starts_with('{') {
        return Ok(serde_json::from_str(trimmed)?);
    }
    for line in trimmed.lines() {
        if let Some(data) = line.strip_prefix("data:") {
            let candidate = data.trim();
            if candidate.starts_with('{') {
                return Ok(serde_json::from_str(candidate)?);
            }
        }
    }
    Err(format!("unable to parse MCP response body: {trimmed}").into())
}

/// `MockEngine` wrapper that serves configured `RawSnapshot`s by URL on tab
/// creation and navigation.
pub struct UrlSnapshotMockEngine {
    inner: MockEngine,
    pages: HashMap<String, RawSnapshot>,
}

impl UrlSnapshotMockEngine {
    pub fn new(pages: HashMap<String, RawSnapshot>) -> Self {
        Self {
            inner: MockEngine::new(),
            pages,
        }
    }

    fn apply_snapshot_for_url(&mut self, tab_id: TabId, url: &str) {
        if let Some(snap) = self.pages.get(url) {
            let _ = self.inner.set_tab_snapshot(tab_id, snap.clone());
        }
    }
}

impl BrowserEngine for UrlSnapshotMockEngine {
    fn capabilities(&self) -> EngineCapabilities {
        self.inner.capabilities()
    }
    fn engine_info(&self) -> EngineInfo {
        self.inner.engine_info()
    }
    fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
        let state = self.inner.create_tab(initial_url)?;
        if let Some(url) = initial_url {
            self.apply_snapshot_for_url(state.tab_id, url);
        }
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
    fn tab_state(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
        self.inner.tab_state(tab_id)
    }
    fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<NavigationOutcome, BrowserError> {
        let out = self.inner.navigate(tab_id, url)?;
        self.apply_snapshot_for_url(tab_id, url);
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
        request: &SnapshotRequest,
    ) -> Result<RawSnapshot, BrowserError> {
        self.inner.capture_snapshot(tab_id, request)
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
        response: &browser_domain::DialogResponse,
    ) -> Result<(), BrowserError> {
        self.inner.respond_dialog(tab_id, response)
    }
}
