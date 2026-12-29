#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(target_os = "macos")]
mod macos_drag_tests {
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
    use page_bridge::{DragRequest, SnapshotRequest};

    const DRAG_HTML: &str = r#"<!doctype html>
<html>
  <head>
    <meta charset="utf-8">
    <title>Drag Fixture</title>
    <style>
      #todo-list, #done-list { min-height: 60px; padding: 8px; border: 1px solid #333; }
      #item-a { padding: 6px; background: #eee; }
      #slider { width: 200px; }
    </style>
  </head>
  <body>
    <ul id="todo-list" aria-label="Todo List">
      <li id="item-a" draggable="true" aria-label="Task A">Task A</li>
    </ul>
    <ul id="done-list" role="region" aria-label="Done List" tabindex="0"></ul>
    <input id="slider" type="range" min="0" max="100" step="5" value="20" aria-label="Volume Slider" />
    <p id="drag-log">none</p>
    <p id="slider-log">20</p>
    <script>
      (function () {
        var events = [];
        var item = document.getElementById('item-a');
        var done = document.getElementById('done-list');
        var dragLog = document.getElementById('drag-log');
        item.addEventListener('dragstart', function (e) {
          events.push('dragstart');
          if (e.dataTransfer) {
            e.dataTransfer.setData('text/plain', 'item-a');
          }
          dragLog.textContent = events.join(',');
        });
        done.addEventListener('dragover', function (e) {
          e.preventDefault();
        });
        done.addEventListener('drop', function (e) {
          e.preventDefault();
          events.push('drop');
          done.appendChild(item);
          dragLog.textContent = events.join(',');
        });

        var slider = document.getElementById('slider');
        var sliderLog = document.getElementById('slider-log');
        slider.addEventListener('input', function () {
          sliderLog.textContent = slider.value;
        });
      })();
    </script>
  </body>
</html>
"#;

    struct DragFixtureServer {
        base_url: String,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl DragFixtureServer {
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
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{DRAG_HTML}",
                                DRAG_HTML.len()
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

    impl Drop for DragFixtureServer {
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

    fn test_drag_list_item_and_range_slider(mut engine: WryEngine) {
        let server = DragFixtureServer::start();
        let drag_url = server.url("/");
        let tab = engine.create_tab(Some(&drag_url)).expect("create_tab");
        let before = wait_for_snapshot(&mut engine, tab.tab_id, &drag_url);

        let item_id = before
            .elements
            .iter()
            .find(|el| el.name.as_deref() == Some("Task A"))
            .expect("Task A draggable item")
            .bridge_id
            .clone();
        let done_id = before
            .elements
            .iter()
            .find(|el| el.name.as_deref() == Some("Done List"))
            .expect("Done List drop target")
            .bridge_id
            .clone();
        let slider_id = before
            .elements
            .iter()
            .find(|el| el.role == "slider")
            .expect("Volume Slider")
            .bridge_id
            .clone();

        // 1. Drag Task A onto Done List
        let list_outcome = engine
            .drag(
                tab.tab_id,
                &DragRequest {
                    source_element_id: item_id.clone(),
                    target_element_id: Some(done_id),
                    delta_x: None,
                    delta_y: None,
                },
            )
            .expect("drag list item onto drop target");
        assert!(list_outcome.performed);
        assert!(list_outcome.dom_changed);

        // 2. Drag Volume Slider by delta_x = 50 (200px width, 0..100, step 5 => 20 -> 45)
        let slider_outcome = engine
            .drag(
                tab.tab_id,
                &DragRequest {
                    source_element_id: slider_id,
                    target_element_id: None,
                    delta_x: Some(50),
                    delta_y: None,
                },
            )
            .expect("drag range slider");
        assert!(slider_outcome.performed);
        assert!(slider_outcome.dom_changed);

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
            .expect("snapshot after drag");
        assert!(
            after
                .elements
                .iter()
                .any(|el| el.text.as_deref() == Some("dragstart,drop")),
            "expected dragstart,drop log in snapshot"
        );
        let slider_after = after
            .elements
            .iter()
            .find(|el| el.role == "slider")
            .expect("slider after drag");
        assert_eq!(slider_after.value.as_deref(), Some("45"));

        // Invalid combination rejected
        let invalid = engine.drag(
            tab.tab_id,
            &DragRequest {
                source_element_id: item_id,
                target_element_id: None,
                delta_x: None,
                delta_y: None,
            },
        );
        assert!(matches!(invalid, Err(BrowserError::InvalidArgument { .. })));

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
                    test_drag_list_item_and_range_slider(engine.clone());
                }));
                let _ = engine.shutdown();
                outcome
            })
        });

        match result {
            Ok(Ok(())) => {
                println!("drag_contract: all macOS wry drag tests passed");
                ExitCode::SUCCESS
            }
            Ok(Err(_)) => {
                eprintln!("drag_contract: test thread panicked");
                ExitCode::FAILURE
            }
            Err(err) => {
                eprintln!("drag_contract: event loop failed: {err}");
                ExitCode::FAILURE
            }
        }
    }
}

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "macos")]
    {
        macos_drag_tests::run()
    }
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("drag_contract: skipped on non-macOS host");
        std::process::ExitCode::SUCCESS
    }
}
