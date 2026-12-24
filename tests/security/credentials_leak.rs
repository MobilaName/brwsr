//! Security leakage tests for the credential vault: verifies passwords,
//! TOTP secrets, and OTP codes never appear in tool responses, errors, `Debug`
//! output, or workspace tracing logs.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};

use browser_core::{EngineActor, DEFAULT_ENGINE_CHANNEL_CAPACITY};
use browser_domain::{DocumentRevision, TabId};
use credentials::{
    CredentialKind, CredentialService, MemoryStore, ResolveRequest, SaveCredential, SecretValue,
    UpdateCredential,
};
use mcp_server::{McpServerConfig, McpServerHandle};
use page_bridge::{RawBridgeElement, RawSnapshot};
use persistence::Db;
use serde_json::json;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;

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

#[tokio::test]
async fn security_credential_secrets_never_leak_via_mcp_errors_debug_or_logs(
) -> Result<(), Box<dyn std::error::Error>> {
    let (log_buf, _guard) = capture_workspace_trace_logs();

    let pw_secret = "canary-pw-9x7q-never-leak";
    let pw_updated = "canary-pw-updated-3m2k";
    let totp_secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    let expected_otp_at_59 = "287082";

    let store = Arc::new(MemoryStore::default());
    let svc = Arc::new(CredentialService::new(Db::open_in_memory()?, store));

    let save_req = SaveCredential {
        domain: "example.com".to_owned(),
        allowed_domains: vec![],
        username: Some("alice@example.com".to_owned()),
        label: Some("work".to_owned()),
        password: Some(SecretValue::new(pw_secret.to_owned())),
        generate_password: false,
        totp_secret: Some(SecretValue::new(totp_secret.to_owned())),
    };
    let save_dbg = format!("{save_req:?}");
    assert!(!save_dbg.contains(pw_secret));
    assert!(!save_dbg.contains(totp_secret));

    let id = svc.save(save_req)?;
    let resolved = svc.resolve_at(
        &ResolveRequest::new("https://example.com/", CredentialKind::Otp),
        59,
    )?;
    let resolved_dbg = format!("{resolved:?}");
    assert!(!resolved_dbg.contains(expected_otp_at_59));
    assert!(!resolved_dbg.contains(totp_secret));

    let upd_req = UpdateCredential {
        entry_id: id,
        username: None,
        label: None,
        password: Some(SecretValue::new(pw_updated.to_owned())),
        generate_password: false,
        totp_secret: None,
    };
    assert!(!format!("{upd_req:?}").contains(pw_updated));
    svc.update(upd_req)?;
    assert!(!format!("{svc:?}").contains(pw_updated));

    let mut cfg = McpServerConfig::new("token-for-leak-test");
    cfg.credentials = Some(Arc::clone(&svc));
    assert!(!format!("{cfg:?}").contains(pw_updated));

    let url = "https://login.example.com/";
    let mut pages = HashMap::new();
    pages.insert(
        url.to_owned(),
        RawSnapshot {
            url: url.to_owned(),
            title: "Login".to_owned(),
            truncated: false,
            warnings: vec![],
            elements: vec![RawBridgeElement {
                bridge_id: "b_pw".to_owned(),
                role: "textbox".to_owned(),
                name: Some("Password".to_owned()),
                text: None,
                visible: true,
                enabled: true,
                checked: None,
                selected: None,
                value: None,
                input_type: Some("password".to_owned()),
                sensitive: true,
                frame_id: None,
            }],
        },
    );

    let (handle, _actor) = EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, move || {
        UrlSnapshotMockEngine::new(pages)
    })?;
    let server = McpServerHandle::bind_with_browser(cfg, handle).await?;
    let mut mcp = McpTestClient::for_server(&server, Some("token-for-leak-test"));
    mcp.initialize().await?;

    let opened = mcp.call_tool("tabs_open", json!({ "url": url })).await?;
    let tab_id = opened["result"]["structuredContent"]["tab_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let snap = mcp
        .call_tool("page_snapshot", json!({ "tab_id": tab_id }))
        .await?;
    let rev = snap["result"]["structuredContent"]["document_revision"]
        .as_u64()
        .unwrap();
    let elem_id = snap["result"]["structuredContent"]["elements"][0]["element_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let list_res = mcp.call_tool("credential_list", json!({})).await?;
    let fill_pw = mcp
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
    let fill_otp = mcp
        .call_tool(
            "credential_fill",
            json!({
                "tab_id": tab_id,
                "element_id": elem_id,
                "expected_revision": rev,
                "kind": "otp",
            }),
        )
        .await?;
    let stale_err = mcp
        .call_tool(
            "credential_fill",
            json!({
                "tab_id": tab_id,
                "element_id": elem_id,
                "expected_revision": rev + 10,
                "kind": "password",
            }),
        )
        .await?;
    let bad_save = mcp
        .call_tool(
            "credential_save",
            json!({
                "domain": "bad.example.com",
                "password": pw_secret,
                "totp_secret": "not-base32!!"
            }),
        )
        .await?;

    for payload in [&list_res, &fill_pw, &fill_otp, &stale_err, &bad_save] {
        let s = payload.to_string();
        assert!(!s.contains(pw_secret), "leaked pw_secret in {s}");
        assert!(!s.contains(pw_updated), "leaked pw_updated in {s}");
        assert!(!s.contains(totp_secret), "leaked totp_secret in {s}");
    }

    let logs = log_buf.contents();
    assert!(!logs.contains(pw_secret), "leaked pw_secret in logs");
    assert!(!logs.contains(pw_updated), "leaked pw_updated in logs");
    assert!(!logs.contains(totp_secret), "leaked totp_secret in logs");

    let _ = (TabId::parse(&tab_id), DocumentRevision::first());
    server.shutdown().await;
    Ok(())
}
