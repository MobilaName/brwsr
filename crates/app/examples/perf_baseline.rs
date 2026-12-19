//! Reproducible performance baseline harness for Agent Browser on macOS.
//!
//! Measures:
//! 1. Cold start to MCP-ready (spawning the release `app` binary).
//! 2. Idle RSS (host `app` process + newly spawned WebKit XPC processes).
//! 3. Per-tab RSS (delta across 1, 2, 3 open tabs loaded with a local fixture).
//! 4. `page_snapshot` latency at 100, 500, and 2000 DOM nodes.
//! 5. `page_type` and `page_click` latency on the form fixture.
//! 6. `page_screenshot` latency (PNG) on the form fixture.
//!
//! Run with:
//! `cargo build --release -p app && cargo run --release -p app --example perf_baseline`

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashSet;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
struct LatencyStats {
    count: usize,
    min_ms: f64,
    median_ms: f64,
    p95_ms: f64,
    max_ms: f64,
}

impl LatencyStats {
    fn from_samples(samples: &[Duration]) -> Option<Self> {
        if samples.is_empty() {
            return None;
        }
        let mut ms: Vec<f64> = samples.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
        ms.sort_by(f64::total_cmp);
        let n = ms.len();
        let median_ms = if n % 2 == 1 {
            ms[n / 2]
        } else {
            (ms[n / 2 - 1] + ms[n / 2]) / 2.0
        };
        let p95_idx = (n * 95).div_ceil(100).saturating_sub(1).min(n - 1);
        Some(Self {
            count: n,
            min_ms: ms[0],
            median_ms,
            p95_ms: ms[p95_idx],
            max_ms: ms[n - 1],
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcessRss {
    pid: u32,
    ppid: u32,
    rss_kib: u64,
    comm: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct WebKitRssBreakdown {
    web_content_count: usize,
    web_content_kib: u64,
    networking_count: usize,
    networking_kib: u64,
    gpu_count: usize,
    gpu_kib: u64,
}

impl WebKitRssBreakdown {
    fn total_kib(&self) -> u64 {
        self.web_content_kib + self.networking_kib + self.gpu_kib
    }
}

fn parse_ps_rss_output(stdout: &str) -> Vec<ProcessRss> {
    stdout
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return None;
            }
            let mut parts = trimmed.split_whitespace();
            let pid = parts.next()?.parse::<u32>().ok()?;
            let ppid = parts.next()?.parse::<u32>().ok()?;
            let rss_kib = parts.next()?.parse::<u64>().ok()?;
            let comm = parts.collect::<Vec<_>>().join(" ");
            if comm.is_empty() {
                return None;
            }
            Some(ProcessRss {
                pid,
                ppid,
                rss_kib,
                comm,
            })
        })
        .collect()
}

fn sum_new_webkit_rss_kib(before: &[ProcessRss], after: &[ProcessRss]) -> WebKitRssBreakdown {
    let seen: HashSet<u32> = before.iter().map(|p| p.pid).collect();
    let mut out = WebKitRssBreakdown::default();
    for proc in after {
        if seen.contains(&proc.pid) {
            continue;
        }
        if proc.comm.contains("com.apple.WebKit.WebContent") {
            out.web_content_count += 1;
            out.web_content_kib += proc.rss_kib;
        } else if proc.comm.contains("com.apple.WebKit.Networking") {
            out.networking_count += 1;
            out.networking_kib += proc.rss_kib;
        } else if proc.comm.contains("com.apple.WebKit.GPU") {
            out.gpu_count += 1;
            out.gpu_kib += proc.rss_kib;
        }
    }
    out
}

fn main() -> std::process::ExitCode {
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("perf_baseline is macOS-only");
        return std::process::ExitCode::FAILURE;
    }
    #[cfg(target_os = "macos")]
    {
        macos_perf::run()
    }
}

#[cfg(target_os = "macos")]
mod macos_perf {
    use std::fmt::Write as _;
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitCode};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use app::lifecycle::{AppConfig, AppRuntime};
    use app::shell::{run_desktop_shell, ShellConfig};
    use mcp_server::{ConnectionManifest, DEFAULT_MANIFEST_FILENAME};
    use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, ORIGIN};
    use reqwest::StatusCode;
    use serde_json::{json, Value};
    use tempfile::tempdir;

    use super::{parse_ps_rss_output, sum_new_webkit_rss_kib, LatencyStats, ProcessRss};

    const FORM_HTML: &str = include_str!("../../../tests/fixtures/form.html");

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
                                let (status, body) = serve_route(target);
                                let resp = format!(
                                    "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                );
                                let _ = stream.write_all(resp.as_bytes());
                                let _ = stream.flush();
                            });
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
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

    fn serve_route(target: &str) -> (&'static str, String) {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        match path {
            "/form" => ("200 OK", FORM_HTML.to_owned()),
            "/large" => {
                let count = query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix("count="))
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(100);
                ("200 OK", build_large_dom_html(count))
            }
            _ => ("404 Not Found", "<h1>404 Not Found</h1>".to_owned()),
        }
    }

    fn build_large_dom_html(count: usize) -> String {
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
                fs::read_to_string(path)
                    .expect("read token_file")
                    .trim()
                    .to_owned()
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
                    "clientInfo": { "name": "perf-baseline", "version": "0.1.0" }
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

        async fn call_tool_ok(&mut self, name: &str, arguments: Value) -> Value {
            let resp = self.call_tool_raw(name, arguments).await;
            assert!(
                resp.get("error").is_none(),
                "unexpected JSON-RPC error for {name}: {resp}"
            );
            let result = resp.get("result").expect("result present");
            assert_ne!(
                result.get("isError").and_then(Value::as_bool),
                Some(true),
                "unexpected tool error for {name}: {result}"
            );
            let text = result["content"][0]["text"]
                .as_str()
                .expect("tool content[0].text must be string");
            serde_json::from_str(text).expect("tool result text must be JSON")
        }
    }

    fn snapshot_ps() -> Vec<ProcessRss> {
        let out = Command::new("ps")
            .args(["-axo", "pid,ppid,rss,comm"])
            .output()
            .expect("run ps");
        let stdout = String::from_utf8_lossy(&out.stdout);
        parse_ps_rss_output(&stdout)
    }

    fn rss_for_pid(rows: &[ProcessRss], pid: u32) -> u64 {
        rows.iter().find(|r| r.pid == pid).map_or(0, |r| r.rss_kib)
    }

    fn release_app_binary() -> PathBuf {
        let exe = std::env::current_exe().expect("current_exe");
        // target/release/examples/perf_baseline -> target/release/app
        exe.parent()
            .and_then(|p| p.parent())
            .expect("release dir")
            .join("app")
    }

    async fn wait_for_manifest(path: &Path, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if path.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        panic!("timed out waiting for manifest at {}", path.display());
    }

    async fn measure_cold_start_and_idle_rss() {
        let app_bin = release_app_binary();
        if !app_bin.exists() {
            panic!(
                "release binary not found at {}; run `cargo build --release -p app` first",
                app_bin.display()
            );
        }

        let mut manifest_times = Vec::new();
        let mut mcp_ready_times = Vec::new();
        let mut host_idle_rss_kib = Vec::new();
        let mut webkit_idle_rss_kib = Vec::new();

        for i in 0..5 {
            let home_dir = tempdir().expect("temp home");
            let manifest_path = home_dir
                .path()
                .join("Library")
                .join("Application Support")
                .join("AgentBrowser")
                .join(DEFAULT_MANIFEST_FILENAME);

            let ps_before = snapshot_ps();
            let t0 = Instant::now();
            let mut child = Command::new(&app_bin)
                .env("HOME", home_dir.path())
                .spawn()
                .expect("spawn release app");
            let child_pid = child.id();

            wait_for_manifest(&manifest_path, Duration::from_secs(10)).await;
            let manifest_elapsed = t0.elapsed();

            let _client = McpClient::connect_from_manifest(&manifest_path).await;
            let mcp_ready_elapsed = t0.elapsed();

            tokio::time::sleep(Duration::from_millis(250)).await;
            let ps_after = snapshot_ps();
            let host_rss = rss_for_pid(&ps_after, child_pid);
            let wk = sum_new_webkit_rss_kib(&ps_before, &ps_after);

            let _ = child.kill();
            let _ = child.wait();
            tokio::time::sleep(Duration::from_millis(150)).await;

            println!(
                "cold_start[{i}]: manifest={:.2}ms mcp_ready={:.2}ms host_rss={}KiB webkit_rss={}KiB (wc={}, net={}, gpu={})",
                manifest_elapsed.as_secs_f64() * 1000.0,
                mcp_ready_elapsed.as_secs_f64() * 1000.0,
                host_rss,
                wk.total_kib(),
                wk.web_content_count,
                wk.networking_count,
                wk.gpu_count
            );

            manifest_times.push(manifest_elapsed);
            mcp_ready_times.push(mcp_ready_elapsed);
            host_idle_rss_kib.push(host_rss);
            webkit_idle_rss_kib.push(wk.total_kib());
        }

        print_stats("cold_start_manifest", &manifest_times);
        print_stats("cold_start_mcp_ready", &mcp_ready_times);
        println!("idle_host_rss_kib: {host_idle_rss_kib:?}");
        println!("idle_webkit_rss_kib: {webkit_idle_rss_kib:?}");
    }

    fn print_stats(label: &str, samples: &[Duration]) {
        if let Some(s) = LatencyStats::from_samples(samples) {
            println!(
                "{label} (n={}): min={:.2}ms median={:.2}ms p95={:.2}ms max={:.2}ms",
                s.count, s.min_ms, s.median_ms, s.p95_ms, s.max_ms
            );
        }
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
            .unwrap_or_else(|| panic!("element matching '{needle}' not found"))
    }

    async fn wait_dom_ready(mcp: &mut McpClient, tab_id: &str) {
        mcp.call_tool_ok(
            "page_wait",
            json!({ "tab_id": tab_id, "condition": "dom_ready", "timeout_ms": 5000 }),
        )
        .await;
    }

    async fn measure_snapshot_latency(
        mcp: &mut McpClient,
        tab_id: &str,
        url: &str,
        max_elements: usize,
        label: &str,
    ) {
        mcp.call_tool_ok("page_navigate", json!({ "tab_id": tab_id, "url": url }))
            .await;
        mcp.call_tool_ok(
            "page_wait",
            json!({ "tab_id": tab_id, "condition": "navigation_complete", "timeout_ms": 5000 }),
        )
        .await;

        // Warmup
        let warm = mcp
            .call_tool_ok(
                "page_snapshot",
                json!({ "tab_id": tab_id, "max_elements": max_elements }),
            )
            .await;
        let actual_count = warm["elements"].as_array().map_or(0, Vec::len);
        tokio::time::sleep(Duration::from_millis(70)).await;

        let mut samples = Vec::with_capacity(10);
        for _ in 0..10 {
            let t0 = Instant::now();
            let snap = mcp
                .call_tool_ok(
                    "page_snapshot",
                    json!({ "tab_id": tab_id, "max_elements": max_elements }),
                )
                .await;
            samples.push(t0.elapsed());
            assert_eq!(
                snap["elements"].as_array().map_or(0, Vec::len),
                actual_count
            );
            tokio::time::sleep(Duration::from_millis(70)).await;
        }
        print_stats(&format!("{label} (elements={actual_count})"), &samples);
    }

    pub fn run() -> ExitCode {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio rt");
        rt.block_on(measure_cold_start_and_idle_rss());

        let fixture_server = FixtureServer::start();
        let base_url = fixture_server.base_url.clone();
        let data_dir = tempdir().expect("create temp data dir");
        let app_config = AppConfig::new(data_dir.path());
        let manifest_path = data_dir.path().join(DEFAULT_MANIFEST_FILENAME);
        let shell_config = ShellConfig {
            title: "Agent Browser Perf".to_owned(),
            width: 1024.0,
            height: 768.0,
            ..ShellConfig::default()
        };

        let ps_before_shell = snapshot_ps();
        let shell_pid = std::process::id();

        let run_res = run_desktop_shell(shell_config, move |handle| async move {
            let runtime = AppRuntime::boot_with_browser(app_config, handle.browser().clone())
                .await
                .expect("boot AppRuntime");
            let _ = handle.set_mcp_status(runtime.mcp_status().clone()).await;

            wait_for_manifest(&manifest_path, Duration::from_secs(5)).await;
            let mut mcp = McpClient::connect_from_manifest(&manifest_path).await;

            // Per-tab RSS measurement
            let form_url = format!("{base_url}/form");
            tokio::time::sleep(Duration::from_millis(250)).await;
            let ps_0 = snapshot_ps();
            let wk_0 = sum_new_webkit_rss_kib(&ps_before_shell, &ps_0);
            println!(
                "tab_rss[0 extra]: host={}KiB webkit_total={}KiB (wc={}, wc_rss={}KiB)",
                rss_for_pid(&ps_0, shell_pid),
                wk_0.total_kib(),
                wk_0.web_content_count,
                wk_0.web_content_kib
            );

            let mut opened_tabs = Vec::new();
            for tab_idx in 1..=3 {
                let opened = mcp
                    .call_tool_ok("tabs_open", json!({ "url": form_url }))
                    .await;
                let tid = opened["tab_id"].as_str().unwrap().to_owned();
                wait_dom_ready(&mut mcp, &tid).await;
                tokio::time::sleep(Duration::from_millis(250)).await;
                let ps_t = snapshot_ps();
                let wk_t = sum_new_webkit_rss_kib(&ps_before_shell, &ps_t);
                println!(
                    "tab_rss[+{tab_idx} tabs]: host={}KiB webkit_total={}KiB (wc={}, wc_rss={}KiB)",
                    rss_for_pid(&ps_t, shell_pid),
                    wk_t.total_kib(),
                    wk_t.web_content_count,
                    wk_t.web_content_kib
                );
                opened_tabs.push(tid);
            }

            let work_tab = opened_tabs.pop().unwrap();
            for tid in opened_tabs {
                mcp.call_tool_ok("tabs_close", json!({ "tab_id": tid }))
                    .await;
            }

            // Snapshot latencies @ 100, 500, 2000 nodes
            measure_snapshot_latency(
                &mut mcp,
                &work_tab,
                &format!("{base_url}/large?count=100"),
                100,
                "snapshot_100",
            )
            .await;
            measure_snapshot_latency(
                &mut mcp,
                &work_tab,
                &format!("{base_url}/large?count=500"),
                500,
                "snapshot_500",
            )
            .await;
            measure_snapshot_latency(
                &mut mcp,
                &work_tab,
                &format!("{base_url}/large?count=2000"),
                2000,
                "snapshot_2000",
            )
            .await;

            // Click / Type / Screenshot latencies on /form
            mcp.call_tool_ok(
                "page_navigate",
                json!({ "tab_id": work_tab, "url": form_url }),
            )
            .await;
            mcp.call_tool_ok(
                "page_wait",
                json!({ "tab_id": work_tab, "condition": "navigation_complete", "timeout_ms": 5000 }),
            )
            .await;
            let snap_form = mcp
                .call_tool_ok("page_snapshot", json!({ "tab_id": work_tab }))
                .await;
            let rev = snap_form["document_revision"].as_u64().unwrap();
            let customer_id = find_element(&snap_form, "Customer Name")["element_id"]
                .as_str()
                .unwrap()
                .to_owned();
            let submit_id = find_element(&snap_form, "Submit Order")["element_id"]
                .as_str()
                .unwrap()
                .to_owned();

            // Warmup + measure page_type
            mcp.call_tool_ok(
                "page_type",
                json!({ "tab_id": work_tab, "element_id": customer_id, "text": "Warm", "expected_revision": rev }),
            )
            .await;
            let mut type_samples = Vec::with_capacity(10);
            for _ in 0..10 {
                let t0 = Instant::now();
                mcp.call_tool_ok(
                    "page_type",
                    json!({ "tab_id": work_tab, "element_id": customer_id, "text": "Alice", "expected_revision": rev }),
                )
                .await;
                type_samples.push(t0.elapsed());
            }
            print_stats("page_type", &type_samples);

            // Warmup + measure page_click
            mcp.call_tool_ok(
                "page_click",
                json!({ "tab_id": work_tab, "element_id": submit_id, "expected_revision": rev }),
            )
            .await;
            let mut click_samples = Vec::with_capacity(10);
            for _ in 0..10 {
                let t0 = Instant::now();
                mcp.call_tool_ok(
                    "page_click",
                    json!({ "tab_id": work_tab, "element_id": submit_id, "expected_revision": rev }),
                )
                .await;
                click_samples.push(t0.elapsed());
            }
            print_stats("page_click", &click_samples);

            // Warmup + measure page_screenshot
            let _ = mcp
                .call_tool_raw(
                    "page_screenshot",
                    json!({ "tab_id": work_tab, "format": "png" }),
                )
                .await;
            tokio::time::sleep(Duration::from_millis(70)).await;
            let mut shot_samples = Vec::with_capacity(10);
            let mut last_png_b64_len = 0usize;
            for _ in 0..10 {
                let t0 = Instant::now();
                let resp = mcp
                    .call_tool_raw(
                        "page_screenshot",
                        json!({ "tab_id": work_tab, "format": "png" }),
                    )
                    .await;
                shot_samples.push(t0.elapsed());
                last_png_b64_len = resp["result"]["content"][0]["data"]
                    .as_str()
                    .map_or(0, str::len);
                tokio::time::sleep(Duration::from_millis(70)).await;
            }
            print_stats(
                &format!("page_screenshot (b64_len={last_png_b64_len})"),
                &shot_samples,
            );

            let _ = runtime.shutdown().await;
            let _ = handle.shutdown().await;
        });

        match run_res {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("perf_baseline failed: {err}");
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latency_stats_computes_min_median_p95_max() {
        assert!(LatencyStats::from_samples(&[]).is_none());

        let samples: Vec<Duration> = (1..=20).map(Duration::from_millis).collect();
        let stats = LatencyStats::from_samples(&samples).expect("non-empty stats");
        assert_eq!(stats.count, 20);
        assert!((stats.min_ms - 1.0).abs() < 1e-6);
        assert!((stats.median_ms - 10.5).abs() < 1e-6);
        assert!((stats.p95_ms - 19.0).abs() < 1e-6);
        assert!((stats.max_ms - 20.0).abs() < 1e-6);
    }

    #[test]
    fn parse_ps_rss_output_extracts_pid_ppid_rss_and_comm() {
        let sample = "\
  PID  PPID    RSS COMM
 1479     1  34528 /System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.Networking.xpc/Contents/MacOS/com.apple.WebKit.Networking
 3582     1  90928 /System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.WebContent.xpc/Contents/MacOS/com.apple.WebKit.WebContent
99999  1000  42100 /Users/dev/target/release/app
";
        let rows = parse_ps_rss_output(sample);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].pid, 1479);
        assert_eq!(rows[0].ppid, 1);
        assert_eq!(rows[0].rss_kib, 34_528);
        assert!(rows[0].comm.contains("com.apple.WebKit.Networking"));
        assert_eq!(rows[2].pid, 99_999);
        assert_eq!(rows[2].rss_kib, 42_100);
    }

    #[test]
    fn sum_new_webkit_rss_kib_ignores_preexisting_processes() {
        let before = vec![ProcessRss {
            pid: 100,
            ppid: 1,
            rss_kib: 50_000,
            comm: "com.apple.WebKit.WebContent".to_owned(),
        }];
        let after = vec![
            ProcessRss {
                pid: 100,
                ppid: 1,
                rss_kib: 55_000,
                comm: "com.apple.WebKit.WebContent".to_owned(),
            },
            ProcessRss {
                pid: 201,
                ppid: 1,
                rss_kib: 30_000,
                comm: "com.apple.WebKit.WebContent".to_owned(),
            },
            ProcessRss {
                pid: 202,
                ppid: 1,
                rss_kib: 12_000,
                comm: "com.apple.WebKit.Networking".to_owned(),
            },
            ProcessRss {
                pid: 203,
                ppid: 1,
                rss_kib: 8_000,
                comm: "com.apple.WebKit.GPU".to_owned(),
            },
        ];

        let breakdown = sum_new_webkit_rss_kib(&before, &after);
        assert_eq!(
            breakdown,
            WebKitRssBreakdown {
                web_content_count: 1,
                web_content_kib: 30_000,
                networking_count: 1,
                networking_kib: 12_000,
                gpu_count: 1,
                gpu_kib: 8_000,
            }
        );
    }
}
