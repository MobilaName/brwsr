#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(target_os = "macos")]
mod macos_select_tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::process::ExitCode;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use browser_domain::{BrowserError, TabId};
    use browser_engine::{BrowserEngine, SelectRequest};
    use browser_engine_wry::{run_event_loop, WryConfig, WryEngine};
    use page_bridge::SnapshotRequest;

    const SELECT_HTML: &str = r#"<!doctype html>
<html>
  <head><meta charset="utf-8"><title>Select Fixture</title></head>
  <body>
    <label for="country">Country</label>
    <select id="country" aria-label="Country">
      <option value="us">United States</option>
      <option value="ca">Canada</option>
      <option value="uk">United Kingdom</option>
    </select>
    <div id="size-listbox" role="listbox" aria-label="Size">
      <div role="option" data-value="sm" aria-selected="true">Small</div>
      <div role="option" data-value="lg" aria-selected="false">Large</div>
    </div>
    <button id="plain-btn" type="button">Plain</button>
    <p id="select-log">none</p>
    <script>
      (function () {
        var events = [];
        function record(ev) {
          events.push(ev.type + ':' + (ev.target.value || ev.target.id));
          document.getElementById('select-log').textContent = events.join(',');
        }
        var sel = document.getElementById('country');
        sel.addEventListener('input', record);
        sel.addEventListener('change', record);
        var lb = document.getElementById('size-listbox');
        lb.addEventListener('input', record);
        lb.addEventListener('change', record);
      })();
    </script>
  </body>
</html>
"#;

    struct SelectFixtureServer {
        base_url: String,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl SelectFixtureServer {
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
                            let mut buf = [0u8; 2048];
                            let _ = stream.read(&mut buf);
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{SELECT_HTML}",
                                SELECT_HTML.len()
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

    impl Drop for SelectFixtureServer {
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
            include_non_interactive: true,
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

    fn test_select_option_on_select_and_listbox(mut engine: WryEngine) {
        let server = SelectFixtureServer::start();
        let select_url = server.url("/select");
        let tab = engine.create_tab(Some(&select_url)).expect("create_tab");
        let raw = wait_for_snapshot(&mut engine, tab.tab_id, &select_url);

        let country_id = raw
            .elements
            .iter()
            .find(|el| el.role == "combobox" && el.name.as_deref() == Some("Country"))
            .expect("Country select")
            .bridge_id
            .clone();
        let listbox_id = raw
            .elements
            .iter()
            .find(|el| el.name.as_deref() == Some("Size"))
            .expect("Size listbox")
            .bridge_id
            .clone();
        let btn_id = raw
            .elements
            .iter()
            .find(|el| el.name.as_deref() == Some("Plain"))
            .expect("Plain button")
            .bridge_id
            .clone();

        let res_val = engine
            .select(
                tab.tab_id,
                &SelectRequest {
                    element_id: country_id.clone(),
                    value: Some("ca".to_owned()),
                    label: None,
                    index: None,
                },
            )
            .expect("select by value");
        assert!(res_val.performed);
        assert!(res_val.dom_changed);

        let res_lbl = engine
            .select(
                tab.tab_id,
                &SelectRequest {
                    element_id: country_id.clone(),
                    value: None,
                    label: Some("United Kingdom".to_owned()),
                    index: None,
                },
            )
            .expect("select by label");
        assert!(res_lbl.performed);

        let res_idx = engine
            .select(
                tab.tab_id,
                &SelectRequest {
                    element_id: country_id.clone(),
                    value: None,
                    label: None,
                    index: Some(0),
                },
            )
            .expect("select by index");
        assert!(res_idx.performed);

        let res_lb = engine
            .select(
                tab.tab_id,
                &SelectRequest {
                    element_id: listbox_id,
                    value: None,
                    label: Some("Large".to_owned()),
                    index: None,
                },
            )
            .expect("select listbox option");
        assert!(res_lb.performed);

        let bad_opt = engine.select(
            tab.tab_id,
            &SelectRequest {
                element_id: country_id,
                value: Some("mars".to_owned()),
                label: None,
                index: None,
            },
        );
        assert!(matches!(bad_opt, Err(BrowserError::InvalidArgument { .. })));

        let non_select = engine.select(
            tab.tab_id,
            &SelectRequest {
                element_id: btn_id,
                value: None,
                label: None,
                index: Some(0),
            },
        );
        assert!(matches!(
            non_select,
            Err(BrowserError::InvalidArgument { .. })
        ));

        let snap = engine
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
            .expect("snapshot after select");
        let log_text = snap
            .elements
            .iter()
            .find_map(|el| el.text.as_deref().filter(|t| t.contains("input:")))
            .expect("select-log text");
        assert!(
            log_text.contains("input:ca,change:ca,input:uk,change:uk,input:us,change:us"),
            "expected input+change events for <select>, got {log_text}"
        );
        assert!(
            log_text.contains("input:size-listbox,change:size-listbox"),
            "expected input+change events for listbox, got {log_text}"
        );
        let large_opt = snap
            .elements
            .iter()
            .find(|el| el.role == "option" && el.name.as_deref() == Some("Large"))
            .expect("Large option");
        assert_eq!(large_opt.selected, Some(true));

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
                    test_select_option_on_select_and_listbox(engine.clone());
                }));
                let _ = engine.shutdown();
                outcome
            })
        });

        match result {
            Ok(Ok(())) => {
                println!("select_contract: all macOS wry select tests passed");
                ExitCode::SUCCESS
            }
            Ok(Err(_)) => {
                eprintln!("select_contract: test thread panicked");
                ExitCode::FAILURE
            }
            Err(err) => {
                eprintln!("select_contract: event loop failed: {err}");
                ExitCode::FAILURE
            }
        }
    }
}

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "macos")]
    {
        macos_select_tests::run()
    }
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("select_contract: skipped on non-macOS host");
        std::process::ExitCode::SUCCESS
    }
}
