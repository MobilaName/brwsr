#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(target_os = "macos")]
mod macos_upload_tests {
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::process::ExitCode;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use browser_domain::{Capability, TabId, UploadPolicy};
    use browser_engine::BrowserEngine;
    use browser_engine_wry::{
        platform_descriptor, run_event_loop, TargetPlatform, WryConfig, WryEngine,
    };
    use page_bridge::SnapshotRequest;
    use tempfile::tempdir;

    const UPLOAD_HTML: &str = r#"<!doctype html>
<html>
  <head><meta charset="utf-8"><title>Upload Fixture</title></head>
  <body>
    <label for="single-file">Single File</label>
    <input id="single-file" type="file" accept=".txt,image/*" aria-label="Single File" />
    <label for="multi-file">Multi File</label>
    <input id="multi-file" type="file" multiple aria-label="Multi File" />
    <input id="plain-text" type="text" aria-label="Plain Text" />
    <p id="upload-log">none</p>
    <script>
      (function () {
        var events = [];
        function describeFiles(el) {
          var list = [];
          for (var i = 0; i < el.files.length; i += 1) {
            list.push(el.files[i].name + ':' + el.files[i].size);
          }
          return list.join('+');
        }
        function attach(id) {
          var el = document.getElementById(id);
          ['input', 'change'].forEach(function (evName) {
            el.addEventListener(evName, function () {
              events.push(id + ':' + evName + ':' + describeFiles(el));
              document.getElementById('upload-log').textContent = events.join('|');
            });
          });
        }
        attach('single-file');
        attach('multi-file');
      })();
    </script>
  </body>
</html>
"#;

    struct UploadFixtureServer {
        base_url: String,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl UploadFixtureServer {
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
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{UPLOAD_HTML}",
                                UPLOAD_HTML.len()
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

    impl Drop for UploadFixtureServer {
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
            if let Ok(snap) = engine.capture_snapshot(tab_id, &req) {
                if snap.url.starts_with(expected_url) && snap.elements.len() >= 3 {
                    return snap;
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for upload fixture snapshot"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn find_input_id(snap: &page_bridge::RawSnapshot, name: &str) -> String {
        snap.elements
            .iter()
            .find(|el| el.input_type.is_some() && el.name.as_deref() == Some(name))
            .expect("input element not found in snapshot")
            .bridge_id
            .clone()
    }

    fn read_log(engine: &mut WryEngine, tab_id: TabId) -> String {
        let req = SnapshotRequest {
            include_non_interactive: true,
            max_elements: 100,
            max_text_len: 512,
            max_depth: 16,
            root_element_id: None,
            viewport_only: false,
            focus: None,
        };
        let snap = engine.capture_snapshot(tab_id, &req).expect("snapshot log");
        snap.elements
            .iter()
            .filter_map(|el| el.text.as_deref())
            .find(|t| t.contains("single-file:") || t.contains("multi-file:"))
            .unwrap_or("")
            .to_owned()
    }

    pub fn run() -> ExitCode {
        // Unverified platforms must not advertise Capability::FileUpload.
        for platform in [
            TargetPlatform::Linux,
            TargetPlatform::Windows,
            TargetPlatform::Other,
        ] {
            assert!(
                !platform_descriptor(platform)
                    .capabilities
                    .has(Capability::FileUpload),
                "unverified platform {platform:?} must not declare Capability::FileUpload"
            );
        }
        assert!(platform_descriptor(TargetPlatform::MacOs)
            .capabilities
            .has(Capability::FileUpload));

        let root = tempdir().expect("tempdir");
        let allowed_dir = root.path().join("uploads");
        fs::create_dir(&allowed_dir).expect("create uploads dir");

        let txt_file = allowed_dir.join("hello.txt");
        let png_file = allowed_dir.join("pic.png");
        let pdf_file = allowed_dir.join("doc.pdf");
        let secret_file = root.path().join("secret.txt");
        fs::write(&txt_file, b"hello").expect("write txt");
        fs::write(&png_file, b"PNGDATA").expect("write png");
        fs::write(&pdf_file, b"%PDF").expect("write pdf");
        fs::write(&secret_file, b"top-secret").expect("write secret");

        let escape_link = allowed_dir.join("escape.txt");
        std::os::unix::fs::symlink(&secret_file, &escape_link).expect("create symlink");

        let server = UploadFixtureServer::start();
        let fixture_url = server.url("/upload");

        let config = WryConfig {
            title: "Brwsr Upload Contract".to_owned(),
            visible: false,
            upload_policy: UploadPolicy::allow_dirs(vec![allowed_dir.clone()]),
            ..WryConfig::default()
        };

        let result = run_event_loop(config, move |mut engine| {
            thread::spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    assert!(engine.capabilities().has(Capability::FileUpload));

                    let tab = engine.create_tab(Some(&fixture_url)).expect("create tab");
                    let snap = wait_for_snapshot(&mut engine, tab.tab_id, &fixture_url);

                    let single_id = find_input_id(&snap, "Single File");
                    let multi_id = find_input_id(&snap, "Multi File");
                    let text_id = find_input_id(&snap, "Plain Text");

                    // 1. Valid single-file upload fires input + change events
                    let single_res = engine
                        .upload_files(
                            tab.tab_id,
                            &single_id,
                            &[txt_file.to_string_lossy().into_owned()],
                        )
                        .expect("single file upload");
                    assert!(single_res.performed);

                    // 2. Multi-file upload on single-file input -> INVALID_ARGUMENT
                    let multi_on_single = engine
                        .upload_files(
                            tab.tab_id,
                            &single_id,
                            &[
                                txt_file.to_string_lossy().into_owned(),
                                png_file.to_string_lossy().into_owned(),
                            ],
                        )
                        .expect_err("single-file input must reject multiple files");
                    assert_eq!(multi_on_single.error_code(), "INVALID_ARGUMENT");

                    // 3. Accept constraint mismatch (.pdf on accept=".txt,image/*") -> INVALID_ARGUMENT
                    let accept_err = engine
                        .upload_files(
                            tab.tab_id,
                            &single_id,
                            &[pdf_file.to_string_lossy().into_owned()],
                        )
                        .expect_err("accept mismatch must fail");
                    assert_eq!(accept_err.error_code(), "INVALID_ARGUMENT");

                    // 4. Valid multi-file upload on <input type="file" multiple>
                    let multi_res = engine
                        .upload_files(
                            tab.tab_id,
                            &multi_id,
                            &[
                                txt_file.to_string_lossy().into_owned(),
                                png_file.to_string_lossy().into_owned(),
                            ],
                        )
                        .expect("multi file upload");
                    assert!(multi_res.performed);

                    // Verify DOM received both input + change events with exact names and sizes
                    let log = read_log(&mut engine, tab.tab_id);
                    assert!(
                        log.contains("single-file:input:hello.txt:5")
                            && log.contains("single-file:change:hello.txt:5"),
                        "expected single-file input+change events, got: {log}"
                    );
                    assert!(
                        log.contains("multi-file:input:hello.txt:5+pic.png:7")
                            && log.contains("multi-file:change:hello.txt:5+pic.png:7"),
                        "expected multi-file input+change events, got: {log}"
                    );

                    // 5. Non-file input -> INVALID_ARGUMENT
                    let non_file_err = engine
                        .upload_files(
                            tab.tab_id,
                            &text_id,
                            &[txt_file.to_string_lossy().into_owned()],
                        )
                        .expect_err("non-file input must fail");
                    assert_eq!(non_file_err.error_code(), "INVALID_ARGUMENT");

                    // 6. Path traversal escaping allowed dir -> PERMISSION_DENIED
                    let traversal = allowed_dir.join("..").join("secret.txt");
                    let trav_err = engine
                        .upload_files(
                            tab.tab_id,
                            &single_id,
                            &[traversal.to_string_lossy().into_owned()],
                        )
                        .expect_err("path traversal must fail");
                    assert_eq!(trav_err.error_code(), "PERMISSION_DENIED");

                    // 7. Symlink escaping allowed dir -> PERMISSION_DENIED
                    let sym_err = engine
                        .upload_files(
                            tab.tab_id,
                            &single_id,
                            &[escape_link.to_string_lossy().into_owned()],
                        )
                        .expect_err("symlink escape must fail");
                    assert_eq!(sym_err.error_code(), "PERMISSION_DENIED");
                }));

                let _ = engine.shutdown();
                if let Err(payload) = outcome {
                    std::panic::resume_unwind(payload);
                }
            })
        });

        match result {
            Ok(()) => {
                println!("upload_contract: ok");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("upload_contract failed: {err}");
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    macos_upload_tests::run()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("upload_contract skipped: only verified on macOS WKWebView");
}
