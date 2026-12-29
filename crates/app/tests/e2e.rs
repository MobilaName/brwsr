//! End-to-end tests for Brwsr over the real macOS desktop shell,
//! `WryEngine` (`WKWebView`), `AppRuntime`, and local MCP Streamable HTTP API.
//!
//! Uses `harness = false` because `tao`'s macOS `EventLoop` must run on the OS
//! main thread while the MCP client drives the browser over HTTP from Tokio.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("e2e: skipped on non-macOS host");
}

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    macos_e2e::run()
}

#[cfg(target_os = "macos")]
mod macos_e2e {
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::Path;
    use std::process::ExitCode;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use app::lifecycle::{AppConfig, AppRuntime};
    use app::shell::{run_desktop_shell, McpStatus, ShellConfig};
    use browser_engine::MockEngine;
    use mcp_server::{ConnectionManifest, DEFAULT_MANIFEST_FILENAME};
    use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, ORIGIN};
    use reqwest::StatusCode;
    use serde_json::{json, Value};
    use tempfile::tempdir;
    use transcription::{
        AudioSource, MockAudioCapture, MockTranscriber, TranscribedChunk, TranscriptionWorker,
        WorkerConfig, MODEL_NAME,
    };

    const FORM_HTML: &str = include_str!("../../../tests/fixtures/form.html");
    const PAGE2_HTML: &str = include_str!("../../../tests/fixtures/page2.html");
    const SPA_HTML: &str = include_str!("../../../tests/fixtures/spa.html");
    const DELAYED_HTML: &str = include_str!("../../../tests/fixtures/delayed.html");
    const SHADOW_DOM_HTML: &str = include_str!("../../../tests/fixtures/shadow_dom.html");
    const IFRAME_HTML: &str = include_str!("../../../tests/fixtures/iframe.html");
    const IFRAME_CHILD_HTML: &str = include_str!("../../../tests/fixtures/iframe_child.html");
    const DATEPICKER_HTML: &str = include_str!("../../../tests/fixtures/datepicker.html");

    struct FixtureServer {
        base_url: String,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl FixtureServer {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture server");
            listener
                .set_nonblocking(true)
                .expect("set nonblocking fixture listener");
            let addr = listener.local_addr().expect("fixture local_addr");
            let stop = Arc::new(AtomicBool::new(false));
            let stop_flag = Arc::clone(&stop);

            let handle = thread::spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            thread::spawn(move || {
                                let _ = stream.set_nonblocking(false);
                                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                                let mut buf = [0u8; 2048];
                                let n = stream.read(&mut buf).unwrap_or(0);
                                if n == 0 {
                                    return;
                                }
                                let req = String::from_utf8_lossy(&buf[..n]);
                                let target = req
                                    .lines()
                                    .next()
                                    .and_then(|line| line.split_whitespace().nth(1))
                                    .unwrap_or("/");
                                let (status, body) = serve_fixture_route(target);
                                let resp = format!(
                                    "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                );
                                let _ = stream.write_all(resp.as_bytes());
                                let _ = stream.flush();
                            });
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            });

            Self {
                base_url: format!("http://{addr}"),
                stop,
                handle: Some(handle),
            }
        }
    }

    impl Drop for FixtureServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn serve_fixture_route(target: &str) -> (&'static str, String) {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        match path {
            "/form" => ("200 OK", FORM_HTML.to_owned()),
            "/page2" => ("200 OK", PAGE2_HTML.to_owned()),
            "/spa" | "/spa/settings" => ("200 OK", SPA_HTML.to_owned()),
            "/shadow-dom" => ("200 OK", SHADOW_DOM_HTML.to_owned()),
            "/iframe" => ("200 OK", IFRAME_HTML.to_owned()),
            "/iframe-child" => ("200 OK", IFRAME_CHILD_HTML.to_owned()),
            "/datepicker" => ("200 OK", DATEPICKER_HTML.to_owned()),
            "/iframe-child-reloaded" => (
                "200 OK",
                "<!doctype html><html><head><meta charset=\"utf-8\"><title>Reloaded</title></head><body><button id=\"reloaded-btn\" type=\"button\">Reloaded Frame</button></body></html>".to_owned(),
            ),
            "/delayed" => {
                thread::sleep(Duration::from_millis(150));
                ("200 OK", DELAYED_HTML.to_owned())
            }
            "/large" => {
                let count = query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix("count="))
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(2200);
                ("200 OK", build_large_dom_html(count))
            }
            _ => ("404 Not Found", "<h1>404 Not Found</h1>".to_owned()),
        }
    }

    fn build_large_dom_html(count: usize) -> String {
        use std::fmt::Write as _;
        let mut out = String::with_capacity(count * 48 + 256);
        out.push_str(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Large DOM</title></head><body><h1>Large DOM</h1><div id=\"items\">",
        );
        for i in 0..count {
            let _ = write!(out, "<button id=\"b{i}\" type=\"button\">Item {i}</button>");
        }
        out.push_str("</div></body></html>");
        out
    }

    fn extract_json_rpc_payload(content_type: &str, body: &str) -> Value {
        if content_type.contains("text/event-stream") {
            let last = body
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(str::trim)
                .rfind(|line| !line.is_empty())
                .expect("SSE response must contain a data event");
            serde_json::from_str(last).expect("valid JSON-RPC SSE payload")
        } else {
            serde_json::from_str(body).expect("valid JSON-RPC payload")
        }
    }

    struct McpClient {
        client: reqwest::Client,
        endpoint: String,
        origin: String,
        token: Option<String>,
        session_id: Option<String>,
        next_id: u64,
    }

    impl McpClient {
        async fn connect_from_manifest(manifest_path: &Path) -> Self {
            let manifest_raw = fs::read_to_string(manifest_path).expect("read manifest");
            let manifest: ConnectionManifest =
                serde_json::from_str(&manifest_raw).expect("parse manifest");
            let token = manifest.token_file.as_deref().map(|path| {
                let tok = fs::read_to_string(path)
                    .expect("read token_file")
                    .trim()
                    .to_owned();
                assert!(!tok.is_empty(), "bearer token must not be empty");
                assert!(
                    !manifest_raw.contains(&tok),
                    "manifest must never contain the bearer token"
                );
                tok
            });

            let origin = manifest
                .endpoint
                .strip_suffix("/mcp")
                .expect("endpoint ends with /mcp")
                .to_owned();
            let client = reqwest::Client::new();

            let init_req = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "e2e-harness", "version": "0.1.0" }
                }
            });
            let (status, session_id, init_resp) = Self::post_raw(
                &client,
                &manifest.endpoint,
                &origin,
                token.as_deref(),
                None,
                &init_req,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "initialize failed: {init_resp:?}");

            let notif = json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            });
            let (notif_status, _, _) = Self::post_raw(
                &client,
                &manifest.endpoint,
                &origin,
                token.as_deref(),
                session_id.as_deref(),
                &notif,
            )
            .await;
            assert!(
                notif_status.is_success(),
                "notifications/initialized failed"
            );

            Self {
                client,
                endpoint: manifest.endpoint,
                origin,
                token,
                session_id,
                next_id: 2,
            }
        }

        async fn post_raw(
            client: &reqwest::Client,
            endpoint: &str,
            origin: &str,
            token: Option<&str>,
            session_id: Option<&str>,
            payload: &Value,
        ) -> (StatusCode, Option<String>, Option<Value>) {
            let mut builder = client
                .post(endpoint)
                .header(CONTENT_TYPE, "application/json")
                .header(ACCEPT, "application/json, text/event-stream")
                .header(ORIGIN, origin)
                .json(payload);
            if let Some(tok) = token {
                builder = builder.header(AUTHORIZATION, format!("Bearer {tok}"));
            }
            if let Some(sid) = session_id {
                builder = builder.header("mcp-session-id", sid);
            }
            let resp = builder.send().await.expect("send MCP HTTP request");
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
            let body = resp.text().await.expect("read MCP response body");
            let parsed = if body.trim().is_empty() {
                None
            } else {
                Some(extract_json_rpc_payload(&ct, &body))
            };
            (status, new_sid, parsed)
        }

        async fn call_tool_raw(&mut self, name: &str, arguments: Value) -> Value {
            let id = self.next_id;
            self.next_id += 1;
            let payload = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": name,
                    "arguments": arguments,
                }
            });
            let (status, _, body) = Self::post_raw(
                &self.client,
                &self.endpoint,
                &self.origin,
                self.token.as_deref(),
                self.session_id.as_deref(),
                &payload,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "HTTP status for {name}: {body:?}");
            body.expect("tools/call must return JSON-RPC response")
        }

        async fn call_tool_json(
            &mut self,
            name: &str,
            arguments: Value,
            expect_err: bool,
        ) -> Value {
            let resp = self.call_tool_raw(name, arguments).await;
            assert!(
                resp.get("error").is_none(),
                "unexpected JSON-RPC error for {name}: {resp}"
            );
            let result = resp.get("result").expect("result present");
            let is_err = result.get("isError").and_then(Value::as_bool) == Some(true);
            assert_eq!(
                is_err, expect_err,
                "unexpected isError={is_err} (expected {expect_err}) for {name}: {result}"
            );
            let text = result["content"][0]["text"]
                .as_str()
                .expect("tool content[0].text must be string");
            serde_json::from_str(text).expect("tool result text must be JSON")
        }

        async fn call_tool_ok(&mut self, name: &str, arguments: Value) -> Value {
            self.call_tool_json(name, arguments, false).await
        }

        async fn call_tool_err(&mut self, name: &str, arguments: Value) -> Value {
            self.call_tool_json(name, arguments, true).await
        }
    }

    async fn wait_for_manifest(path: &Path, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if path.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("timed out waiting for manifest at {}", path.display());
    }

    fn find_element<'a>(snapshot: &'a Value, needle: &str) -> &'a Value {
        snapshot["elements"]
            .as_array()
            .expect("snapshot.elements array")
            .iter()
            .find(|el| {
                el["name"].as_str().is_some_and(|n| n.contains(needle))
                    || el["text"].as_str().is_some_and(|t| t.contains(needle))
            })
            .unwrap_or_else(|| panic!("element matching '{needle}' not found in {snapshot}"))
    }

    async fn wait_and_snapshot(mcp: &mut McpClient, tab_id: &str) -> Value {
        mcp.call_tool_ok(
            "page_wait",
            json!({ "tab_id": tab_id, "condition": "navigation_complete", "timeout_ms": 5000 }),
        )
        .await;
        mcp.call_tool_ok("page_snapshot", json!({ "tab_id": tab_id }))
            .await
    }

    async fn verify_form_and_masking(mcp: &mut McpClient, form_url: &str) -> (String, String, u64) {
        let opened = mcp
            .call_tool_ok("tabs_open", json!({ "url": form_url }))
            .await;
        let tab_id = opened["tab_id"]
            .as_str()
            .expect("tabs_open returns tab_id")
            .to_owned();

        mcp.call_tool_ok(
            "page_wait",
            json!({ "tab_id": tab_id, "condition": "dom_ready", "timeout_ms": 5000 }),
        )
        .await;

        let snap1 = mcp
            .call_tool_ok("page_snapshot", json!({ "tab_id": tab_id }))
            .await;
        let snap1_raw = snap1.to_string();
        assert!(
            !snap1_raw.contains("hunter2-secret-pw"),
            "password value must be masked in snapshot: {snap1_raw}"
        );
        assert!(
            !snap1_raw.contains("4111-1111-1111-9999"),
            "payment card value must be masked in snapshot: {snap1_raw}"
        );

        let rev1 = snap1["document_revision"].as_u64().expect("revision");
        let customer_id = find_element(&snap1, "Customer Name")["element_id"]
            .as_str()
            .expect("customer element_id")
            .to_owned();
        let submit_id = find_element(&snap1, "Submit Order")["element_id"]
            .as_str()
            .expect("submit element_id")
            .to_owned();

        mcp.call_tool_ok(
            "page_type",
            json!({
                "tab_id": tab_id,
                "element_id": customer_id,
                "text": "Alice",
                "expected_revision": rev1,
            }),
        )
        .await;
        mcp.call_tool_ok(
            "page_click",
            json!({
                "tab_id": tab_id,
                "element_id": submit_id,
                "expected_revision": rev1,
            }),
        )
        .await;
        let snap_dyn = mcp
            .call_tool_ok(
                "page_snapshot",
                json!({ "tab_id": tab_id, "include_non_interactive": true }),
            )
            .await;
        let _receipt_btn = find_element(&snap_dyn, "View Receipt for Alice");
        let _status_el = find_element(&snap_dyn, "submitted:Alice");

        (tab_id, submit_id, rev1)
    }

    async fn verify_shadow_dom(mcp: &mut McpClient, tab_id: &str, shadow_url: &str) {
        mcp.call_tool_ok(
            "page_navigate",
            json!({ "tab_id": tab_id, "url": shadow_url }),
        )
        .await;
        let snap = wait_and_snapshot(mcp, tab_id).await;
        let snap_raw = snap.to_string();
        assert!(
            !snap_raw.contains("shadow-pw-secret"),
            "shadow password value must be masked: {snap_raw}"
        );
        assert!(
            !snap_raw.contains("Closed Secret"),
            "closed shadow DOM content should not be pierced: {snap_raw}"
        );
        let warnings = snap["warnings"].as_array().expect("snapshot.warnings");
        assert!(
            warnings
                .iter()
                .any(|w| w.as_str() == Some("closed shadow DOM skipped")),
            "expected closed shadow DOM warning in {warnings:?}"
        );

        let elements = snap["elements"].as_array().expect("snapshot.elements");
        let slotted_count = elements
            .iter()
            .filter(|el| el["name"].as_str() == Some("Slotted Extra"))
            .count();
        assert_eq!(
            slotted_count, 1,
            "slotted element must be registered exactly once: {snap}"
        );

        let rev = snap["document_revision"].as_u64().expect("revision");
        let pw_el = find_element(&snap, "Shadow Password");
        assert_eq!(pw_el["sensitive"], json!(true));
        assert!(pw_el.get("value").is_none() || pw_el["value"].is_null());

        let name_id = find_element(&snap, "Shadow Customer")["element_id"]
            .as_str()
            .expect("shadow customer id")
            .to_owned();
        let role_id = find_element(&snap, "Shadow Role")["element_id"]
            .as_str()
            .expect("shadow role id")
            .to_owned();
        let hover_id = find_element(&snap, "Hover Shadow")["element_id"]
            .as_str()
            .expect("shadow hover id")
            .to_owned();
        let submit_id = find_element(&snap, "Submit Shadow")["element_id"]
            .as_str()
            .expect("shadow submit id")
            .to_owned();
        let nested_id = find_element(&snap, "Nested Action")["element_id"]
            .as_str()
            .expect("nested action id")
            .to_owned();

        mcp.call_tool_ok(
            "page_type",
            json!({
                "tab_id": tab_id,
                "element_id": name_id,
                "text": "Bob",
                "expected_revision": rev,
            }),
        )
        .await;
        mcp.call_tool_ok(
            "page_select_option",
            json!({
                "tab_id": tab_id,
                "element_id": role_id,
                "label": "Editor",
                "expected_revision": rev,
            }),
        )
        .await;
        let hover_res = mcp
            .call_tool_ok(
                "page_hover",
                json!({
                    "tab_id": tab_id,
                    "element_id": hover_id,
                    "expected_revision": rev,
                }),
            )
            .await;
        assert_eq!(hover_res["dom_changed"], json!(true));

        mcp.call_tool_ok(
            "page_click",
            json!({
                "tab_id": tab_id,
                "element_id": submit_id,
                "expected_revision": rev,
            }),
        )
        .await;
        mcp.call_tool_ok(
            "page_click",
            json!({
                "tab_id": tab_id,
                "element_id": nested_id,
                "expected_revision": rev,
            }),
        )
        .await;

        let after = mcp
            .call_tool_ok(
                "page_snapshot",
                json!({ "tab_id": tab_id, "include_non_interactive": true }),
            )
            .await;
        let _status = find_element(&after, "shadow-submitted:Bob:editor");
        let _nested = find_element(&after, "Nested Clicked");
    }

    async fn wait_for_snapshot_element(mcp: &mut McpClient, tab_id: &str, label: &str) -> Value {
        for _ in 0..40 {
            let snap = mcp
                .call_tool_ok("page_snapshot", json!({ "tab_id": tab_id }))
                .await;
            let found = snap["elements"]
                .as_array()
                .map(|arr| {
                    arr.iter().any(|el| {
                        el["name"].as_str() == Some(label) || el["text"].as_str() == Some(label)
                    })
                })
                .unwrap_or(false);
            if found {
                return snap;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("timed out waiting for snapshot element '{label}'");
    }

    async fn verify_iframes(mcp: &mut McpClient, tab_id: &str, iframe_url: &str) {
        mcp.call_tool_ok(
            "page_navigate",
            json!({ "tab_id": tab_id, "url": iframe_url }),
        )
        .await;
        let _ = wait_and_snapshot(mcp, tab_id).await;
        let snap = wait_for_snapshot_element(mcp, tab_id, "Nested Frame Action").await;
        let snap_raw = snap.to_string();
        assert!(
            !snap_raw.contains("iframe-pw-secret"),
            "iframe password value must be masked: {snap_raw}"
        );
        assert!(
            !snap_raw.contains("Cross Secret"),
            "cross-origin/sandboxed iframe content must not be traversed: {snap_raw}"
        );
        let warnings = snap["warnings"].as_array().expect("snapshot.warnings");
        assert!(
            warnings
                .iter()
                .any(|w| w.as_str() == Some("cross_origin_iframe_skipped: 1")),
            "expected cross_origin_iframe_skipped: 1 warning in {warnings:?}"
        );

        let rev = snap["document_revision"].as_u64().expect("revision");
        let pw_el = find_element(&snap, "Frame Password");
        assert_eq!(pw_el["sensitive"], json!(true));
        assert!(pw_el.get("value").is_none() || pw_el["value"].is_null());

        let user_id = find_element(&snap, "Frame User")["element_id"]
            .as_str()
            .expect("frame user id")
            .to_owned();
        let role_id = find_element(&snap, "Frame Role")["element_id"]
            .as_str()
            .expect("frame role id")
            .to_owned();
        let hover_id = find_element(&snap, "Hover Frame")["element_id"]
            .as_str()
            .expect("frame hover id")
            .to_owned();
        let submit_id = find_element(&snap, "Submit Frame")["element_id"]
            .as_str()
            .expect("frame submit id")
            .to_owned();
        let nested_id = find_element(&snap, "Nested Frame Action")["element_id"]
            .as_str()
            .expect("nested frame id")
            .to_owned();
        let show_delayed_id = find_element(&snap, "Show Delayed")["element_id"]
            .as_str()
            .expect("show delayed id")
            .to_owned();
        let delayed_id = find_element(&snap, "Delayed Frame Btn")["element_id"]
            .as_str()
            .expect("delayed frame btn id")
            .to_owned();

        mcp.call_tool_ok(
            "page_type",
            json!({
                "tab_id": tab_id,
                "element_id": user_id,
                "text": "Carol",
                "expected_revision": rev,
            }),
        )
        .await;
        mcp.call_tool_ok(
            "page_select_option",
            json!({
                "tab_id": tab_id,
                "element_id": role_id,
                "label": "Author",
                "expected_revision": rev,
            }),
        )
        .await;
        let hover_res = mcp
            .call_tool_ok(
                "page_hover",
                json!({
                    "tab_id": tab_id,
                    "element_id": hover_id,
                    "expected_revision": rev,
                }),
            )
            .await;
        assert_eq!(hover_res["dom_changed"], json!(true));

        mcp.call_tool_ok(
            "page_click",
            json!({
                "tab_id": tab_id,
                "element_id": submit_id,
                "expected_revision": rev,
            }),
        )
        .await;
        mcp.call_tool_ok(
            "page_click",
            json!({
                "tab_id": tab_id,
                "element_id": nested_id,
                "expected_revision": rev,
            }),
        )
        .await;
        mcp.call_tool_ok(
            "page_click",
            json!({
                "tab_id": tab_id,
                "element_id": show_delayed_id,
                "expected_revision": rev,
            }),
        )
        .await;
        mcp.call_tool_ok(
            "page_wait",
            json!({
                "tab_id": tab_id,
                "condition": "element_visible",
                "element_id": delayed_id,
                "timeout_ms": 2000,
            }),
        )
        .await;

        let after = mcp
            .call_tool_ok(
                "page_snapshot",
                json!({ "tab_id": tab_id, "include_non_interactive": true }),
            )
            .await;
        let _status = find_element(&after, "frame-submitted:Carol:author");
        let _nested = find_element(&after, "Nested Frame Clicked");

        // Navigate the iframe and verify old iframe handles are invalidated.
        let after_rev = after["document_revision"].as_u64().expect("after revision");
        let nav_id = find_element(&after, "Navigate Frame")["element_id"]
            .as_str()
            .expect("navigate frame id")
            .to_owned();
        mcp.call_tool_ok(
            "page_click",
            json!({
                "tab_id": tab_id,
                "element_id": nav_id,
                "expected_revision": after_rev,
            }),
        )
        .await;
        let _reloaded = wait_for_snapshot_element(mcp, tab_id, "Reloaded Frame").await;
        let stale_err = mcp
            .call_tool_err(
                "page_click",
                json!({
                    "tab_id": tab_id,
                    "element_id": submit_id,
                    "expected_revision": rev,
                }),
            )
            .await;
        assert!(
            !stale_err.to_string().is_empty(),
            "stale iframe handle must fail after iframe navigation"
        );
    }

    async fn verify_navigation_and_history(
        mcp: &mut McpClient,
        tab_id: &str,
        page2_url: &str,
        stale_element_id: &str,
        stale_revision: u64,
    ) {
        mcp.call_tool_ok(
            "page_navigate",
            json!({ "tab_id": tab_id, "url": page2_url }),
        )
        .await;
        let snap2 = wait_and_snapshot(mcp, tab_id).await;
        assert_eq!(snap2["title"], json!("E2E Page Two"));
        let _page2_btn = find_element(&snap2, "Page Two Button");

        let stale_err = mcp
            .call_tool_err(
                "page_click",
                json!({
                    "tab_id": tab_id,
                    "element_id": stale_element_id,
                    "expected_revision": stale_revision,
                }),
            )
            .await;
        assert_eq!(stale_err["code"], json!("STALE_ELEMENT"));

        mcp.call_tool_ok("page_back", json!({ "tab_id": tab_id }))
            .await;
        let snap_back = wait_and_snapshot(mcp, tab_id).await;
        assert_eq!(snap_back["title"], json!("E2E Form & Sensitive Fields"));

        mcp.call_tool_ok("page_forward", json!({ "tab_id": tab_id }))
            .await;
        let snap_fwd = wait_and_snapshot(mcp, tab_id).await;
        assert_eq!(snap_fwd["title"], json!("E2E Page Two"));
    }

    async fn verify_delayed_and_spa(
        mcp: &mut McpClient,
        tab_id: &str,
        delayed_url: &str,
        spa_url: &str,
    ) {
        mcp.call_tool_ok(
            "page_navigate",
            json!({ "tab_id": tab_id, "url": delayed_url }),
        )
        .await;
        let snap_delayed = wait_and_snapshot(mcp, tab_id).await;
        assert_eq!(snap_delayed["title"], json!("E2E Delayed Page"));
        let _delayed_btn = find_element(&snap_delayed, "Delayed Ready");

        mcp.call_tool_ok("page_navigate", json!({ "tab_id": tab_id, "url": spa_url }))
            .await;
        let snap_spa1 = wait_and_snapshot(mcp, tab_id).await;
        assert_eq!(snap_spa1["title"], json!("E2E SPA Home"));
        let spa_rev = snap_spa1["document_revision"].as_u64().expect("spa rev");
        let spa_btn = find_element(&snap_spa1, "Go to SPA Settings")["element_id"]
            .as_str()
            .expect("spa nav button")
            .to_owned();
        mcp.call_tool_ok(
            "page_click",
            json!({
                "tab_id": tab_id,
                "element_id": spa_btn,
                "expected_revision": spa_rev,
            }),
        )
        .await;
        let snap_spa2 = mcp
            .call_tool_ok(
                "page_snapshot",
                json!({ "tab_id": tab_id, "include_non_interactive": true }),
            )
            .await;
        assert_eq!(snap_spa2["title"], json!("E2E SPA Settings"));
        assert!(
            snap_spa2["url"]
                .as_str()
                .is_some_and(|u| u.ends_with("/spa/settings")),
            "SPA pushState URL must update: {snap_spa2}"
        );
        let _spa_heading = find_element(&snap_spa2, "SPA Settings");
    }

    async fn verify_datepicker_flow(mcp: &mut McpClient, tab_id: &str, datepicker_url: &str) {
        mcp.call_tool_ok(
            "page_navigate",
            json!({ "tab_id": tab_id, "url": datepicker_url }),
        )
        .await;
        mcp.call_tool_ok(
            "page_wait",
            json!({ "tab_id": tab_id, "condition": "navigation_complete", "timeout_ms": 5000 }),
        )
        .await;
        // Reset the shared 20 req/s snapshot/screenshot rate-limit window after prior e2e suites.
        tokio::time::sleep(Duration::from_millis(1100)).await;

        let mut tool_calls = 0usize;

        // 1. Default snapshot reaches >16-level deep datepicker cells and collapses duplicate cell/gridcell.
        let snap1 = mcp
            .call_tool_ok("page_snapshot", json!({ "tab_id": tab_id }))
            .await;
        tool_calls += 1;
        let rev1 = snap1["document_revision"].as_u64().expect("rev1");
        let els1 = snap1["elements"].as_array().expect("snap1 elements");
        let jan17_matches: Vec<&Value> = els1
            .iter()
            .filter(|el| el["name"].as_str() == Some("January 17, 2026"))
            .collect();
        assert_eq!(
            jan17_matches.len(),
            1,
            "expected collapsed single element for January 17, 2026 in default snapshot: {snap1}"
        );
        let _next_month_btn = find_element(&snap1, "Next month");
        let amsterdam_id = find_element(&snap1, "Amsterdam")["element_id"]
            .as_str()
            .expect("amsterdam option element_id")
            .to_owned();

        // 2. Select destination from listbox.
        let select_res = mcp
            .call_tool_ok(
                "page_click",
                json!({
                    "tab_id": tab_id,
                    "element_id": amsterdam_id,
                    "expected_revision": rev1,
                }),
            )
            .await;
        tool_calls += 1;
        assert_eq!(select_res["performed"], json!(true));

        // 3. focus: "popup" scopes to the topmost open dialog subtree.
        let popup_snap = mcp
            .call_tool_ok(
                "page_snapshot",
                json!({ "tab_id": tab_id, "focus": "popup" }),
            )
            .await;
        tool_calls += 1;
        let rev_popup = popup_snap["document_revision"].as_u64().expect("rev_popup");
        let jan17_id = find_element(&popup_snap, "January 17, 2026")["element_id"]
            .as_str()
            .expect("jan17 element_id")
            .to_owned();
        let popup_els = popup_snap["elements"].as_array().expect("popup elements");
        assert!(
            popup_els
                .iter()
                .all(|el| el["name"].as_str() != Some("Search")),
            "focus: popup must not include outer Search button: {popup_snap}"
        );

        // 4. Click January 17, 2026 (re-renders calendar body -> dom_changed + effect).
        let click1 = mcp
            .call_tool_ok(
                "page_click",
                json!({
                    "tab_id": tab_id,
                    "element_id": jan17_id,
                    "expected_revision": rev_popup,
                }),
            )
            .await;
        tool_calls += 1;
        assert_eq!(click1["performed"], json!(true));
        assert_eq!(click1["dom_changed"], json!(true));
        assert!(
            click1.get("effect").is_some(),
            "page_click must report effect: {click1}"
        );

        // 5. Re-snapshot: revision bumped, capture Search button ID before next calendar mutation.
        let snap2 = mcp
            .call_tool_ok("page_snapshot", json!({ "tab_id": tab_id }))
            .await;
        tool_calls += 1;
        let rev2 = snap2["document_revision"].as_u64().expect("rev2");
        assert!(
            rev2 > rev_popup,
            "expected document_revision to advance after calendar re-render ({rev_popup} -> {rev2})"
        );
        let search_btn_id_before_click2 = find_element(&snap2, "Search")["element_id"]
            .as_str()
            .expect("search button after")
            .to_owned();
        let jan19_id = find_element(&snap2, "January 19, 2026")["element_id"]
            .as_str()
            .expect("jan19 element_id")
            .to_owned();

        // 6. Click January 19, 2026.
        let click2 = mcp
            .call_tool_ok(
                "page_click",
                json!({
                    "tab_id": tab_id,
                    "element_id": jan19_id,
                    "expected_revision": rev2,
                }),
            )
            .await;
        tool_calls += 1;
        assert_eq!(click2["performed"], json!(true), "click2: {click2}");
        assert_eq!(click2["dom_changed"], json!(true), "click2: {click2}");

        // 7. Use page_find to locate Search button and verify stable ID across DOM mutation.
        let found = mcp
            .call_tool_ok(
                "page_find",
                json!({
                    "tab_id": tab_id,
                    "query": "Search",
                    "role": "button",
                }),
            )
            .await;
        tool_calls += 1;
        let rev3 = found["document_revision"].as_u64().expect("rev3");
        let found_els = found["elements"].as_array().expect("page_find elements");
        assert!(
            !found_els.is_empty(),
            "page_find must find Search button: {found}"
        );
        let found_search_id = find_element(&found, "Search")["element_id"]
            .as_str()
            .expect("found search id")
            .to_owned();
        assert_eq!(
            found_search_id, search_btn_id_before_click2,
            "untouched Search button must keep stable element_id across calendar mutation"
        );

        // 8. Click Search button.
        let click_search = mcp
            .call_tool_ok(
                "page_click",
                json!({
                    "tab_id": tab_id,
                    "element_id": found_search_id,
                    "expected_revision": rev3,
                }),
            )
            .await;
        tool_calls += 1;
        assert_eq!(click_search["performed"], json!(true));
        assert!(
            tool_calls <= 8,
            "datepicker search flow should complete in <= 8 MCP tool calls (used {tool_calls})"
        );

        // Verify submitted summary text outside the 8-call interaction budget.
        mcp.call_tool_ok(
            "page_wait",
            json!({
                "tab_id": tab_id,
                "condition": "text_present",
                "text": "Search: Amsterdam | Selected: 17 -> 19",
                "timeout_ms": 2000,
            }),
        )
        .await;
    }

    async fn verify_screenshot(mcp: &mut McpClient, tab_id: &str) {
        let shot_resp = mcp
            .call_tool_raw(
                "page_screenshot",
                json!({ "tab_id": tab_id, "format": "png" }),
            )
            .await;
        assert!(
            shot_resp.get("error").is_none(),
            "unexpected JSON-RPC error for page_screenshot: {shot_resp}"
        );
        let shot_result = shot_resp.get("result").expect("screenshot result");
        assert_ne!(
            shot_result.get("isError").and_then(Value::as_bool),
            Some(true),
            "unexpected tool error for page_screenshot: {shot_result}"
        );
        let shot_block = &shot_result["content"][0];
        assert_eq!(shot_block["type"], json!("image"));
        assert_eq!(shot_block["mimeType"], json!("image/png"));
        let png_b64 = shot_block["data"]
            .as_str()
            .expect("screenshot content[0].data");
        assert!(
            png_b64.starts_with("iVBORw0KGgo"),
            "screenshot must be PNG base64"
        );
    }

    async fn verify_large_dom_and_tab_close(mcp: &mut McpClient, tab_id: &str, large_url: &str) {
        mcp.call_tool_ok(
            "page_navigate",
            json!({ "tab_id": tab_id, "url": large_url }),
        )
        .await;
        let snap_500 = wait_and_snapshot(mcp, tab_id).await;
        let count_500 = snap_500["elements"].as_array().expect("elements").len();
        assert_eq!(count_500, 500, "default snapshot cap must be 500");
        assert_eq!(snap_500["truncated"], json!(true));

        let snap_2000 = mcp
            .call_tool_ok(
                "page_snapshot",
                json!({ "tab_id": tab_id, "max_elements": 2000 }),
            )
            .await;
        let count_2000 = snap_2000["elements"].as_array().expect("elements").len();
        assert_eq!(count_2000, 2000, "max_elements=2000 cap must be 2000");
        assert_eq!(snap_2000["truncated"], json!(true));

        let limit_err = mcp
            .call_tool_err(
                "page_snapshot",
                json!({ "tab_id": tab_id, "max_elements": 2001 }),
            )
            .await;
        assert_eq!(limit_err["code"], json!("RESOURCE_LIMIT"));

        let close_rev = snap_2000["document_revision"].as_u64().expect("close rev");
        let close_el = snap_2000["elements"][0]["element_id"]
            .as_str()
            .expect("first element_id")
            .to_owned();

        mcp.call_tool_ok("tabs_close", json!({ "tab_id": tab_id }))
            .await;

        let closed_click_err = mcp
            .call_tool_err(
                "page_click",
                json!({
                    "tab_id": tab_id,
                    "element_id": close_el,
                    "expected_revision": close_rev,
                }),
            )
            .await;
        assert_eq!(closed_click_err["code"], json!("TAB_NOT_FOUND"));

        let closed_snap_err = mcp
            .call_tool_err("page_snapshot", json!({ "tab_id": tab_id }))
            .await;
        assert_eq!(closed_snap_err["code"], json!("TAB_NOT_FOUND"));
    }

    async fn poll_transcription_page(
        mcp: &mut McpClient,
        session_id: &str,
        since_seq: u64,
        limit: usize,
        min_segments: usize,
    ) -> Value {
        for _ in 0..30 {
            let resp = mcp
                .call_tool_ok(
                    "transcription_read",
                    json!({ "session_id": session_id, "since_seq": since_seq, "limit": limit }),
                )
                .await;
            if resp["segments"]
                .as_array()
                .is_some_and(|segs| segs.len() >= min_segments)
            {
                return resp;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        panic!("timed out waiting for {min_segments} transcript segments since_seq={since_seq}");
    }

    async fn verify_transcription_e2e() {
        let capture = MockAudioCapture::new()
            .with_batch(AudioSource::System, vec![0.2_f32; 200])
            .with_batch(AudioSource::Microphone, vec![0.2_f32; 100]);

        let mut transcriber = MockTranscriber::new();
        transcriber.push_response(Ok(vec![TranscribedChunk {
            start_ms: 0,
            end_ms: 6,
            text: "hello from call".to_owned(),
        }]));
        transcriber.push_response(Ok(vec![TranscribedChunk {
            start_ms: 6,
            end_ms: 12,
            text: "speaker two".to_owned(),
        }]));
        transcriber.push_response(Ok(vec![TranscribedChunk {
            start_ms: 0,
            end_ms: 6,
            text: "mic reply".to_owned(),
        }]));

        let transcription_handle = TranscriptionWorker::spawn(
            Box::new(capture),
            Box::new(transcriber),
            WorkerConfig {
                chunk_samples: 100,
                poll_interval: Duration::from_millis(10),
                ..WorkerConfig::default()
            },
        )
        .expect("spawn mock transcription worker");

        let dir = tempdir().expect("create transcription e2e tempdir");
        {
            let db = persistence::Db::open(dir.path().join(app::lifecycle::DEFAULT_DB_FILENAME))
                .expect("open e2e db");
            let mut settings = db.settings().get().expect("get e2e settings");
            settings.mcp_port = None;
            db.settings().save(&settings).expect("save e2e settings");
        }
        let runtime = AppRuntime::boot_headless_with_transcription(
            AppConfig::new(dir.path()),
            MockEngine::new,
            transcription_handle,
        )
        .await
        .expect("boot_headless_with_transcription");

        let manifest_path = dir.path().join(DEFAULT_MANIFEST_FILENAME);
        wait_for_manifest(&manifest_path, Duration::from_secs(5)).await;

        let mut mcp = McpClient::connect_from_manifest(&manifest_path).await;

        let initial = mcp.call_tool_ok("transcription_status", json!({})).await;
        assert_eq!(initial["state"], json!("idle"));
        assert_eq!(initial["model_name"], json!(MODEL_NAME));

        let started = mcp
            .call_tool_ok(
                "transcription_start",
                json!({ "source": "both", "language": "en" }),
            )
            .await;
        assert_eq!(started["state"], json!("running"));
        assert_eq!(started["source"], json!("both"));
        let session_id = started["session_id"]
            .as_str()
            .expect("session_id")
            .to_owned();

        let page1 = poll_transcription_page(&mut mcp, &session_id, 0, 2, 2).await;
        let segs1 = page1["segments"].as_array().expect("page1 segments");
        assert_eq!(segs1.len(), 2, "expected 2 segments in page 1: {page1}");
        assert_eq!(segs1[0]["text"], json!("hello from call"));
        assert_eq!(segs1[0]["source"], json!("system"));
        assert_eq!(segs1[1]["text"], json!("speaker two"));
        assert_eq!(segs1[1]["source"], json!("system"));
        let next_seq = page1["next_seq"].as_u64().expect("next_seq");

        let page2 = poll_transcription_page(&mut mcp, &session_id, next_seq, 10, 1).await;
        let segs2 = page2["segments"].as_array().expect("page2 segments");
        assert_eq!(segs2.len(), 1, "expected 1 segment in page 2: {page2}");
        assert_eq!(segs2[0]["text"], json!("mic reply"));
        assert_eq!(segs2[0]["source"], json!("microphone"));
        assert_eq!(page2["has_more"], json!(false));

        let stopped = mcp
            .call_tool_ok("transcription_stop", json!({ "session_id": session_id }))
            .await;
        assert_eq!(stopped["state"], json!("idle"));

        runtime.shutdown().await.expect("runtime shutdown");
        assert!(!manifest_path.exists(), "manifest removed on shutdown");
    }

    pub fn run() -> ExitCode {
        let _ = tracing_subscriber::fmt::try_init();
        let server = FixtureServer::start();
        let base_url = server.base_url.clone();
        let app_data_dir = tempdir().expect("create temp app_data_dir");
        let app_data_path = app_data_dir.path().to_path_buf();

        let shell_config = ShellConfig {
            title: "Brwsr E2E".to_owned(),
            width: 1024.0,
            height: 768.0,
            visible: false,
            initial_url: Some("about:blank".to_owned()),
            initial_mcp_status: McpStatus::Starting,
            ..ShellConfig::default()
        };

        let result = run_desktop_shell(shell_config, move |shell| async move {
            let url = |path: &str| format!("{base_url}{path}");
            let app_config = AppConfig::new(&app_data_path);
            let runtime = AppRuntime::boot_with_browser(app_config, shell.browser().clone())
                .await
                .expect("AppRuntime::boot_with_browser");

            let manifest_path = app_data_path.join(DEFAULT_MANIFEST_FILENAME);
            wait_for_manifest(&manifest_path, Duration::from_secs(5)).await;

            let mut mcp = McpClient::connect_from_manifest(&manifest_path).await;
            let status = mcp.call_tool_ok("browser_status", json!({})).await;
            assert_eq!(status["ready"], json!(true));
            assert_eq!(status["platform"], json!("macos"));

            let tx_status = mcp.call_tool_ok("transcription_status", json!({})).await;
            assert_eq!(tx_status["state"], json!("idle"));
            assert_eq!(tx_status["model_name"], json!(MODEL_NAME));

            let (tab_id, submit_id, rev1) = verify_form_and_masking(&mut mcp, &url("/form")).await;
            verify_navigation_and_history(&mut mcp, &tab_id, &url("/page2"), &submit_id, rev1)
                .await;
            verify_delayed_and_spa(&mut mcp, &tab_id, &url("/delayed"), &url("/spa")).await;
            verify_shadow_dom(&mut mcp, &tab_id, &url("/shadow-dom")).await;
            verify_iframes(&mut mcp, &tab_id, &url("/iframe")).await;
            verify_screenshot(&mut mcp, &tab_id).await;
            verify_datepicker_flow(&mut mcp, &tab_id, &url("/datepicker")).await;
            verify_large_dom_and_tab_close(&mut mcp, &tab_id, &url("/large?count=2200")).await;

            runtime.shutdown().await.expect("runtime shutdown");
            assert!(!manifest_path.exists(), "manifest removed on shutdown");
            shell.shutdown().await.expect("shell shutdown");
        });

        drop(server);
        match result {
            Ok(()) => {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("build tokio runtime for transcription e2e");
                rt.block_on(verify_transcription_e2e());
                println!("e2e: all macOS end-to-end tests passed");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("e2e failed: {err}");
                ExitCode::FAILURE
            }
        }
    }
}
