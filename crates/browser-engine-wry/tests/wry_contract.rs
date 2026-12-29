//! Contract and Tokio-dispatch tests for `browser-engine-wry` on macOS.
//!
//! Uses `harness = false` because `tao`'s macOS `EventLoop` must run on the
//! OS main thread while `WryEngine` commands are driven from worker / Tokio
//! threads.

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(target_os = "macos")]
mod macos_tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::process::ExitCode;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use browser_core::{BrowserHandle, EngineActor, EngineCommand, EngineReply};
    use browser_domain::{BrowserError, Capability, TabId};
    use browser_engine::contract::{
        assert_navigation_contract, assert_screenshot_contract, assert_tab_lifecycle_contract,
    };
    use browser_engine::{BrowserEngine, SelectRequest};
    use browser_engine_wry::{
        run_event_loop, WryConfig, WryEngine, MAX_SCROLL_AMOUNT, MAX_WAIT_TIMEOUT_MS,
    };
    use page_bridge::{
        BridgeErrorCode, BridgeOp, BridgeRequest, BridgeResult, BridgeWaitCondition,
        ScrollDirection, ScrollRequest, SnapshotRequest, TypeRequest, WaitRequest,
    };

    const PAGE1_HTML: &str = r#"<!doctype html>
<html>
  <head><meta charset="utf-8"><title>Fixture Page 1</title></head>
  <body>
    <h1>Welcome Page 1</h1>
    <label for="user">Username</label>
    <input id="user" type="text" value="alice" />
    <label for="pass">Password</label>
    <input id="pass" type="password" value="top-secret-pw" />
    <button id="go">Submit</button>
  </body>
</html>
"#;

    const PAGE2_HTML: &str = r#"<!doctype html>
<html>
  <head><meta charset="utf-8"><title>Fixture Page 2</title></head>
  <body>
    <h1>Welcome Page 2</h1>
    <a href="/page1">Back Link</a>
    <button id="next">Continue</button>
  </body>
</html>
"#;

    const FORM_HTML: &str = r#"<!doctype html>
<html>
  <head><meta charset="utf-8"><title>Fixture Form</title></head>
  <body>
    <h1>Form Page</h1>
    <label for="name">Name</label>
    <input id="name" type="text" value="" />
    <button id="submit" onclick="document.getElementById('status').textContent = 'submitted:' + document.getElementById('name').value">Send</button>
    <p id="status">idle</p>
    <div id="delayed" style="display:none">Delayed Ready</div>
    <div style="height:2000px">Scroll Spacer</div>
    <script>
      setTimeout(function () {
        document.getElementById('delayed').style.display = 'block';
      }, 120);
    </script>
  </body>
</html>
"#;

    const WEBRTC_HTML: &str = r#"<!doctype html>
<html>
  <head><meta charset="utf-8"><title>WebRTC Loopback</title></head>
  <body>
    <h1>WebRTC Loopback</h1>
    <p id="webrtc-status">pending</p>
    <p id="webrtc-done" style="display:none">WebRTC Done</p>
    <script>
      (async function () {
        const statusEl = document.getElementById('webrtc-status');
        const doneEl = document.getElementById('webrtc-done');
        function fail(msg) {
          statusEl.textContent = 'err:' + msg;
          doneEl.style.display = 'block';
        }
        try {
          if (!window.isSecureContext) {
            return fail('not-secure-context');
          }
          if (typeof RTCPeerConnection !== 'function') {
            return fail('missing-RTCPeerConnection');
          }
          if (typeof RTCDataChannel !== 'function') {
            return fail('missing-RTCDataChannel');
          }
          if (!navigator.mediaDevices || typeof navigator.mediaDevices.getUserMedia !== 'function') {
            return fail('missing-getUserMedia:md=' + typeof navigator.mediaDevices + ':sec=' + window.isSecureContext);
          }

          const pc1 = new RTCPeerConnection();
          const pc2 = new RTCPeerConnection();

          pc1.onicecandidate = (e) => {
            if (e.candidate) {
              pc2.addIceCandidate(e.candidate).catch((err) => fail('pc2-ice:' + err.message));
            }
          };
          pc2.onicecandidate = (e) => {
            if (e.candidate) {
              pc1.addIceCandidate(e.candidate).catch((err) => fail('pc1-ice:' + err.message));
            }
          };

          pc2.ondatachannel = (event) => {
            const rx = event.channel;
            rx.onmessage = (msg) => {
              if (msg.data === 'ping') {
                rx.send('pong');
              }
            };
          };

          const tx = pc1.createDataChannel('echo');
          tx.onopen = () => {
            tx.send('ping');
          };
          tx.onmessage = (msg) => {
            if (msg.data === 'pong') {
              statusEl.textContent = 'ok:pong';
              doneEl.style.display = 'block';
              pc1.close();
              pc2.close();
            } else {
              fail('unexpected-msg:' + msg.data);
            }
          };
          tx.onerror = (err) => fail('tx-error:' + (err && err.message ? err.message : 'unknown'));

          const offer = await pc1.createOffer();
          await pc1.setLocalDescription(offer);
          await pc2.setRemoteDescription(pc1.localDescription);
          const answer = await pc2.createAnswer();
          await pc2.setLocalDescription(answer);
          await pc1.setRemoteDescription(pc2.localDescription);
        } catch (err) {
          fail(err && err.message ? err.message : String(err));
        }
      })();
    </script>
  </body>
</html>
"#;

    const IFRAME_HTML: &str = include_str!("../../../tests/fixtures/iframe.html");
    const IFRAME_CHILD_HTML: &str = include_str!("../../../tests/fixtures/iframe_child.html");

    const UA_HTML: &str = r#"<!doctype html>
<html>
  <head><meta charset="utf-8"><title>User-Agent Check</title></head>
  <body>
    <p id="js-ua"></p>
    <script>
      document.getElementById('js-ua').textContent = 'js-ua:' + navigator.userAgent;
    </script>
  </body>
</html>
"#;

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
                .expect("set nonblocking listener");
            let addr = listener.local_addr().expect("local_addr");
            let stop = Arc::new(AtomicBool::new(false));
            let stop_flag = Arc::clone(&stop);

            let handle = thread::spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                            let mut buf = [0u8; 2048];
                            let n = stream.read(&mut buf).unwrap_or(0);
                            if n == 0 {
                                continue;
                            }
                            let req = String::from_utf8_lossy(&buf[..n]);
                            let path = req
                                .lines()
                                .next()
                                .and_then(|line| line.split_whitespace().nth(1))
                                .unwrap_or("/");
                            let (status, body) = match path {
                                "/page1" => ("200 OK", PAGE1_HTML.to_owned()),
                                "/page2" => ("200 OK", PAGE2_HTML.to_owned()),
                                "/form" => ("200 OK", FORM_HTML.to_owned()),
                                "/iframe" => ("200 OK", IFRAME_HTML.to_owned()),
                                "/iframe-child" => ("200 OK", IFRAME_CHILD_HTML.to_owned()),
                                "/iframe-child-reloaded" => (
                                    "200 OK",
                                    "<!doctype html><html><head><meta charset=\"utf-8\"><title>Reloaded</title></head><body><button id=\"reloaded-btn\" type=\"button\">Reloaded Frame</button></body></html>".to_owned(),
                                ),
                                "/webrtc" => ("200 OK", WEBRTC_HTML.to_owned()),
                                "/final" => (
                                    "200 OK",
                                    "<!doctype html><html><head><meta charset=\"utf-8\"><title>Final Page</title></head><body><h1>Final Destination</h1><button id=\"done\" type=\"button\">Done</button></body></html>".to_owned(),
                                ),
                                "/js-redirect" => (
                                    "200 OK",
                                    "<!doctype html><html><head><meta charset=\"utf-8\"><title>JS Redirect</title><script>location.replace('/final');</script></head><body><p>Redirecting...</p></body></html>".to_owned(),
                                ),
                                "/meta-redirect" => (
                                    "200 OK",
                                    "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"0;url=/final\"><title>Meta Redirect</title></head><body><p>Redirecting...</p></body></html>".to_owned(),
                                ),
                                "/slow-subresource" => (
                                    "200 OK",
                                    "<!doctype html><html><head><meta charset=\"utf-8\"><title>Slow Subresource</title></head><body><h1>Main Content</h1><button id=\"ready-btn\" type=\"button\">Ready Action</button><img src=\"/slow-img\" alt=\"slow\" /></body></html>".to_owned(),
                                ),
                                "/slow-img" => {
                                    // Hold the subresource open in a background thread so the
                                    // fixture server remains responsive while DOMContentLoaded fires.
                                    thread::spawn(move || {
                                        thread::sleep(Duration::from_secs(3));
                                        let gif: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\xff\xff\x00\x00\x00!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";
                                        let header = format!(
                                            "HTTP/1.1 200 OK\r\nContent-Type: image/gif\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                            gif.len()
                                        );
                                        let _ = stream.write_all(header.as_bytes());
                                        let _ = stream.write_all(gif);
                                        let _ = stream.flush();
                                    });
                                    continue;
                                }
                                "/ua" => {
                                    let http_ua = req
                                        .lines()
                                        .find_map(|line| {
                                            let (name, val) = line.split_once(':')?;
                                            if name.eq_ignore_ascii_case("user-agent") {
                                                Some(val.trim())
                                            } else {
                                                None
                                            }
                                        })
                                        .unwrap_or("");
                                    let body = UA_HTML.replace(
                                        "</body>",
                                        &format!("<p id=\"http-ua\">http-ua:{http_ua}</p></body>"),
                                    );
                                    ("200 OK", body)
                                }
                                _ => ("404 Not Found", "<h1>404</h1>".to_owned()),
                            };
                            let resp = format!(
                                "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            let _ = stream.flush();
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

        fn url(&self, path: &str) -> String {
            format!("{}{}", self.base_url, path)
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

    fn default_snapshot_request() -> SnapshotRequest {
        SnapshotRequest {
            include_non_interactive: true,
            max_elements: 100,
            max_text_len: 200,
            max_depth: 16,
            root_element_id: None,
            viewport_only: false,
            focus: None,
        }
    }

    fn wait_for_engine_snapshot(
        engine: &mut WryEngine,
        tab_id: TabId,
        expected_url: &str,
    ) -> page_bridge::RawSnapshot {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let state = engine.tab_state(tab_id).expect("tab_state");
            if !state.loading {
                if let Ok(raw) = engine.capture_snapshot(tab_id, &default_snapshot_request()) {
                    if raw.url == expected_url {
                        return raw;
                    }
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for tab {tab_id} to load {expected_url}"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    async fn wait_for_handle_snapshot(
        handle: &BrowserHandle,
        tab_id: TabId,
        expected_url: &str,
    ) -> browser_domain::Snapshot {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let reply = handle
                .send_and_wait("tab_state", EngineCommand::TabState { tab_id })
                .await
                .expect("tab_state command");
            if let EngineReply::TabState(state) = reply {
                if !state.loading {
                    if let Ok(snap) = handle
                        .capture_snapshot(tab_id, None, None, &default_snapshot_request())
                        .await
                    {
                        if snap.url == expected_url {
                            return snap;
                        }
                    }
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for tab {tab_id} to load {expected_url}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub fn run() -> ExitCode {
        let config = WryConfig {
            visible: false,
            ..WryConfig::default()
        };

        let result = run_event_loop(config, |engine| {
            thread::spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    test_capabilities_and_info(&engine);
                    test_t11_contract_suite(engine.clone());
                    test_interactions_missing_tab_and_bounds(engine.clone());
                    test_bridge_and_snapshot_over_http(engine.clone());
                    test_tokio_engine_actor_dispatch(engine.clone());
                    test_end_to_end_snapshot_and_navigation_invalidation(engine.clone());
                    test_fixture_form_type_click_scroll_wait_and_tracing_redaction(engine.clone());
                    test_webrtc_loopback_over_http(engine.clone());
                    test_user_agent_identifies_safari_over_http(engine.clone());
                    test_same_origin_and_cross_origin_iframes(engine.clone());
                    test_redirects_and_slow_subresource_loading(engine.clone());
                }));
                let _ = engine.shutdown();
                if outcome.is_ok() {
                    test_post_shutdown_returns_engine_error(&engine);
                }
                outcome
            })
        });

        match result {
            Ok(Ok(())) => {
                println!("wry_contract: all macOS wry adapter tests passed");
                ExitCode::SUCCESS
            }
            Ok(Err(_panic)) => {
                eprintln!("wry_contract: test thread panicked");
                ExitCode::FAILURE
            }
            Err(err) => {
                eprintln!("wry_contract: event loop failed: {err}");
                ExitCode::FAILURE
            }
        }
    }

    fn test_capabilities_and_info(engine: &WryEngine) {
        let info = engine.engine_info();
        assert_eq!(info.name, "wry-webkit");
        assert!(!info.version.is_empty());

        let caps = engine.capabilities();
        assert!(caps.has(Capability::Tabs));
        assert!(caps.has(Capability::Navigation));
        assert!(caps.has(Capability::State));
        assert!(caps.has(Capability::BridgeScript));
        assert!(caps.has(Capability::Snapshot));
        assert!(caps.has(Capability::Screenshot));
        assert!(caps.has(Capability::Input));
    }

    fn test_t11_contract_suite(mut engine: WryEngine) {
        assert_tab_lifecycle_contract(&mut engine);
        assert_navigation_contract(&mut engine);
        assert_screenshot_contract(&mut engine);
    }

    fn test_interactions_missing_tab_and_bounds(mut engine: WryEngine) {
        let mut rng = browser_domain::DeterministicRandom::new(999_999);
        let missing = TabId::generate(&mut rng);
        assert_eq!(
            engine.click(missing, "b1"),
            Err(BrowserError::TabNotFound { tab_id: missing })
        );
        assert_eq!(
            engine.type_text(
                missing,
                &TypeRequest {
                    element_id: "b1".to_owned(),
                    text: "x".to_owned(),
                    clear_first: true,
                }
            ),
            Err(BrowserError::TabNotFound { tab_id: missing })
        );
        assert_eq!(
            engine.scroll(
                missing,
                &ScrollRequest {
                    direction: ScrollDirection::Down,
                    amount: 100,
                }
            ),
            Err(BrowserError::TabNotFound { tab_id: missing })
        );
        assert_eq!(
            engine.wait(
                missing,
                &WaitRequest {
                    condition: BridgeWaitCondition::DomReady,
                    timeout_ms: 100,
                }
            ),
            Err(BrowserError::TabNotFound { tab_id: missing })
        );

        let tab = engine.create_tab(None).expect("create_tab");
        assert!(matches!(
            engine.scroll(
                tab.tab_id,
                &ScrollRequest {
                    direction: ScrollDirection::Down,
                    amount: 0,
                }
            ),
            Err(BrowserError::InvalidArgument { .. })
        ));
        assert!(matches!(
            engine.scroll(
                tab.tab_id,
                &ScrollRequest {
                    direction: ScrollDirection::Down,
                    amount: MAX_SCROLL_AMOUNT + 1,
                }
            ),
            Err(BrowserError::ResourceLimit { .. })
        ));
        assert!(matches!(
            engine.wait(
                tab.tab_id,
                &WaitRequest {
                    condition: BridgeWaitCondition::DomReady,
                    timeout_ms: 0,
                }
            ),
            Err(BrowserError::InvalidArgument { .. })
        ));
        assert!(matches!(
            engine.wait(
                tab.tab_id,
                &WaitRequest {
                    condition: BridgeWaitCondition::DomReady,
                    timeout_ms: MAX_WAIT_TIMEOUT_MS + 1,
                }
            ),
            Err(BrowserError::ResourceLimit { .. })
        ));
        assert!(matches!(
            engine.select(
                tab.tab_id,
                &SelectRequest {
                    element_id: "b1".to_owned(),
                    value: None,
                    label: None,
                    index: None,
                }
            ),
            Err(BrowserError::InvalidArgument { .. })
        ));
        engine.close_tab(tab.tab_id).expect("close_tab");
    }

    fn test_bridge_and_snapshot_over_http(mut engine: WryEngine) {
        let server = FixtureServer::start();
        let page1_url = server.url("/page1");
        let page2_url = server.url("/page2");
        let tab = engine.create_tab(Some(&page1_url)).expect("create_tab");
        let raw = wait_for_engine_snapshot(&mut engine, tab.tab_id, &page1_url);
        assert_eq!(raw.url, page1_url);
        assert_eq!(raw.title, "Fixture Page 1");
        assert!(raw
            .elements
            .iter()
            .any(|el| el.role == "button" && el.name.as_deref() == Some("Submit")));

        let req = BridgeRequest {
            request_id: "bridge-1".to_owned(),
            revision: tab.revision,
            op: BridgeOp::Snapshot(default_snapshot_request()),
        };
        let resp = engine.eval_bridge(tab.tab_id, &req).expect("eval_bridge");
        assert_eq!(resp.request_id, "bridge-1");
        assert_eq!(resp.revision, tab.revision);
        assert!(matches!(resp.result, BridgeResult::Snapshot(_)));

        let nav = engine.navigate(tab.tab_id, &page2_url).expect("navigate");
        let _ = wait_for_engine_snapshot(&mut engine, tab.tab_id, &page2_url);

        let stale_req = BridgeRequest {
            request_id: "bridge-stale".to_owned(),
            revision: tab.revision,
            op: BridgeOp::Snapshot(default_snapshot_request()),
        };
        let stale_resp = engine
            .eval_bridge(tab.tab_id, &stale_req)
            .expect("eval_bridge stale");
        assert_eq!(stale_resp.revision, nav.revision);
        assert!(matches!(
            stale_resp.result,
            BridgeResult::Error(ref err) if err.code == BridgeErrorCode::StaleRevision
        ));

        engine.close_tab(tab.tab_id).expect("close_tab");
    }

    fn test_end_to_end_snapshot_and_navigation_invalidation(engine: WryEngine) {
        let server = FixtureServer::start();
        let page1_url = server.url("/page1");
        let page2_url = server.url("/page2");

        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");

        rt.block_on(async move {
            let (handle, actor_thread) =
                EngineActor::spawn_thread(16, move || engine).expect("spawn EngineActor");

            let tab = handle
                .create_tab(Some(&page1_url))
                .await
                .expect("create_tab");
            let snap1 = wait_for_handle_snapshot(&handle, tab.tab_id, &page1_url).await;
            assert_eq!(snap1.url, page1_url);
            assert_eq!(snap1.title.as_deref(), Some("Fixture Page 1"));
            assert_eq!(snap1.document_revision, tab.revision);

            let submit_btn = snap1
                .elements
                .iter()
                .find(|el| el.role == "button" && el.name.as_deref() == Some("Submit"))
                .expect("Submit button in page1 snapshot");

            // Element-cropped screenshot must be valid PNG and smaller than viewport.
            let vp_shot = handle
                .capture_screenshot(
                    tab.tab_id,
                    None,
                    None,
                    browser_engine::ScreenshotOptions::default(),
                )
                .await
                .expect("viewport screenshot");
            let el_shot = handle
                .capture_screenshot(
                    tab.tab_id,
                    Some(submit_btn.element_id),
                    Some(snap1.document_revision),
                    browser_engine::ScreenshotOptions::default(),
                )
                .await
                .expect("element screenshot");
            assert!(el_shot.bytes.starts_with(b"\x89PNG"));
            assert!(el_shot.width < vp_shot.width);
            assert!(el_shot.height < vp_shot.height);

            // Full-page screenshot on page1 must succeed and produce a valid PNG.
            let full_shot = handle
                .capture_screenshot(
                    tab.tab_id,
                    None,
                    None,
                    browser_engine::ScreenshotOptions {
                        full_page: true,
                        ..Default::default()
                    },
                )
                .await
                .expect("full_page screenshot");
            assert!(full_shot.bytes.starts_with(b"\x89PNG"));
            assert!(full_shot.width > 0 && full_shot.height >= vp_shot.height);

            // Annotated Set-of-Mark screenshot on page1 must return a valid PNG,
            // document_revision, and annotations matching snapshot element_ids
            // without mutating the page DOM.
            let annotated_shot = handle
                .capture_screenshot(
                    tab.tab_id,
                    None,
                    None,
                    browser_engine::ScreenshotOptions {
                        annotate: true,
                        ..Default::default()
                    },
                )
                .await
                .expect("annotated screenshot");
            assert!(annotated_shot.bytes.starts_with(b"\x89PNG"));
            assert_eq!(annotated_shot.width, vp_shot.width);
            assert_eq!(annotated_shot.height, vp_shot.height);
            assert_eq!(
                annotated_shot.document_revision,
                Some(snap1.document_revision)
            );
            assert!(
                annotated_shot
                    .annotations
                    .iter()
                    .any(|a| a.element_id == submit_btn.element_id.to_string()),
                "expected Submit button element_id {} in annotations: {:?}",
                submit_btn.element_id,
                annotated_shot.annotations
            );

            let pw_field = snap1
                .elements
                .iter()
                .find(|el| el.role == "textbox" && el.name.as_deref() == Some("Password"))
                .expect("Password field in page1 snapshot");
            assert!(
                pw_field.sensitive,
                "password field must be marked sensitive"
            );
            assert_eq!(pw_field.value, None, "password value must be masked");

            let resolved = handle
                .resolve_element(tab.tab_id, submit_btn.element_id, snap1.document_revision)
                .await
                .expect("resolve_element at current revision");
            assert!(!resolved.is_empty());

            // Verify DOM was left untouched (no overlay elements injected).
            let snap_after_annotate = handle
                .capture_snapshot(
                    tab.tab_id,
                    None,
                    None,
                    &SnapshotRequest {
                        include_non_interactive: true,
                        max_elements: 100,
                        max_text_len: 500,
                        max_depth: 16,
                        root_element_id: None,
                        viewport_only: false,
                        focus: None,
                    },
                )
                .await
                .expect("snapshot after annotate");
            assert_eq!(
                snap_after_annotate.document_revision,
                snap1.document_revision
            );
            assert_eq!(snap_after_annotate.elements.len(), snap1.elements.len());

            let nav = handle
                .navigate(tab.tab_id, &page2_url)
                .await
                .expect("navigate to page2");

            assert_eq!(
                handle
                    .resolve_element(tab.tab_id, submit_btn.element_id, snap1.document_revision)
                    .await,
                Err(BrowserError::StaleElement {
                    tab_id: tab.tab_id,
                    element_id: submit_btn.element_id,
                })
            );
            assert_eq!(
                handle
                    .resolve_element(tab.tab_id, submit_btn.element_id, nav.revision)
                    .await,
                Err(BrowserError::StaleElement {
                    tab_id: tab.tab_id,
                    element_id: submit_btn.element_id,
                })
            );

            let snap2 = wait_for_handle_snapshot(&handle, tab.tab_id, &page2_url).await;
            assert_eq!(snap2.url, page2_url);
            assert_eq!(snap2.title.as_deref(), Some("Fixture Page 2"));
            assert_eq!(snap2.document_revision, nav.revision);
            assert!(snap2
                .elements
                .iter()
                .any(|el| el.role == "button" && el.name.as_deref() == Some("Continue")));

            handle.close_tab(tab.tab_id).await.expect("close_tab");
            drop(handle);
            actor_thread.join().expect("actor thread joins cleanly");
        });
    }

    fn test_tokio_engine_actor_dispatch(engine: WryEngine) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");

        rt.block_on(async move {
            let (handle, actor_thread) =
                EngineActor::spawn_thread(16, move || engine).expect("spawn EngineActor");

            let t1 = handle
                .create_tab(Some("https://example.com"))
                .await
                .expect("create_tab");
            assert_eq!(t1.url, "https://example.com");

            let nav = handle
                .navigate(t1.tab_id, "https://a.test")
                .await
                .expect("navigate");
            assert!(nav.navigated);
            assert_eq!(nav.url, "https://a.test");

            let shot = handle
                .capture_screenshot(t1.tab_id, None, None, Default::default())
                .await
                .expect("capture_screenshot");
            assert!(shot.bytes.starts_with(b"\x89PNG"));

            handle.close_tab(t1.tab_id).await.expect("close_tab");
            drop(handle);
            actor_thread.join().expect("actor thread joins cleanly");
        });
    }

    #[derive(Clone, Default)]
    struct SharedLogBuffer(Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for SharedLogBuffer {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SharedLogBuffer {
        type Writer = SharedLogBuffer;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    fn test_fixture_form_type_click_scroll_wait_and_tracing_redaction(mut engine: WryEngine) {
        let log_buf = SharedLogBuffer::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(log_buf.clone())
            .with_ansi(false)
            .finish();
        tracing::subscriber::set_global_default(subscriber)
            .expect("install global tracing subscriber");

        let server = FixtureServer::start();
        let form_url = server.url("/form");
        let page2_url = server.url("/page2");

        // Test ElementVisible polling on a delayed element directly via WryEngine.
        {
            let tab = engine
                .create_tab(Some(&form_url))
                .expect("create_tab for wait");
            let raw = wait_for_engine_snapshot(&mut engine, tab.tab_id, &form_url);
            if let Some(delayed) = raw
                .elements
                .iter()
                .find(|el| el.text.as_deref() == Some("Delayed Ready"))
            {
                let res = engine
                    .wait(
                        tab.tab_id,
                        &WaitRequest {
                            condition: BridgeWaitCondition::ElementVisible {
                                element_id: delayed.bridge_id.clone(),
                            },
                            timeout_ms: 2000,
                        },
                    )
                    .expect("wait ElementVisible for delayed element");
                assert!(res.performed);
            }
            engine.close_tab(tab.tab_id).expect("close wait tab");
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");

        rt.block_on(async {
            let (handle, actor_thread) =
                EngineActor::spawn_thread(32, move || engine).expect("spawn EngineActor thread");

            let tab = handle
                .create_tab(Some(&form_url))
                .await
                .expect("create_tab");
            let snap1 = wait_for_handle_snapshot(&handle, tab.tab_id, &form_url).await;

            let name_el = snap1
                .elements
                .iter()
                .find(|el| el.role == "textbox" && el.name.as_deref() == Some("Name"))
                .expect("find Name input")
                .element_id;
            let submit_el = snap1
                .elements
                .iter()
                .find(|el| el.role == "button" && el.name.as_deref() == Some("Send"))
                .expect("find Send button")
                .element_id;

            let secret_text = "secret-typed-input-7719";
            let typed = handle
                .type_text(
                    tab.tab_id,
                    name_el,
                    snap1.document_revision,
                    TypeRequest {
                        element_id: String::new(),
                        text: secret_text.to_owned(),
                        clear_first: true,
                    },
                )
                .await
                .expect("type_text");
            assert!(typed.performed);

            let clicked = handle
                .click(tab.tab_id, submit_el, snap1.document_revision)
                .await
                .expect("click submit");
            assert!(clicked.performed);

            let snap2 = handle
                .capture_snapshot(tab.tab_id, None, None, &default_snapshot_request())
                .await
                .expect("capture_snapshot after click");
            assert!(
                snap2
                    .elements
                    .iter()
                    .any(|el| el.name.as_deref() == Some("submitted:secret-typed-input-7719")),
                "expected status paragraph to reflect typed+clicked form submission"
            );

            let scrolled = handle
                .scroll(
                    tab.tab_id,
                    ScrollRequest {
                        direction: ScrollDirection::Down,
                        amount: 400,
                    },
                )
                .await
                .expect("scroll down");
            assert!(scrolled.performed);

            let dom_ready = handle
                .wait(
                    tab.tab_id,
                    WaitRequest {
                        condition: BridgeWaitCondition::DomReady,
                        timeout_ms: 5000,
                    },
                )
                .await
                .expect("wait DomReady");
            assert!(dom_ready.performed);

            let nav_complete = handle
                .wait(
                    tab.tab_id,
                    WaitRequest {
                        condition: BridgeWaitCondition::NavigationComplete,
                        timeout_ms: 5000,
                    },
                )
                .await
                .expect("wait NavigationComplete");
            assert!(nav_complete.performed);

            // Wait for missing element times out with Timeout.
            let wait_missing = handle
                .wait(
                    tab.tab_id,
                    WaitRequest {
                        condition: BridgeWaitCondition::ElementVisible {
                            element_id: "nonexistent-el".to_owned(),
                        },
                        timeout_ms: 80,
                    },
                )
                .await;
            assert!(
                matches!(wait_missing, Err(BrowserError::Timeout { .. })),
                "expected Timeout for missing element, got {wait_missing:?}"
            );

            // Revision validation at execution time: navigate away and try old element.
            let _nav = handle
                .navigate(tab.tab_id, &page2_url)
                .await
                .expect("navigate page2");
            let stale_click = handle
                .click(tab.tab_id, submit_el, snap1.document_revision)
                .await;
            assert!(
                matches!(stale_click, Err(BrowserError::StaleElement { .. })),
                "expected StaleElement after navigation, got {stale_click:?}"
            );

            handle.close_tab(tab.tab_id).await.expect("close_tab");
            drop(handle);
            actor_thread.join().expect("actor thread joins cleanly");
        });

        let logs = String::from_utf8_lossy(&log_buf.0.lock().unwrap()).into_owned();
        assert!(
            logs.contains("type_text"),
            "expected tracing metadata for type_text, got: {logs}"
        );
        assert!(
            !logs.contains("secret-typed-input-7719"),
            "typed text must NEVER appear in tracing output! logs: {logs}"
        );
    }

    fn test_webrtc_loopback_over_http(mut engine: WryEngine) {
        let server = FixtureServer::start();
        let webrtc_url = server.url("/webrtc");
        let tab = engine.create_tab(Some(&webrtc_url)).expect("create_tab");
        let raw = wait_for_engine_snapshot(&mut engine, tab.tab_id, &webrtc_url);

        let done_el = raw
            .elements
            .iter()
            .find(|el| el.text.as_deref() == Some("WebRTC Done"))
            .expect("WebRTC Done element in initial snapshot");

        let wait_res = engine
            .wait(
                tab.tab_id,
                &WaitRequest {
                    condition: BridgeWaitCondition::ElementVisible {
                        element_id: done_el.bridge_id.clone(),
                    },
                    timeout_ms: 5000,
                },
            )
            .expect("wait ElementVisible for WebRTC loopback completion");
        assert!(wait_res.performed);

        let snap = engine
            .capture_snapshot(tab.tab_id, &default_snapshot_request())
            .expect("capture_snapshot after WebRTC loopback");
        let status_text = snap.elements.iter().find_map(|el| {
            el.text
                .as_deref()
                .or(el.name.as_deref())
                .filter(|t| t.starts_with("ok:") || t.starts_with("err:") || *t == "pending")
        });
        assert_eq!(
            status_text,
            Some("ok:pong"),
            "expected WebRTC loopback to echo ping->pong, got {status_text:?}"
        );

        engine.close_tab(tab.tab_id).expect("close_tab");
    }

    fn test_user_agent_identifies_safari_over_http(mut engine: WryEngine) {
        let server = FixtureServer::start();
        let ua_url = server.url("/ua");
        let tab = engine.create_tab(Some(&ua_url)).expect("create_tab");
        let raw = wait_for_engine_snapshot(&mut engine, tab.tab_id, &ua_url);

        let js_ua = raw
            .elements
            .iter()
            .find_map(|el| {
                el.text
                    .as_deref()
                    .or(el.name.as_deref())
                    .and_then(|t| t.strip_prefix("js-ua:"))
            })
            .expect("js-ua element in snapshot");
        let http_ua = raw
            .elements
            .iter()
            .find_map(|el| {
                el.text
                    .as_deref()
                    .or(el.name.as_deref())
                    .and_then(|t| t.strip_prefix("http-ua:"))
            })
            .expect("http-ua element in snapshot");

        for (label, ua) in [("navigator.userAgent", js_ua), ("HTTP User-Agent", http_ua)] {
            assert!(
                ua.contains("Version/") && ua.contains("Safari/"),
                "{label} must include Safari Version/ and Safari/ tokens for sites like Google Meet, got: {ua}"
            );
        }

        engine.close_tab(tab.tab_id).expect("close_tab");
    }

    fn wait_for_iframe_element(
        engine: &mut WryEngine,
        tab_id: TabId,
        expected_name: &str,
    ) -> page_bridge::RawSnapshot {
        let deadline = Instant::now() + Duration::from_secs(10);
        let opts = SnapshotRequest {
            include_non_interactive: true,
            max_elements: 200,
            max_text_len: 200,
            max_depth: 32,
            root_element_id: None,
            viewport_only: false,
            focus: None,
        };
        while Instant::now() < deadline {
            if let Ok(raw) = engine.capture_snapshot(tab_id, &opts) {
                if raw.elements.iter().any(|el| {
                    el.name.as_deref() == Some(expected_name)
                        || el.text.as_deref() == Some(expected_name)
                }) {
                    return raw;
                }
            }
            thread::sleep(Duration::from_millis(50));
        }
        let last = engine
            .capture_snapshot(tab_id, &opts)
            .expect("final snapshot");
        assert!(
            last.elements.iter().any(|el| {
                el.name.as_deref() == Some(expected_name)
                    || el.text.as_deref() == Some(expected_name)
            }),
            "timed out waiting for iframe element '{expected_name}'"
        );
        last
    }

    fn find_raw_bridge_id<'a>(raw: &'a page_bridge::RawSnapshot, label: &str) -> &'a str {
        raw.elements
            .iter()
            .find(|el| {
                el.role != "label"
                    && (el.name.as_deref() == Some(label) || el.text.as_deref() == Some(label))
            })
            .expect("expected element in snapshot")
            .bridge_id
            .as_str()
    }

    fn test_same_origin_and_cross_origin_iframes(mut engine: WryEngine) {
        let server = FixtureServer::start();
        let iframe_url = server.url("/iframe");
        let tab = engine.create_tab(Some(&iframe_url)).expect("create_tab");
        let _ = wait_for_engine_snapshot(&mut engine, tab.tab_id, &iframe_url);
        let raw = wait_for_iframe_element(&mut engine, tab.tab_id, "Nested Frame Action");

        assert!(
            raw.warnings
                .iter()
                .any(|w| w == "cross_origin_iframe_skipped: 1"),
            "expected cross_origin_iframe_skipped: 1 warning, got: {:?}",
            raw.warnings
        );
        assert!(
            !raw.elements
                .iter()
                .any(|el| el.name.as_deref() == Some("Cross Secret")),
            "cross-origin/sandboxed iframe content must not be traversed"
        );
        let pw_el = raw
            .elements
            .iter()
            .find(|el| el.name.as_deref() == Some("Frame Password") && el.role == "textbox")
            .expect("Frame Password element");
        assert!(pw_el.sensitive, "iframe password must be marked sensitive");
        assert_eq!(pw_el.value, None, "iframe password value must be masked");
        assert!(
            pw_el.frame_id.is_some(),
            "iframe element must have frame_id"
        );

        let user_id = find_raw_bridge_id(&raw, "Frame User").to_owned();
        let role_id = find_raw_bridge_id(&raw, "Frame Role").to_owned();
        let hover_id = find_raw_bridge_id(&raw, "Hover Frame").to_owned();
        let submit_id = find_raw_bridge_id(&raw, "Submit Frame").to_owned();
        let nested_id = find_raw_bridge_id(&raw, "Nested Frame Action").to_owned();
        let show_delayed_id = find_raw_bridge_id(&raw, "Show Delayed").to_owned();
        let delayed_id = find_raw_bridge_id(&raw, "Delayed Frame Btn").to_owned();

        engine
            .type_text(
                tab.tab_id,
                &TypeRequest {
                    element_id: user_id,
                    text: "Carol".to_owned(),
                    clear_first: true,
                },
            )
            .expect("type inside iframe");
        engine
            .select(
                tab.tab_id,
                &SelectRequest {
                    element_id: role_id,
                    value: None,
                    label: Some("Author".to_owned()),
                    index: None,
                },
            )
            .expect("select inside iframe");
        let hover_outcome = engine
            .hover(tab.tab_id, &hover_id)
            .expect("hover inside iframe");
        assert!(
            hover_outcome.dom_changed,
            "hover inside iframe should report dom_changed"
        );
        engine
            .click(tab.tab_id, &submit_id)
            .expect("click submit inside iframe");
        engine
            .click(tab.tab_id, &nested_id)
            .expect("click inside nested iframe");
        engine
            .click(tab.tab_id, &show_delayed_id)
            .expect("click show delayed inside iframe");
        engine
            .wait(
                tab.tab_id,
                &WaitRequest {
                    condition: BridgeWaitCondition::ElementVisible {
                        element_id: delayed_id,
                    },
                    timeout_ms: 2_000,
                },
            )
            .expect("wait element_visible inside iframe");

        let after =
            wait_for_iframe_element(&mut engine, tab.tab_id, "frame-submitted:Carol:author");
        let _ = find_raw_bridge_id(&after, "Nested Frame Clicked");

        // Navigate the iframe and verify old iframe handles are invalidated.
        let nav_id_2 = find_raw_bridge_id(&after, "Navigate Frame").to_owned();
        let submit_id_2 = find_raw_bridge_id(&after, "Submit Frame").to_owned();
        engine
            .click(tab.tab_id, &nav_id_2)
            .expect("click navigate frame");
        let _reloaded = wait_for_iframe_element(&mut engine, tab.tab_id, "Reloaded Frame");
        let stale_res = engine.click(tab.tab_id, &submit_id_2);
        assert!(
            stale_res.is_err(),
            "stale iframe handle must fail after iframe navigation, got: {stale_res:?}"
        );

        engine.close_tab(tab.tab_id).expect("close_tab");
    }

    fn test_redirects_and_slow_subresource_loading(engine: WryEngine) {
        let server = FixtureServer::start();
        let js_redirect_url = server.url("/js-redirect");
        let meta_redirect_url = server.url("/meta-redirect");
        let final_url = server.url("/final");
        let slow_url = server.url("/slow-subresource");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio rt");

        rt.block_on(async move {
            let (handle, actor_thread) =
                EngineActor::spawn_thread(32, move || engine).expect("spawn EngineActor thread");

            let tab = handle.create_tab(None).await.expect("create_tab");

            // 1. JS location.replace redirect: loading clears and navigation_complete returns.
            handle
                .navigate(tab.tab_id, &js_redirect_url)
                .await
                .expect("navigate js-redirect");
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let _ = handle
                    .wait(
                        tab.tab_id,
                        WaitRequest {
                            condition: BridgeWaitCondition::NavigationComplete,
                            timeout_ms: 5000,
                        },
                    )
                    .await
                    .expect("wait navigation_complete after js-redirect");
                let tabs = handle
                    .list_tabs()
                    .await
                    .expect("list_tabs after js-redirect");
                let st = tabs
                    .iter()
                    .find(|t| t.tab_id == tab.tab_id)
                    .expect("tab in list_tabs");
                if st.url == final_url && !st.loading {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for js-redirect to settle on {final_url}, got {st:?}"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }

            let snap_js = handle
                .capture_snapshot(tab.tab_id, None, None, &default_snapshot_request())
                .await
                .expect("snapshot after js-redirect");
            assert!(
                snap_js
                    .elements
                    .iter()
                    .any(|el| el.name.as_deref() == Some("Done")),
                "expected Done button on final page after js-redirect"
            );

            // 2. Meta-refresh redirect: loading clears and navigation_complete returns.
            handle
                .navigate(tab.tab_id, &meta_redirect_url)
                .await
                .expect("navigate meta-redirect");
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let _ = handle
                    .wait(
                        tab.tab_id,
                        WaitRequest {
                            condition: BridgeWaitCondition::NavigationComplete,
                            timeout_ms: 5000,
                        },
                    )
                    .await
                    .expect("wait navigation_complete after meta-redirect");
                let tabs = handle.list_tabs().await.expect("list_tabs");
                let st = tabs.iter().find(|t| t.tab_id == tab.tab_id).unwrap();
                if st.url == final_url && !st.loading {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for meta-redirect to settle on {final_url}, got {st:?}"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }

            // 3. Slow subresource: dom_ready returns and snapshot succeeds with warnings:["loading"].
            handle
                .navigate(tab.tab_id, &slow_url)
                .await
                .expect("navigate slow-subresource");
            let dom_ready = handle
                .wait(
                    tab.tab_id,
                    WaitRequest {
                        condition: BridgeWaitCondition::DomReady,
                        timeout_ms: 5000,
                    },
                )
                .await
                .expect("wait dom_ready on slow-subresource");
            assert!(dom_ready.performed);

            let snap_slow = handle
                .capture_snapshot(tab.tab_id, None, None, &default_snapshot_request())
                .await
                .expect("snapshot should succeed after dom_ready while subresource is loading");
            assert!(
                snap_slow.warnings.iter().any(|w| w == "loading"),
                "expected warnings to contain 'loading', got {:?}",
                snap_slow.warnings
            );
            assert!(
                snap_slow
                    .elements
                    .iter()
                    .any(|el| el.name.as_deref() == Some("Ready Action")),
                "expected Ready Action button in snapshot during slow subresource load"
            );

            handle.close_tab(tab.tab_id).await.expect("close_tab");
            drop(handle);
            actor_thread.join().expect("actor thread joins cleanly");
        });
    }

    fn test_post_shutdown_returns_engine_error(engine: &WryEngine) {
        // Give the event loop a brief moment to drop after Shutdown.
        thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            matches!(
                engine.list_tabs(),
                Err(browser_domain::BrowserError::EngineError { .. })
            ),
            "expected EngineError after event loop shutdown"
        );
    }
}

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "macos")]
    {
        macos_tests::run()
    }
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("wry_contract: skipped on non-macOS host");
        std::process::ExitCode::SUCCESS
    }
}
