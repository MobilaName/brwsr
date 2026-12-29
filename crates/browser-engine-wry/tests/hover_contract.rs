#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(target_os = "macos")]
mod macos_hover_tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::process::ExitCode;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use browser_domain::{BrowserError, TabId};
    use browser_engine::BrowserEngine;
    use browser_engine_wry::{run_event_loop, WryConfig, WryEngine};
    use page_bridge::SnapshotRequest;

    const HOVER_HTML: &str = r#"<!doctype html>
<html>
  <head><meta charset="utf-8"><title>Hover Fixture</title></head>
  <body>
    <button id="menu-trigger" type="button">More Actions</button>
    <div id="hover-menu" hidden>
      <button id="revealed-action" type="button">Delete Row</button>
    </div>
    <button id="static-btn" type="button">Static Button</button>
    <p id="hover-log">none</p>
    <script>
      (function () {
        var events = [];
        var trigger = document.getElementById('menu-trigger');
        var menu = document.getElementById('hover-menu');
        var log = document.getElementById('hover-log');
        ['pointerover', 'pointerenter', 'mouseover', 'mouseenter', 'mousemove'].forEach(function (name) {
          trigger.addEventListener(name, function () {
            events.push(name);
            log.textContent = events.join(',');
            if (name === 'mouseenter') {
              menu.hidden = false;
            }
          });
        });
      })();
    </script>
  </body>
</html>
"#;

    struct HoverFixtureServer {
        base_url: String,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl HoverFixtureServer {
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
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{HOVER_HTML}",
                                HOVER_HTML.len()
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

    impl Drop for HoverFixtureServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn wait_for_snapshot(
        engine: &mut WryEngine,
        tab_id: TabId,
        expected_url: &str,
    ) -> page_bridge::RawSnapshot {
        let req = SnapshotRequest {
            include_non_interactive: false,
            max_elements: 100,
            max_text_len: 512,
            max_depth: 16,
            root_element_id: None,
            viewport_only: false,
            focus: None,
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let state = engine.tab_state(tab_id).expect("tab_state");
            if !state.loading {
                if let Ok(raw) = engine.capture_snapshot(tab_id, &req) {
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

    fn test_hover_reveals_menu_and_reports_dom_changed(mut engine: WryEngine) {
        let server = HoverFixtureServer::start();
        let hover_url = server.url("/");
        let tab = engine.create_tab(Some(&hover_url)).expect("create_tab");
        let before = wait_for_snapshot(&mut engine, tab.tab_id, &hover_url);
        assert!(
            before
                .elements
                .iter()
                .all(|el| !(el.name.as_deref() == Some("Delete Row") && el.visible)),
            "revealed action must not be visible before hover"
        );

        let trigger_id = before
            .elements
            .iter()
            .find(|el| el.name.as_deref() == Some("More Actions"))
            .expect("More Actions button")
            .bridge_id
            .clone();
        let static_id = before
            .elements
            .iter()
            .find(|el| el.name.as_deref() == Some("Static Button"))
            .expect("Static Button")
            .bridge_id
            .clone();

        let static_outcome = engine
            .hover(tab.tab_id, &static_id)
            .expect("hover static button");
        assert!(static_outcome.performed);
        assert!(!static_outcome.dom_changed);

        let trigger_outcome = engine
            .hover(tab.tab_id, &trigger_id)
            .expect("hover menu trigger");
        assert!(trigger_outcome.performed);
        assert!(
            trigger_outcome.dom_changed,
            "hovering trigger revealed menu so dom_changed must be true"
        );

        let after = engine
            .capture_snapshot(
                tab.tab_id,
                &SnapshotRequest {
                    include_non_interactive: true,
                    max_elements: 100,
                    max_text_len: 512,
                    max_depth: 16,
                    root_element_id: None,
                    viewport_only: false,
                    focus: None,
                },
            )
            .expect("snapshot after hover");
        assert!(
            after
                .elements
                .iter()
                .any(|el| el.name.as_deref() == Some("Delete Row") && el.visible),
            "Delete Row should be visible in snapshot after hover"
        );
        let log_text = after
            .elements
            .iter()
            .find_map(|el| el.text.as_deref().filter(|t| t.contains("pointerover")))
            .expect("hover-log text");
        assert_eq!(
            log_text,
            "pointerover,pointerenter,mouseover,mouseenter,mousemove"
        );

        let missing = engine.hover(tab.tab_id, "b_missing");
        assert!(matches!(missing, Err(BrowserError::InvalidArgument { .. })));

        engine.close_tab(tab.tab_id).expect("close_tab");
    }

    pub fn run() -> ExitCode {
        let config = WryConfig {
            visible: false,
            ..WryConfig::default()
        };

        let result = run_event_loop(config, |engine| {
            thread::spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    test_hover_reveals_menu_and_reports_dom_changed(engine.clone());
                }));
                let _ = engine.shutdown();
                outcome
            })
        });

        match result {
            Ok(Ok(())) => {
                println!("hover_contract: all macOS wry hover tests passed");
                ExitCode::SUCCESS
            }
            Ok(Err(_)) => {
                eprintln!("hover_contract: test thread panicked");
                ExitCode::FAILURE
            }
            Err(err) => {
                eprintln!("hover_contract: event loop failed: {err}");
                ExitCode::FAILURE
            }
        }
    }
}

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "macos")]
    {
        macos_hover_tests::run()
    }
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("hover_contract: skipped on non-macOS host");
        std::process::ExitCode::SUCCESS
    }
}
