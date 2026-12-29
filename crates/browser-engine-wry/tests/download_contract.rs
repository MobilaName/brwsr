#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(target_os = "macos")]
mod macos_download_tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::process::ExitCode;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use browser_domain::{Capability, DownloadPolicy, DownloadState, TabId};
    use browser_engine::BrowserEngine;
    use browser_engine_wry::{run_event_loop, WryConfig, WryEngine};
    use page_bridge::SnapshotRequest;

    const INDEX_HTML: &str = r#"<!doctype html>
<html>
  <head><meta charset="utf-8"><title>Download Fixture</title></head>
  <body>
    <a id="dl-normal" download="hello.txt" href="/file">Download Hello</a>
    <a id="dl-traversal" download="../../evil.txt" href="/traversal">Download Traversal</a>
  </body>
</html>
"#;
    const FILE_BODY: &str = "Hello from Brwsr download test!";
    const TRAVERSAL_BODY: &str = "sanitized payload";

    struct DownloadFixtureServer {
        base_url: String,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl DownloadFixtureServer {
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
                            let resp = match path {
                                "/file" => format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=\"hello.txt\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{FILE_BODY}",
                                    FILE_BODY.len()
                                ),
                                "/traversal" => format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=\"../../evil.txt\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{TRAVERSAL_BODY}",
                                    TRAVERSAL_BODY.len()
                                ),
                                _ => format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{INDEX_HTML}",
                                    INDEX_HTML.len()
                                ),
                            };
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

    impl Drop for DownloadFixtureServer {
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

    fn wait_for_element_id(engine: &mut WryEngine, tab_id: TabId, label: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(snap) = engine.capture_snapshot(tab_id, &snapshot_req()) {
                if let Some(el) = snap
                    .elements
                    .iter()
                    .find(|e| e.name.as_deref() == Some(label) || e.text.as_deref() == Some(label))
                {
                    return el.bridge_id.clone();
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for element {label:?}"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn wait_for_completed_count(
        engine: &WryEngine,
        expected: usize,
    ) -> Vec<browser_domain::DownloadInfo> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let list = engine.list_downloads().expect("list_downloads");
            let completed = list
                .iter()
                .filter(|d| d.state == DownloadState::Completed)
                .count();
            if completed >= expected {
                return list;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {expected} completed download(s); current: {list:?}"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn run() -> ExitCode {
        let server = DownloadFixtureServer::start();
        let fixture_url = server.url("/");
        let download_dir =
            std::env::temp_dir().join(format!("brwsr-download-contract-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&download_dir);
        let expected_dir = download_dir.clone();

        let config = WryConfig {
            title: "Brwsr Download Contract".to_owned(),
            visible: false,
            download_dir: download_dir.clone(),
            download_policy: DownloadPolicy::Allow,
            ..WryConfig::default()
        };

        let result = run_event_loop(config, move |mut engine| {
            thread::spawn(move || {
                let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    assert!(engine.capabilities().has(Capability::Downloads));
                    assert!(engine.list_downloads().unwrap().is_empty());

                    let tab = engine
                        .create_tab(Some(&fixture_url))
                        .expect("create fixture tab");

                    // 1. Normal download link
                    let normal_id = wait_for_element_id(&mut engine, tab.tab_id, "Download Hello");
                    engine.click(tab.tab_id, &normal_id).expect("click normal");

                    let list1 = wait_for_completed_count(&engine, 1);
                    let dl1 = &list1[0];
                    assert_eq!(dl1.filename, "hello.txt");
                    assert_eq!(dl1.mime_type.as_deref(), Some("text/plain"));
                    assert_eq!(dl1.bytes_received, FILE_BODY.len() as u64);
                    let path1 = PathBuf::from(dl1.path.as_deref().expect("completed path"));
                    assert_eq!(path1.parent(), Some(expected_dir.as_path()));
                    assert_eq!(std::fs::read_to_string(&path1).unwrap(), FILE_BODY);

                    // 2. Path-traversal download link must be sanitized inside download_dir
                    let trav_id =
                        wait_for_element_id(&mut engine, tab.tab_id, "Download Traversal");
                    engine.click(tab.tab_id, &trav_id).expect("click traversal");

                    let list2 = wait_for_completed_count(&engine, 2);
                    let dl2 = &list2[1];
                    assert!(!dl2.filename.contains('/'));
                    assert!(!dl2.filename.contains('\\'));
                    assert!(!dl2.filename.starts_with('.'));
                    assert!(dl2.filename.ends_with("evil.txt"));
                    assert_eq!(dl2.bytes_received, TRAVERSAL_BODY.len() as u64);
                    let path2 = PathBuf::from(dl2.path.as_deref().expect("completed path"));
                    assert_eq!(path2.parent(), Some(expected_dir.as_path()));
                    assert_eq!(std::fs::read_to_string(&path2).unwrap(), TRAVERSAL_BODY);
                }));
                let _ = engine.shutdown();
                if let Err(payload) = run {
                    std::panic::resume_unwind(payload);
                }
            })
        });

        let _ = std::fs::remove_dir_all(&download_dir);

        match result {
            Ok(()) => {
                println!("download_contract: OK");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("download_contract failed: {err}");
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    macos_download_tests::run()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("download_contract: skipped on unverified non-macOS platform");
}
