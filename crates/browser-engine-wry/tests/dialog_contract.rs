#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(target_os = "macos")]
mod macos_dialog_tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::process::ExitCode;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use browser_domain::{DialogAction, DialogInfo, DialogKind, DialogResponse, TabId};
    use browser_engine::BrowserEngine;
    use browser_engine_wry::{run_event_loop, WryConfig, WryEngine};
    use page_bridge::SnapshotRequest;

    const DIALOG_HTML: &str = r#"<!doctype html>
<html>
  <head><meta charset="utf-8"><title>Dialog Fixture</title></head>
  <body>
    <button id="btn-alert" type="button" onclick="window.alert('Hello Alert'); document.getElementById('result').textContent = 'alert:ok';">Alert</button>
    <button id="btn-confirm" type="button" onclick="var r = window.confirm('Proceed?'); document.getElementById('result').textContent = 'confirm:' + r;">Confirm</button>
    <button id="btn-prompt" type="button" onclick="var r = window.prompt('Enter name:', 'Alice'); document.getElementById('result').textContent = 'prompt:' + r;">Prompt</button>
    <p id="result">idle</p>
  </body>
</html>
"#;

    struct DialogFixtureServer {
        base_url: String,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl DialogFixtureServer {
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
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{DIALOG_HTML}",
                                DIALOG_HTML.len()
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

    impl Drop for DialogFixtureServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn snapshot_req() -> SnapshotRequest {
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

    fn wait_for_snapshot(
        engine: &mut WryEngine,
        tab_id: TabId,
        expected_url: &str,
    ) -> page_bridge::RawSnapshot {
        let req = snapshot_req();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(state) = engine.tab_state(tab_id) {
                if !state.loading && state.url.starts_with(expected_url) {
                    if let Ok(snap) = engine.capture_snapshot(tab_id, &req) {
                        if !snap.elements.is_empty() {
                            return snap;
                        }
                    }
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for snapshot on {expected_url}"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn wait_for_pending_dialog(engine: &WryEngine, tab_id: TabId) -> DialogInfo {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(state) = engine.tab_state(tab_id) {
                if let Some(dialog) = state.pending_dialog {
                    return dialog;
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for pending dialog"
            );
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn wait_for_result_text(engine: &mut WryEngine, tab_id: TabId, expected: &str) {
        let req = snapshot_req();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(snap) = engine.capture_snapshot(tab_id, &req) {
                if snap
                    .elements
                    .iter()
                    .any(|el| el.text.as_deref() == Some(expected))
                {
                    return;
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for result text '{expected}'"
            );
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn find_button(snap: &page_bridge::RawSnapshot, name: &str) -> String {
        snap.elements
            .iter()
            .find(|el| el.role == "button" && el.name.as_deref() == Some(name))
            .expect("missing button")
            .bridge_id
            .clone()
    }

    pub fn run() -> ExitCode {
        let server = DialogFixtureServer::start();
        let target_url = server.url("/");

        let config = WryConfig {
            title: "Brwsr Dialog Contract".to_owned(),
            width: 800.0,
            height: 600.0,
            visible: false,
            command_timeout: Duration::from_secs(10),
            content_top_inset: 0.0,
            ..WryConfig::default()
        };

        let res = run_event_loop(config, move |engine| {
            thread::spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut engine = engine.clone();
                    let tab = engine.create_tab(Some(&target_url)).unwrap();
                    let snap = wait_for_snapshot(&mut engine, tab.tab_id, &target_url);

                    // 1. Alert dialog
                    let alert_btn = find_button(&snap, "Alert");
                    let mut click_engine = engine.clone();
                    let tab_id = tab.tab_id;
                    let click_thread =
                        thread::spawn(move || click_engine.click(tab_id, &alert_btn));
                    let alert_dialog = wait_for_pending_dialog(&engine, tab.tab_id);
                    assert_eq!(alert_dialog.kind, DialogKind::Alert);
                    assert_eq!(alert_dialog.message, "Hello Alert");
                    assert_eq!(alert_dialog.default_value, None);

                    let snap_while_dialog = engine
                        .capture_snapshot(tab.tab_id, &snapshot_req())
                        .unwrap();
                    assert!(snap_while_dialog
                        .warnings
                        .iter()
                        .any(|w| w.contains("pending_dialog") && w.contains("Hello Alert")));

                    engine
                        .respond_dialog(
                            tab.tab_id,
                            &DialogResponse {
                                action: DialogAction::Accept,
                                prompt_text: None,
                            },
                        )
                        .unwrap();
                    click_thread.join().unwrap().unwrap();
                    assert!(engine
                        .tab_state(tab.tab_id)
                        .unwrap()
                        .pending_dialog
                        .is_none());
                    wait_for_result_text(&mut engine, tab.tab_id, "alert:ok");

                    // 2. Confirm dialog (dismiss -> false)
                    let snap2 = engine
                        .capture_snapshot(tab.tab_id, &snapshot_req())
                        .unwrap();
                    let confirm_btn = find_button(&snap2, "Confirm");
                    let mut click_engine = engine.clone();
                    let click_thread =
                        thread::spawn(move || click_engine.click(tab_id, &confirm_btn));
                    let confirm_dialog = wait_for_pending_dialog(&engine, tab.tab_id);
                    assert_eq!(confirm_dialog.kind, DialogKind::Confirm);
                    assert_eq!(confirm_dialog.message, "Proceed?");
                    engine
                        .respond_dialog(
                            tab.tab_id,
                            &DialogResponse {
                                action: DialogAction::Dismiss,
                                prompt_text: None,
                            },
                        )
                        .unwrap();
                    click_thread.join().unwrap().unwrap();
                    wait_for_result_text(&mut engine, tab.tab_id, "confirm:false");

                    // 3. Prompt dialog (accept with custom text)
                    let snap3 = engine
                        .capture_snapshot(tab.tab_id, &snapshot_req())
                        .unwrap();
                    let prompt_btn = find_button(&snap3, "Prompt");
                    let mut click_engine = engine.clone();
                    let click_thread =
                        thread::spawn(move || click_engine.click(tab_id, &prompt_btn));
                    let prompt_dialog = wait_for_pending_dialog(&engine, tab.tab_id);
                    assert_eq!(prompt_dialog.kind, DialogKind::Prompt);
                    assert_eq!(prompt_dialog.message, "Enter name:");
                    assert_eq!(prompt_dialog.default_value.as_deref(), Some("Alice"));
                    engine
                        .respond_dialog(
                            tab.tab_id,
                            &DialogResponse {
                                action: DialogAction::Accept,
                                prompt_text: Some("Bob".to_owned()),
                            },
                        )
                        .unwrap();
                    click_thread.join().unwrap().unwrap();
                    wait_for_result_text(&mut engine, tab.tab_id, "prompt:Bob");
                }));
                let _ = engine.shutdown();
                if let Err(payload) = outcome {
                    std::panic::resume_unwind(payload);
                }
            })
        });

        match res {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("dialog_contract failed: {err}");
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    macos_dialog_tests::run()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("dialog_contract skipped on non-macOS host");
}
