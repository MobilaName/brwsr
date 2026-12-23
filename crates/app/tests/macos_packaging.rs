//! Tests for macOS packaging metadata, default app data directory, and bundle layout (T32).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[cfg(target_os = "macos")]
mod macos_tests {
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use app::lifecycle::{AppConfig, DEFAULT_DB_FILENAME};
    use mcp_server::{ConnectionManifest, DEFAULT_MANIFEST_FILENAME};
    use reqwest::header::{ACCEPT, CONTENT_TYPE, ORIGIN};
    use reqwest::StatusCode;
    use serde_json::{json, Value};
    use tempfile::tempdir;

    fn workspace_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("crates dir")
            .parent()
            .expect("workspace root")
            .to_path_buf()
    }

    #[test]
    fn default_app_data_dir_uses_library_application_support_on_macos() {
        let home = std::env::var_os("HOME").expect("HOME should be set on macOS");
        let expected = PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("Brwsr");
        assert_eq!(AppConfig::default_app_data_dir(), expected);
    }

    fn lint_and_parse_plist(path: &Path) -> Value {
        assert!(path.exists(), "missing plist at {}", path.display());

        let lint = Command::new("plutil")
            .arg("-lint")
            .arg(path)
            .output()
            .expect("run plutil -lint");
        assert!(
            lint.status.success(),
            "plutil -lint failed for {}: {}",
            path.display(),
            String::from_utf8_lossy(&lint.stderr)
        );

        let json_out = Command::new("plutil")
            .args(["-convert", "json", "-o", "-"])
            .arg(path)
            .output()
            .expect("convert plist to json");
        assert!(
            json_out.status.success(),
            "plutil -convert json failed for {}",
            path.display()
        );

        serde_json::from_slice(&json_out.stdout).expect("parse plist json")
    }

    #[test]
    fn macos_info_plist_is_valid_and_matches_crate_version() {
        let plist_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("macos")
            .join("Info.plist");
        let plist = lint_and_parse_plist(&plist_path);
        assert_eq!(plist["CFBundlePackageType"], "APPL");
        assert_eq!(plist["CFBundleExecutable"], "brwsr");
        assert_eq!(plist["CFBundleIconFile"], "Brwsr");
        assert_eq!(plist["CFBundleIdentifier"], "io.brwsr.desktop");
        assert_eq!(
            plist["CFBundleShortVersionString"],
            env!("CARGO_PKG_VERSION")
        );
        assert_eq!(plist["CFBundleVersion"], env!("CARGO_PKG_VERSION"));
        assert_eq!(plist["NSHighResolutionCapable"], true);
        assert!(
            !plist["NSCameraUsageDescription"]
                .as_str()
                .unwrap_or("")
                .trim()
                .is_empty(),
            "Info.plist must contain a non-empty NSCameraUsageDescription"
        );
        assert!(
            !plist["NSMicrophoneUsageDescription"]
                .as_str()
                .unwrap_or("")
                .trim()
                .is_empty(),
            "Info.plist must contain a non-empty NSMicrophoneUsageDescription"
        );
        assert!(
            !plist["NSScreenCaptureUsageDescription"]
                .as_str()
                .unwrap_or("")
                .trim()
                .is_empty(),
            "Info.plist must contain a non-empty NSScreenCaptureUsageDescription"
        );
        assert!(
            !plist["NSAudioCaptureUsageDescription"]
                .as_str()
                .unwrap_or("")
                .trim()
                .is_empty(),
            "Info.plist must contain a non-empty NSAudioCaptureUsageDescription"
        );
    }

    #[test]
    fn macos_entitlements_plist_is_valid_and_enables_camera_and_audio_input() {
        let entitlements_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("macos")
            .join("entitlements.plist");
        let entitlements = lint_and_parse_plist(&entitlements_path);
        assert_eq!(entitlements["com.apple.security.device.camera"], true);
        assert_eq!(entitlements["com.apple.security.device.audio-input"], true);
    }

    #[test]
    fn macos_package_script_exists_and_is_executable() {
        use std::os::unix::fs::PermissionsExt;

        let script_path = workspace_root().join("scripts").join("package-macos.sh");
        assert!(
            script_path.exists(),
            "missing packaging script at {}",
            script_path.display()
        );
        let mode = std::fs::metadata(&script_path)
            .expect("stat packaging script")
            .permissions()
            .mode();
        assert_ne!(
            mode & 0o111,
            0,
            "scripts/package-macos.sh must have executable bit set"
        );
    }

    #[test]
    fn macos_package_script_lints_and_passes_entitlements() {
        let script_path = workspace_root().join("scripts").join("package-macos.sh");
        let syntax = Command::new("bash")
            .arg("-n")
            .arg(&script_path)
            .output()
            .expect("run bash -n on package-macos.sh");
        assert!(
            syntax.status.success(),
            "bash -n failed: {}",
            String::from_utf8_lossy(&syntax.stderr)
        );

        let script = fs::read_to_string(&script_path).expect("read package-macos.sh");
        assert!(
            script.contains("entitlements.plist"),
            "scripts/package-macos.sh must reference entitlements.plist"
        );
        assert!(
            script.contains("plutil -lint") && script.contains("ENTITLEMENTS_SRC"),
            "scripts/package-macos.sh must lint entitlements.plist with plutil -lint"
        );
        assert!(
            script.lines().any(|line| {
                line.contains("codesign")
                    && line.contains("--entitlements")
                    && line.contains("ENTITLEMENTS_SRC")
            }),
            "scripts/package-macos.sh must pass --entitlements \"$ENTITLEMENTS_SRC\" to codesign when MACOS_SIGN_IDENTITY is set"
        );
    }

    #[test]
    fn macos_package_script_supports_cargo_target_and_skip_build() {
        use std::os::unix::fs::PermissionsExt;

        let script_path = workspace_root().join("scripts").join("package-macos.sh");

        // 1. SKIP_BUILD=1 + CARGO_TARGET must skip cargo build and look for target/<triple>/release/app.
        let missing_bin = Command::new(&script_path)
            .env("SKIP_BUILD", "1")
            .env("CARGO_TARGET", "nonexistent-test-triple")
            .env_remove("BIN_SRC")
            .output()
            .expect("run package-macos.sh with SKIP_BUILD=1 and CARGO_TARGET");
        assert!(
            !missing_bin.status.success(),
            "expected failure when target binary is missing"
        );
        let stderr = String::from_utf8_lossy(&missing_bin.stderr);
        assert!(
            stderr.contains("target/nonexistent-test-triple/release/app"),
            "expected CARGO_TARGET binary path in error, got: {stderr}"
        );

        // 2. With SKIP_BUILD=1 and an executable BIN_SRC, it assembles Brwsr.app in the output dir.
        let tmp = tempdir().expect("create tempdir");
        let dummy_bin = tmp.path().join("app");
        fs::write(&dummy_bin, "#!/bin/sh\nexit 0\n").expect("write dummy binary");
        let mut perms = fs::metadata(&dummy_bin).expect("stat dummy").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&dummy_bin, perms).expect("chmod dummy");

        let out_dir = tmp.path().join("bundle");
        let packaged = Command::new(&script_path)
            .arg(&out_dir)
            .env("SKIP_BUILD", "1")
            .env("CARGO_TARGET", "aarch64-apple-darwin")
            .env("BIN_SRC", &dummy_bin)
            .env_remove("MACOS_SIGN_IDENTITY")
            .output()
            .expect("run package-macos.sh to assemble Brwsr.app");
        assert!(
            packaged.status.success(),
            "package-macos.sh failed: {}",
            String::from_utf8_lossy(&packaged.stderr)
        );

        let bundle = out_dir.join("Brwsr.app");
        assert!(bundle.join("Contents/Info.plist").is_file());
        assert!(bundle.join("Contents/MacOS/brwsr").is_file());
        assert!(bundle.join("Contents/Resources/Brwsr.icns").is_file());
    }

    #[test]
    fn release_workflow_packages_macos_brwsr_app_bundle() {
        let workflow_path = workspace_root()
            .join(".github")
            .join("workflows")
            .join("release.yml");
        let workflow = fs::read_to_string(&workflow_path).expect("read release.yml");

        let macos_step_start = workflow
            .find("- name: Package artifact (macOS)")
            .expect("release.yml must have 'Package artifact (macOS)' step");
        let linux_step_start = workflow[macos_step_start..]
            .find("- name: Package artifact (Linux)")
            .map(|offset| macos_step_start + offset)
            .expect("release.yml must have 'Package artifact (Linux)' step after macOS step");
        let macos_step = &workflow[macos_step_start..linux_step_start];

        assert!(
            macos_step.contains("if: matrix.os == 'macos'"),
            "macOS packaging step must be gated on matrix.os == 'macos'"
        );
        assert!(
            macos_step.contains("SKIP_BUILD: \"1\"")
                && macos_step.contains("CARGO_TARGET: ${{ matrix.target }}"),
            "macOS packaging step must pass SKIP_BUILD=1 and CARGO_TARGET"
        );
        assert!(
            macos_step.contains("./scripts/package-macos.sh"),
            "macOS packaging step must invoke ./scripts/package-macos.sh"
        );
        assert!(
            macos_step.contains("COPYFILE_DISABLE=1 tar -czf")
                && macos_step.contains("target/${{ matrix.target }}/release/bundle/macos")
                && macos_step.contains("\"Brwsr.app\""),
            "macOS packaging step must archive Brwsr.app from target/<target>/release/bundle/macos"
        );
        assert!(
            !macos_step.contains("${{ matrix.bin_name }}"),
            "macOS packaging step must archive Brwsr.app, not the raw matrix.bin_name binary"
        );
        for required in [
            "Brwsr.app/Contents/Info.plist",
            "Brwsr.app/Contents/MacOS/brwsr",
            "Brwsr.app/Contents/Resources/Brwsr.icns",
        ] {
            assert!(
                macos_step.contains(required),
                "macOS packaging step must verify {required} inside the tarball"
            );
        }
    }

    struct LocalFixture {
        base_url: String,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl LocalFixture {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
            let addr = listener.local_addr().expect("fixture local_addr");
            listener.set_nonblocking(true).expect("set nonblocking");
            let stop = Arc::new(AtomicBool::new(false));
            let stop_bg = Arc::clone(&stop);

            let handle = thread::spawn(move || {
                let html = r#"<!doctype html>
<html>
<head><title>Bundle Smoke Fixture</title></head>
<body>
  <h1>Bundle Smoke Fixture</h1>
  <input id="secret-field" type="password" placeholder="Secret" />
  <input id="name-field" type="text" placeholder="Name" />
  <button id="go-btn" onclick="document.getElementById('out').textContent = 'hello:' + document.getElementById('name-field').value">Go</button>
  <p id="out">idle</p>
</body>
</html>"#;
                while !stop_bg.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let mut buf = [0u8; 2048];
                            let _ = stream.read(&mut buf);
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                html.len(),
                                html
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            let _ = stream.flush();
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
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

    impl Drop for LocalFixture {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    async fn wait_for_file(path: &Path, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if path.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("timed out waiting for {}", path.display());
    }

    struct ChildGuard(Option<std::process::Child>);

    impl ChildGuard {
        fn id(&self) -> u32 {
            self.0.as_ref().expect("child").id()
        }

        fn try_wait(&mut self) -> Option<std::process::ExitStatus> {
            self.0
                .as_mut()
                .expect("child")
                .try_wait()
                .expect("try_wait")
        }

        fn wait_with_output(mut self) -> std::process::Output {
            self.0
                .take()
                .expect("child")
                .wait_with_output()
                .expect("wait child")
        }
    }

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            if let Some(mut child) = self.0.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    async fn mcp_call(
        client: &reqwest::Client,
        endpoint: &str,
        session_id: Option<&str>,
        body: Value,
    ) -> (StatusCode, Option<String>, Value) {
        let mut req = client
            .post(endpoint)
            .header(ORIGIN, "http://127.0.0.1")
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .json(&body);
        if let Some(sid) = session_id {
            req = req.header("mcp-session-id", sid);
        }
        let resp = req.send().await.expect("send mcp request");
        let status = resp.status();
        let next_sid = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        let text = resp.text().await.expect("read response text");
        let json_body = if text.trim().is_empty() {
            Value::Null
        } else if let Some(data_line) = text
            .lines()
            .rev()
            .find(|l| l.starts_with("data: ") && !l["data: ".len()..].trim().is_empty())
        {
            serde_json::from_str(data_line.trim_start_matches("data: "))
                .unwrap_or_else(|e| panic!("parse SSE JSON failed ({e}): {text}"))
        } else {
            serde_json::from_str(&text)
                .unwrap_or_else(|e| panic!("parse JSON failed ({e}): {text}"))
        };
        (status, next_sid, json_body)
    }

    fn assert_tool_ok(tool_name: &str, status: StatusCode, resp: &Value) -> Value {
        assert_eq!(status, StatusCode::OK, "{tool_name} HTTP status: {resp}");
        assert!(
            resp.get("error").is_none(),
            "{tool_name} returned JSON-RPC error: {resp}"
        );
        assert!(
            !resp["result"]["isError"].as_bool().unwrap_or(false),
            "{tool_name} returned MCP tool error: {resp}"
        );
        let text = resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{tool_name} missing content[0].text: {resp}"));
        serde_json::from_str(text)
            .unwrap_or_else(|e| panic!("{tool_name} content JSON parse failed ({e}): {text}"))
    }

    fn quit_bundle_process(child: &mut ChildGuard) -> bool {
        let pid = child.id();
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status();
        for _ in 0..80 {
            if child.try_wait().is_some() {
                return true;
            }
            thread::sleep(Duration::from_millis(100));
        }
        false
    }

    #[tokio::test]
    #[ignore = "requires release bundle via ./scripts/package-macos.sh and GUI session"]
    async fn clean_install_from_macos_bundle_passes_release_checklist() {
        let bundle = workspace_root()
            .join("target")
            .join("release")
            .join("bundle")
            .join("macos")
            .join("Brwsr.app");
        let binary = bundle.join("Contents").join("MacOS").join("brwsr");
        let icon = bundle.join("Contents").join("Resources").join("Brwsr.icns");
        assert!(
            binary.exists(),
            "bundle binary not found at {}; run ./scripts/package-macos.sh first",
            binary.display()
        );
        assert!(
            icon.exists(),
            "bundle icon not found at {}; run ./scripts/package-macos.sh first",
            icon.display()
        );

        let clean_home = tempdir().expect("create clean HOME");
        let app_data_dir = clean_home
            .path()
            .join("Library")
            .join("Application Support")
            .join("Brwsr");
        let manifest_path = app_data_dir.join(DEFAULT_MANIFEST_FILENAME);
        let db_path = app_data_dir.join(DEFAULT_DB_FILENAME);
        let profiles_dir = app_data_dir.join("profiles");

        let fixture = LocalFixture::start();

        // 1. First launch (clean install)
        let mut child = ChildGuard(Some(
            Command::new(&binary)
                .env("HOME", clean_home.path())
                .env("RUST_LOG", "info")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn bundled Brwsr"),
        ));

        wait_for_file(&manifest_path, Duration::from_secs(15)).await;
        assert!(
            db_path.exists(),
            "SQLite DB should be created on clean boot"
        );
        assert!(
            profiles_dir.is_dir(),
            "profiles dir should be created in Application Support"
        );

        let manifest_raw = fs::read_to_string(&manifest_path).expect("read manifest");
        let manifest: ConnectionManifest =
            serde_json::from_str(&manifest_raw).expect("parse manifest");
        assert_eq!(manifest.endpoint, "http://127.0.0.1:51214/mcp");
        assert!(
            manifest.token_file.is_none(),
            "bearer token auth is disabled by default"
        );

        let client = reqwest::Client::new();

        // 2. Origin validation check
        let bad_origin = client
            .post(&manifest.endpoint)
            .header(ORIGIN, "https://evil.example")
            .header(CONTENT_TYPE, "application/json")
            .body(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
            .send()
            .await
            .expect("send bad origin");
        assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);

        // 3. MCP initialize + tab/interaction smoke test (unauthenticated)
        let (status, sid, _init_resp) = mcp_call(
            &client,
            &manifest.endpoint,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "bundle-smoke", "version": "0.1.0" }
                }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let sid = sid.expect("mcp-session-id");

        let _ = mcp_call(
            &client,
            &manifest.endpoint,
            Some(&sid),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        )
        .await;

        let (_, _, tab_res) = mcp_call(
            &client,
            &manifest.endpoint,
            Some(&sid),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "tabs_open", "arguments": { "url": fixture.base_url } }
            }),
        )
        .await;
        let tab_text = tab_res["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("tabs_open failed: {tab_res}"));
        let tab_json: Value = serde_json::from_str(tab_text).expect("tabs_open json");
        let tab_id = tab_json["tab_id"].as_str().expect("tab_id").to_owned();

        let _ = mcp_call(
            &client,
            &manifest.endpoint,
            Some(&sid),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "page_wait",
                    "arguments": { "tab_id": tab_id, "condition": "dom_ready", "timeout_ms": 5000 }
                }
            }),
        )
        .await;

        let (_, _, snap_res) = mcp_call(
            &client,
            &manifest.endpoint,
            Some(&sid),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "page_snapshot", "arguments": { "tab_id": tab_id } }
            }),
        )
        .await;
        let snap_text = snap_res["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("page_snapshot failed: {snap_res}"));
        let snap_json: Value = serde_json::from_str(snap_text).expect("snapshot json");
        let rev = snap_json["document_revision"]
            .as_u64()
            .expect("document_revision");
        let elements = snap_json["elements"].as_array().expect("elements array");

        let secret_id = elements
            .iter()
            .find(|e| e["name"] == "Secret")
            .and_then(|e| e["element_id"].as_str())
            .expect("secret field element_id")
            .to_owned();
        let name_id = elements
            .iter()
            .find(|e| e["name"] == "Name")
            .and_then(|e| e["element_id"].as_str())
            .expect("name field element_id")
            .to_owned();
        let btn_id = elements
            .iter()
            .find(|e| e["name"] == "Go")
            .and_then(|e| e["element_id"].as_str())
            .expect("go button element_id")
            .to_owned();

        let typed_secret = "super-secret-bundle-password-123";
        let typed_name = "AliceBundle";

        let (status, _, type_secret_res) = mcp_call(
            &client,
            &manifest.endpoint,
            Some(&sid),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "page_type",
                    "arguments": {
                        "tab_id": tab_id,
                        "element_id": secret_id,
                        "text": typed_secret,
                        "expected_revision": rev
                    }
                }
            }),
        )
        .await;
        assert_tool_ok("page_type(secret)", status, &type_secret_res);

        let (status, _, type_name_res) = mcp_call(
            &client,
            &manifest.endpoint,
            Some(&sid),
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "page_type",
                    "arguments": {
                        "tab_id": tab_id,
                        "element_id": name_id,
                        "text": typed_name,
                        "expected_revision": rev
                    }
                }
            }),
        )
        .await;
        assert_tool_ok("page_type(name)", status, &type_name_res);

        let (status, _, click_res) = mcp_call(
            &client,
            &manifest.endpoint,
            Some(&sid),
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "page_click",
                    "arguments": {
                        "tab_id": tab_id,
                        "element_id": btn_id,
                        "expected_revision": rev
                    }
                }
            }),
        )
        .await;
        assert_tool_ok("page_click", status, &click_res);

        let (status, _, post_click_snap_res) = mcp_call(
            &client,
            &manifest.endpoint,
            Some(&sid),
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": {
                    "name": "page_snapshot",
                    "arguments": { "tab_id": tab_id, "include_non_interactive": true }
                }
            }),
        )
        .await;
        let post_click_snap =
            assert_tool_ok("page_snapshot(post-click)", status, &post_click_snap_res);
        let post_click_raw = post_click_snap.to_string();
        assert!(
            post_click_raw.contains("hello:AliceBundle"),
            "post-click snapshot should reflect click handler output: {post_click_raw}"
        );
        assert!(
            !post_click_raw.contains(typed_secret),
            "post-click snapshot must mask password value"
        );

        let (status, _, close_res) = mcp_call(
            &client,
            &manifest.endpoint,
            Some(&sid),
            json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": { "name": "tabs_close", "arguments": { "tab_id": tab_id } }
            }),
        )
        .await;
        assert_tool_ok("tabs_close", status, &close_res);

        // 5. Clean shutdown via SIGTERM
        drop(client);
        let exited = quit_bundle_process(&mut child);
        assert!(
            exited,
            "bundle process did not shut down cleanly on SIGTERM"
        );
        let output = child.wait_with_output();
        let logs = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !logs.contains(typed_secret),
            "logs must never contain typed password"
        );
        assert!(
            !logs.contains(typed_name),
            "logs must never contain typed text"
        );
        assert!(
            !logs.contains("Bundle Smoke Fixture"),
            "logs must never contain raw page content"
        );

        if exited {
            assert!(
                output.status.success(),
                "clean shutdown should exit 0, got {:?}",
                output.status
            );
            assert!(
                !manifest_path.exists(),
                "mcp-manifest.json must be removed on clean shutdown"
            );
        }

        // 6. Second launch (profile survives restart)
        let profile_entries_before: Vec<_> = fs::read_dir(&profiles_dir)
            .expect("read profiles dir")
            .filter_map(Result::ok)
            .map(|e| e.file_name())
            .collect();
        assert!(!profile_entries_before.is_empty());

        let mut child2 = ChildGuard(Some(
            Command::new(&binary)
                .env("HOME", clean_home.path())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("relaunch bundled Brwsr"),
        ));
        wait_for_file(&manifest_path, Duration::from_secs(15)).await;

        let profile_entries_after: Vec<_> = fs::read_dir(&profiles_dir)
            .expect("read profiles dir after restart")
            .filter_map(Result::ok)
            .map(|e| e.file_name())
            .collect();
        assert_eq!(profile_entries_before, profile_entries_after);

        let exited2 = quit_bundle_process(&mut child2);
        assert!(exited2, "second bundle run did not shut down cleanly");
        let output2 = child2.wait_with_output();
        assert!(output2.status.success());
        assert!(!manifest_path.exists());
    }
}
