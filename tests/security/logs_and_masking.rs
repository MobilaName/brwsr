use std::collections::HashMap;
use std::fs;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use app::lifecycle::{AppConfig, AppRuntime};
use browser_domain::{
    BrowserError, Capability, DeterministicRandom, DocumentRevision, ElementId, SnapshotLimits,
    TabId,
};
use page_bridge::{RawBridgeElement, RawReadResult, RawSnapshot};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, ORIGIN};
use reqwest::StatusCode;
use serde_json::json;
use snapshot::{ElementRegistry, SnapshotBuilder};
use tempfile::tempdir;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use transcription::{
    AudioSource, MockAudioCapture, MockTranscriber, TranscribedChunk, TranscriptionWorker,
    WorkerConfig,
};

use crate::support::{McpTestClient, UrlSnapshotMockEngine};

#[derive(Clone, Default)]
struct SharedLogBuffer {
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl SharedLogBuffer {
    fn contents(&self) -> String {
        let guard = self.bytes.lock().expect("lock log buffer");
        String::from_utf8_lossy(&guard).into_owned()
    }
}

impl io::Write for SharedLogBuffer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes
            .lock()
            .expect("lock log buffer")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SharedLogBuffer {
    type Writer = SharedLogBuffer;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn capture_workspace_trace_logs() -> (SharedLogBuffer, tracing::subscriber::DefaultGuard) {
    let log_buf = SharedLogBuffer::default();
    let targets = Targets::new()
        .with_default(tracing::Level::TRACE)
        // Third-party `rmcp` dumps full JSON-RPC payloads at TRACE level; filter it to INFO
        // while keeping all workspace crates at TRACE.
        .with_target("rmcp", tracing::Level::INFO);
    let subscriber = tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(log_buf.clone())
                .with_ansi(false),
        )
        .with(targets);
    let guard = tracing::subscriber::set_default(subscriber);
    (log_buf, guard)
}

#[test]
fn security_password_and_secret_values_never_appear_in_snapshots(
) -> Result<(), Box<dyn std::error::Error>> {
    let mut rng = DeterministicRandom::new(7);
    let tab_id = TabId::generate(&mut rng);
    let rev = DocumentRevision::first();
    let mut registry = ElementRegistry::new();

    let secret_pw = "hunter2-super-secret-pw";
    let secret_cc = "4111-2222-3333-4444";
    let secret_hidden = "csrf-hidden-token-999";

    let raw = RawSnapshot {
        url: "https://example.com/checkout".to_owned(),
        title: "Checkout".to_owned(),
        elements: vec![
            RawBridgeElement {
                bridge_id: "b_pw".to_owned(),
                role: "textbox".to_owned(),
                name: Some("Password".to_owned()),
                text: None,
                visible: true,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: false,
                input_type: Some("password".to_owned()),
                value: Some(secret_pw.to_owned()),
                frame_id: None,
            },
            RawBridgeElement {
                bridge_id: "b_cc".to_owned(),
                role: "textbox".to_owned(),
                name: Some("Credit Card Number".to_owned()),
                text: None,
                visible: true,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: false,
                input_type: Some("text".to_owned()),
                value: Some(secret_cc.to_owned()),
                frame_id: None,
            },
            RawBridgeElement {
                bridge_id: "b_hid".to_owned(),
                role: "textbox".to_owned(),
                name: Some("Hidden Token".to_owned()),
                text: None,
                visible: false,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: false,
                input_type: Some("hidden".to_owned()),
                value: Some(secret_hidden.to_owned()),
                frame_id: None,
            },
        ],
        truncated: false,
        warnings: vec![],
    };

    let snap = SnapshotBuilder::new(SnapshotLimits::default()).build(
        tab_id,
        rev,
        raw,
        &mut registry,
        &mut rng,
    )?;
    let json = serde_json::to_string(&snap)?;

    assert!(!json.contains(secret_pw), "password leaked into snapshot");
    assert!(
        !json.contains(secret_cc),
        "card number leaked into snapshot"
    );
    assert!(
        !json.contains(secret_hidden),
        "hidden input value leaked into snapshot"
    );
    Ok(())
}

#[tokio::test]
async fn security_secrets_absent_from_logs_manifest_and_error_reports(
) -> Result<(), Box<dyn std::error::Error>> {
    let (log_buf, _guard) = capture_workspace_trace_logs();

    let dir = tempdir()?;
    let page_url = "https://example.com/auth".to_owned();
    let secret_typed_password = "S3cr3t!TypedPassword#2026";
    let secret_form_password = "ExistingFormPassword#9876".to_owned();

    let mut pages = HashMap::new();
    pages.insert(
        page_url.clone(),
        RawSnapshot {
            url: page_url.clone(),
            title: "Auth".to_owned(),
            elements: vec![RawBridgeElement {
                bridge_id: "b_pw".to_owned(),
                role: "textbox".to_owned(),
                name: Some("Password".to_owned()),
                text: None,
                visible: true,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: true,
                input_type: Some("password".to_owned()),
                value: Some(secret_form_password.clone()),
                frame_id: None,
            }],
            truncated: false,
            warnings: vec![],
        },
    );

    {
        let db = persistence::Db::open(dir.path().join(app::lifecycle::DEFAULT_DB_FILENAME))?;
        let mut settings = db.settings().get()?;
        settings.mcp_port = None;
        db.settings().save(&settings)?;
    }

    let mut runtime = AppRuntime::boot_headless(AppConfig::new(dir.path()), move || {
        UrlSnapshotMockEngine::new(pages)
    })
    .await?;

    // Enable and rotate token, then verify neither old nor new token is logged.
    runtime.reset_auth()?;
    let initial_token = fs::read_to_string(runtime.token_file_path())?
        .trim()
        .to_owned();
    runtime.reset_auth()?;
    let rotated_token = fs::read_to_string(runtime.token_file_path())?
        .trim()
        .to_owned();
    assert_ne!(initial_token, rotated_token);

    let (mut mcp, _) = McpTestClient::from_manifest_dir(dir.path())?;
    mcp.token = Some(rotated_token.clone());

    // 1. Trigger unauthorized error with old token
    let unauth = reqwest::Client::new()
        .post(&mcp.endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header(ORIGIN, &mcp.origin)
        .header(AUTHORIZATION, format!("Bearer {initial_token}"))
        .json(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "sec", "version": "0.1" } }
        }))
        .send()
        .await?;
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Initialize valid MCP session
    mcp.initialize().await?;

    // 3. Open tab, snapshot password form, type secret password
    let open_resp = mcp
        .call_tool("tabs_open", json!({ "url": page_url }))
        .await?;
    let tab_id = open_resp["result"]["structuredContent"]["tab_id"]
        .as_str()
        .expect("tab_id")
        .to_owned();

    let snap_resp = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let snap_text = snap_resp.to_string();
    assert!(
        !snap_text.contains(&secret_form_password),
        "MCP snapshot must mask password value"
    );

    let elem_id = snap_resp["result"]["structuredContent"]["elements"][0]["element_id"]
        .as_str()
        .expect("element_id")
        .to_owned();
    let revision = snap_resp["result"]["structuredContent"]["document_revision"]
        .as_u64()
        .expect("document_revision");

    let type_resp = mcp
        .call_tool(
            "page_type",
            json!({
                "tab_id": tab_id,
                "element_id": elem_id,
                "text": secret_typed_password,
                "expected_revision": revision
            }),
        )
        .await?;
    assert_ne!(type_resp["result"]["isError"], json!(true));

    runtime.shutdown().await?;

    // Verify captured logs contain zero secrets.
    let logs = log_buf.contents();
    for secret in [
        initial_token.as_str(),
        rotated_token.as_str(),
        secret_typed_password,
        secret_form_password.as_str(),
        "Bearer ",
    ] {
        assert!(
            !logs.contains(secret),
            "logs must never contain secret `{secret}`"
        );
    }

    // Verify BrowserError::Display (crash/error surface) never exposes paths or stack traces.
    let mut rng = DeterministicRandom::new(9);
    let tab = TabId::generate(&mut rng);
    let elem = ElementId::generate(&mut rng);
    let errors = [
        BrowserError::Unauthorized,
        BrowserError::OriginRejected {
            origin: "https://evil.example".to_owned(),
        },
        BrowserError::TabNotFound { tab_id: tab },
        BrowserError::StaleElement {
            tab_id: tab,
            element_id: elem,
        },
        BrowserError::UnsupportedCapability {
            capability: Capability::Screenshot,
        },
    ];
    for err in errors {
        let msg = err.to_string();
        assert!(!msg.contains("/Users/"));
        assert!(!msg.contains("panicked at"));
        assert!(!msg.contains(&rotated_token));
    }

    Ok(())
}

#[tokio::test]
async fn security_transcript_text_never_appears_in_logs() -> Result<(), Box<dyn std::error::Error>>
{
    let (log_buf, _guard) = capture_workspace_trace_logs();

    let secret_system_phrase = "Confidential quarterly revenue is forty-two million";
    let secret_mic_phrase = "My temporary verification code is 918273";

    let capture = MockAudioCapture::new()
        .with_batch(AudioSource::System, vec![0.15_f32; 100])
        .with_batch(AudioSource::Microphone, vec![0.15_f32; 100]);

    let mut transcriber = MockTranscriber::new();
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 0,
        end_ms: 6,
        text: secret_system_phrase.to_owned(),
    }]));
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 0,
        end_ms: 6,
        text: secret_mic_phrase.to_owned(),
    }]));

    let transcription_handle = TranscriptionWorker::spawn(
        Box::new(capture),
        Box::new(transcriber),
        WorkerConfig {
            chunk_samples: 100,
            poll_interval: Duration::from_millis(10),
            ..WorkerConfig::default()
        },
    )?;

    let dir = tempdir()?;
    {
        let db = persistence::Db::open(dir.path().join(app::lifecycle::DEFAULT_DB_FILENAME))?;
        let mut settings = db.settings().get()?;
        settings.mcp_port = None;
        db.settings().save(&settings)?;
    }
    let runtime = AppRuntime::boot_headless_with_transcription(
        AppConfig::new(dir.path()),
        move || UrlSnapshotMockEngine::new(HashMap::new()),
        transcription_handle,
    )
    .await?;

    let (mut mcp, _) = McpTestClient::from_manifest_dir(dir.path())?;
    mcp.initialize().await?;

    let start_resp = mcp
        .call_tool(
            "transcription_start",
            json!({ "source": "both", "language": "en" }),
        )
        .await?;
    assert_ne!(start_resp["result"]["isError"], json!(true));
    let session_id = start_resp["result"]["structuredContent"]["session_id"]
        .as_str()
        .expect("session_id")
        .to_owned();

    // Poll briefly until both mock segments have been transcribed.
    let mut collected_texts = Vec::new();
    for _ in 0..20 {
        let read_resp = mcp
            .call_tool(
                "transcription_read",
                json!({ "session_id": session_id, "since_seq": 0, "limit": 50 }),
            )
            .await?;
        assert_ne!(read_resp["result"]["isError"], json!(true));
        if let Some(segments) = read_resp["result"]["structuredContent"]["segments"].as_array() {
            collected_texts = segments
                .iter()
                .filter_map(|seg| seg["text"].as_str().map(str::to_owned))
                .collect();
            if collected_texts.len() >= 2 {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    assert_eq!(
        collected_texts,
        vec![
            secret_system_phrase.to_owned(),
            secret_mic_phrase.to_owned()
        ],
        "transcription_read must return both spoken phrases"
    );

    let stop_resp = mcp
        .call_tool("transcription_stop", json!({ "session_id": session_id }))
        .await?;
    assert_ne!(stop_resp["result"]["isError"], json!(true));

    runtime.shutdown().await?;

    let logs = log_buf.contents();
    for forbidden in [
        secret_system_phrase,
        secret_mic_phrase,
        "forty-two million",
        "918273",
        "Confidential quarterly revenue",
        "temporary verification code",
    ] {
        assert!(
            !logs.contains(forbidden),
            "logs must never contain transcript text `{forbidden}`"
        );
    }

    Ok(())
}

#[tokio::test]
async fn security_page_read_text_never_appears_in_logs() -> Result<(), Box<dyn std::error::Error>> {
    let (log_buf, _guard) = capture_workspace_trace_logs();

    let secret_article_text = "CONFIDENTIAL_ARTICLE_BODY_ZXQ98123";

    struct ReadSecretMockEngine {
        inner: browser_engine::MockEngine,
        secret_markdown: String,
    }

    impl browser_engine::BrowserEngine for ReadSecretMockEngine {
        fn capabilities(&self) -> browser_domain::EngineCapabilities {
            self.inner.capabilities()
        }
        fn engine_info(&self) -> browser_engine::EngineInfo {
            self.inner.engine_info()
        }
        fn create_tab(
            &mut self,
            initial_url: Option<&str>,
        ) -> Result<browser_engine::TabState, BrowserError> {
            self.inner.create_tab(initial_url)
        }
        fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
            self.inner.close_tab(tab_id)
        }
        fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
            self.inner.focus_tab(tab_id)
        }
        fn list_tabs(&self) -> Result<Vec<browser_engine::TabState>, BrowserError> {
            self.inner.list_tabs()
        }
        fn navigate(
            &mut self,
            tab_id: TabId,
            url: &str,
        ) -> Result<browser_engine::NavigationOutcome, BrowserError> {
            self.inner.navigate(tab_id, url)
        }
        fn reload(
            &mut self,
            tab_id: TabId,
        ) -> Result<browser_engine::NavigationOutcome, BrowserError> {
            self.inner.reload(tab_id)
        }
        fn go_back(
            &mut self,
            tab_id: TabId,
        ) -> Result<browser_engine::NavigationOutcome, BrowserError> {
            self.inner.go_back(tab_id)
        }
        fn go_forward(
            &mut self,
            tab_id: TabId,
        ) -> Result<browser_engine::NavigationOutcome, BrowserError> {
            self.inner.go_forward(tab_id)
        }
        fn tab_state(&self, tab_id: TabId) -> Result<browser_engine::TabState, BrowserError> {
            self.inner.tab_state(tab_id)
        }
        fn eval_bridge(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::BridgeRequest,
        ) -> Result<page_bridge::BridgeResponse, BrowserError> {
            self.inner.eval_bridge(tab_id, request)
        }
        fn capture_snapshot(
            &mut self,
            tab_id: TabId,
            options: &page_bridge::SnapshotRequest,
        ) -> Result<RawSnapshot, BrowserError> {
            self.inner.capture_snapshot(tab_id, options)
        }
        fn read_page(
            &mut self,
            tab_id: TabId,
            _options: &page_bridge::ReadRequest,
        ) -> Result<RawReadResult, BrowserError> {
            let state = self.inner.tab_state(tab_id)?;
            Ok(RawReadResult {
                url: state.url,
                title: state.title,
                markdown: self.secret_markdown.clone(),
                truncated: false,
                char_count: self.secret_markdown.chars().count(),
                warnings: Vec::new(),
            })
        }
        fn click(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<page_bridge::ActionOutcome, BrowserError> {
            self.inner.click(tab_id, element_id)
        }
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<page_bridge::ActionOutcome, BrowserError> {
            self.inner.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
        ) -> Result<page_bridge::ActionOutcome, BrowserError> {
            self.inner.drag(tab_id, request)
        }
        fn type_text(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::TypeRequest,
        ) -> Result<page_bridge::ActionOutcome, BrowserError> {
            self.inner.type_text(tab_id, request)
        }
        fn press_key(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::PressKeyRequest,
        ) -> Result<page_bridge::ActionOutcome, BrowserError> {
            self.inner.press_key(tab_id, request)
        }
        fn scroll(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::ScrollRequest,
        ) -> Result<page_bridge::ActionOutcome, BrowserError> {
            self.inner.scroll(tab_id, request)
        }
        fn select(
            &mut self,
            tab_id: TabId,
            request: &browser_engine::SelectRequest,
        ) -> Result<page_bridge::ActionOutcome, BrowserError> {
            self.inner.select(tab_id, request)
        }
        fn wait(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::WaitRequest,
        ) -> Result<page_bridge::ActionOutcome, BrowserError> {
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
    }

    let dir = tempdir()?;
    {
        let db = persistence::Db::open(dir.path().join(app::lifecycle::DEFAULT_DB_FILENAME))?;
        let mut settings = db.settings().get()?;
        settings.mcp_port = None;
        db.settings().save(&settings)?;
    }
    let runtime =
        AppRuntime::boot_headless(AppConfig::new(dir.path()), move || ReadSecretMockEngine {
            inner: browser_engine::MockEngine::new(),
            secret_markdown: format!("# Confidential\n\n{secret_article_text}"),
        })
        .await?;
    let (mut mcp, _) = McpTestClient::from_manifest_dir(dir.path())?;
    mcp.initialize().await?;

    let opened = mcp
        .call_tool(
            "tabs_open",
            json!({ "url": "https://docs.example.test/private" }),
        )
        .await?;
    let tab_id_str = opened["result"]["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("tab_id")?;

    let resp = mcp
        .call_tool("page_read", json!({ "tab_id": tab_id_str }))
        .await?;
    assert_ne!(resp["result"]["isError"], json!(true));
    let returned_md = resp["result"]["structuredContent"]["markdown"]
        .as_str()
        .unwrap_or_default();
    assert!(returned_md.contains(secret_article_text));

    runtime.shutdown().await?;

    let logs = log_buf.contents();
    assert!(
        !logs.contains(secret_article_text),
        "logs must never contain raw extracted page_read text"
    );
    Ok(())
}

#[tokio::test]
async fn security_page_act_batch_typed_text_and_credentials_never_appear_in_logs(
) -> Result<(), Box<dyn std::error::Error>> {
    let (log_buf, _guard) = capture_workspace_trace_logs();
    let secret_typed = "batch-typed-secret-value-987654";
    let secret_pw = "batch-vault-secret-pw-123456";

    let dir = tempdir()?;
    {
        let db = persistence::Db::open(dir.path().join(app::lifecycle::DEFAULT_DB_FILENAME))?;
        let mut settings = db.settings().get()?;
        settings.mcp_port = None;
        db.settings().save(&settings)?;
    }
    let mut pages = HashMap::new();
    pages.insert(
        "https://example.com/login".to_owned(),
        RawSnapshot {
            url: "https://example.com/login".to_owned(),
            title: "Login".to_owned(),
            elements: vec![RawBridgeElement {
                bridge_id: "b_input".to_owned(),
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
            }],
            truncated: false,
            warnings: Vec::new(),
        },
    );
    let runtime = AppRuntime::boot_headless(AppConfig::new(dir.path()), move || {
        UrlSnapshotMockEngine::new(pages.clone())
    })
    .await?;
    let (mut mcp, _) = McpTestClient::from_manifest_dir(dir.path())?;
    mcp.initialize().await?;

    let saved = mcp
        .call_tool(
            "credential_save",
            json!({
                "domain": "example.com",
                "username": "alice",
                "password": secret_pw
            }),
        )
        .await?;
    assert_ne!(saved["result"]["isError"], json!(true));

    let opened = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com/login" }))
        .await?;
    let tab_id_str = opened["result"]["structuredContent"]["tab_id"]
        .as_str()
        .ok_or("tab_id")?;
    let snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id_str }))
        .await?;
    let rev = snap["result"]["structuredContent"]["document_revision"]
        .as_u64()
        .ok_or("document_revision")?;
    let el_id = snap["result"]["structuredContent"]["elements"][0]["element_id"]
        .as_str()
        .ok_or("element_id")?;

    let batch = mcp
        .call_tool(
            "page_act_batch",
            json!({
                "tab_id": tab_id_str,
                "expected_revision": rev,
                "steps": [
                    { "action": "type", "element_id": el_id, "text": secret_typed },
                    { "action": "credential_fill", "element_id": el_id, "kind": "password" }
                ]
            }),
        )
        .await?;
    assert_eq!(batch["result"]["isError"], json!(false));
    let resp_json = serde_json::to_string(&batch)?;
    assert!(!resp_json.contains(secret_typed));
    assert!(!resp_json.contains(secret_pw));

    runtime.shutdown().await?;

    let logs = log_buf.contents();
    assert!(
        !logs.contains(secret_typed),
        "logs must never contain page_act_batch typed text"
    );
    assert!(
        !logs.contains(secret_pw),
        "logs must never contain page_act_batch credential values"
    );
    Ok(())
}
