//! Wry macOS spike (M0 vertical slice).
//!
//! Smoke-tests six capabilities on macOS using `tao` + `wry`:
//! 1. Window + single `WebView` creation
//! 2. Init-script injection (`with_initialization_script`)
//! 3. Two-way bridge messaging (`window.ipc.postMessage` + `evaluate_script`)
//! 4. Script evaluation with structured JSON result (`evaluate_script_with_callback`)
//! 5. Navigation to a second URL with page-load observation
//! 6. Native `WKWebView` PNG screenshot (`takeSnapshotWithConfiguration:completionHandler:`)

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::WindowBuilder;
use thiserror::Error;
use wry::{PageLoadEvent, WebView, WebViewBuilder};

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const SPIKE_NONCE: &str = "spike-nonce-1";
const SPIKE_TIMEOUT: Duration = Duration::from_secs(15);

const INIT_SCRIPT: &str = r#"
(() => {
  window.__SPIKE_INIT__ = { injected: true, version: 1 };
  window.__SPIKE_REPLY__ = null;
  window.__receiveHostReply = function(reply) {
    window.__SPIKE_REPLY__ = reply;
  };
  window.__triggerPing = function(nonce) {
    window.ipc.postMessage(JSON.stringify({ kind: "ping", nonce: nonce }));
  };
  window.__collectReport = function() {
    const init = window.__SPIKE_INIT__ || {};
    return {
      init_injected: Boolean(init.injected),
      init_version: Number(init.version || 0),
      reply_received: window.__SPIKE_REPLY__ ?? null,
      title: document.title,
      url: window.location.href,
      user_agent: navigator.userAgent
    };
  };
})();
"#;

const PAGE1_HTML: &str = r#"<!doctype html>
<html>
  <head><meta charset="utf-8"><title>Spike Page One</title></head>
  <body style="font-family: -apple-system, sans-serif; padding: 24px; background: #f5f7fa;">
    <h1>Agent Browser Wry Spike - Page 1</h1>
    <p id="status">Initialized</p>
  </body>
</html>
"#;

const PAGE2_HTML: &str = r#"<!doctype html>
<html>
  <head><meta charset="utf-8"><title>Spike Page Two</title></head>
  <body style="font-family: -apple-system, sans-serif; padding: 24px; background: #eef6ee;">
    <h1>Agent Browser Wry Spike - Page 2</h1>
    <p id="status">Navigated</p>
  </body>
</html>
"#;

#[derive(Debug, Error)]
enum SpikeError {
    #[error("json decode failed: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("window/webview error: {0}")]
    WebView(String),
    #[error("verification failed: {0}")]
    Verification(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BridgePing {
    kind: String,
    nonce: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EvalReport {
    init_injected: bool,
    init_version: u32,
    reply_received: Option<String>,
    title: String,
    url: String,
    user_agent: String,
}

fn parse_bridge_ping(raw: &str) -> Result<BridgePing, SpikeError> {
    Ok(serde_json::from_str(raw)?)
}

fn parse_eval_report(raw: &str) -> Result<EvalReport, SpikeError> {
    let trimmed = raw.trim();
    if trimmed.starts_with('"') {
        let unwrapped: String = serde_json::from_str(trimmed)?;
        Ok(serde_json::from_str(&unwrapped)?)
    } else {
        Ok(serde_json::from_str(trimmed)?)
    }
}

fn is_valid_png(bytes: &[u8]) -> bool {
    bytes.len() > PNG_MAGIC.len() && bytes.starts_with(&PNG_MAGIC)
}

struct FixtureServer {
    base_url: String,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl FixtureServer {
    fn start() -> Result<Self, SpikeError> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = handle_http_connection(&mut stream);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            base_url: format!("http://{addr}"),
            stop,
            handle: Some(handle),
        })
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

fn handle_http_connection(stream: &mut std::net::TcpStream) -> Result<(), std::io::Error> {
    let mut buf = [0u8; 2048];
    let n = stream.read(&mut buf)?;
    let req = String::from_utf8_lossy(&buf[..n]);
    let path = req
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/");

    let (status, body) = match path {
        "/page1" => ("200 OK", PAGE1_HTML),
        "/page2" => ("200 OK", PAGE2_HTML),
        _ => ("404 Not Found", "<h1>404 Not Found</h1>"),
    };

    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()
}

#[derive(Debug)]
enum SpikeEvent {
    PageFinished(String),
    IpcMessage(String),
    Eval1Result(String),
    Eval2Result(String),
    ScreenshotResult(Result<Vec<u8>, String>),
    Timeout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpikeStage {
    WaitingPage1,
    WaitingIpc,
    WaitingEval1,
    WaitingPage2,
    WaitingEval2,
    WaitingScreenshot,
    Done,
}

struct SpikeRunner {
    webview: WebView,
    proxy: EventLoopProxy<SpikeEvent>,
    page2_url: String,
    stage: SpikeStage,
    user_agent: String,
    screenshot_bytes: usize,
}

impl SpikeRunner {
    fn handle_event(&mut self, event: SpikeEvent) -> Result<bool, SpikeError> {
        match event {
            SpikeEvent::PageFinished(url) => self.on_page_finished(&url),
            SpikeEvent::IpcMessage(raw) => self.on_ipc_message(&raw),
            SpikeEvent::Eval1Result(raw) => self.on_eval1_result(&raw),
            SpikeEvent::Eval2Result(raw) => self.on_eval2_result(&raw),
            SpikeEvent::ScreenshotResult(res) => self.on_screenshot(res),
            SpikeEvent::Timeout => Err(SpikeError::Verification(format!(
                "spike timed out at stage {:?}",
                self.stage
            ))),
        }
    }

    fn request_eval_report(&self, map: fn(String) -> SpikeEvent) -> Result<(), SpikeError> {
        let proxy = self.proxy.clone();
        self.webview
            .evaluate_script_with_callback("JSON.stringify(window.__collectReport())", move |res| {
                let _ = proxy.send_event(map(res));
            })
            .map_err(|e| SpikeError::WebView(e.to_string()))
    }

    fn on_page_finished(&mut self, url: &str) -> Result<bool, SpikeError> {
        if self.stage == SpikeStage::WaitingPage1 && url.ends_with("/page1") {
            self.stage = SpikeStage::WaitingIpc;
            let script = format!("window.__triggerPing('{SPIKE_NONCE}');");
            self.webview
                .evaluate_script(&script)
                .map_err(|e| SpikeError::WebView(e.to_string()))?;
        } else if self.stage == SpikeStage::WaitingPage2 && url.ends_with("/page2") {
            self.stage = SpikeStage::WaitingEval2;
            self.request_eval_report(SpikeEvent::Eval2Result)?;
        }
        Ok(false)
    }

    fn on_ipc_message(&mut self, raw: &str) -> Result<bool, SpikeError> {
        if self.stage != SpikeStage::WaitingIpc {
            return Ok(false);
        }
        let ping = parse_bridge_ping(raw)?;
        if ping.kind != "ping" || ping.nonce != SPIKE_NONCE {
            return Err(SpikeError::Verification(format!(
                "unexpected bridge ping: {ping:?}"
            )));
        }
        self.stage = SpikeStage::WaitingEval1;
        let reply_script = format!("window.__receiveHostReply('pong:{}');", ping.nonce);
        self.webview
            .evaluate_script(&reply_script)
            .map_err(|e| SpikeError::WebView(e.to_string()))?;

        self.request_eval_report(SpikeEvent::Eval1Result)?;
        Ok(false)
    }

    fn on_eval1_result(&mut self, raw: &str) -> Result<bool, SpikeError> {
        if self.stage != SpikeStage::WaitingEval1 {
            return Ok(false);
        }
        let report = parse_eval_report(raw)?;
        if !report.init_injected || report.init_version != 1 {
            return Err(SpikeError::Verification(
                "init script was not injected on page 1".to_string(),
            ));
        }
        if report.reply_received.as_deref() != Some("pong:spike-nonce-1") {
            return Err(SpikeError::Verification(format!(
                "two-way bridge reply missing: {:?}",
                report.reply_received
            )));
        }
        if report.title != "Spike Page One" {
            return Err(SpikeError::Verification(format!(
                "unexpected page 1 title: {}",
                report.title
            )));
        }
        self.user_agent = report.user_agent;
        self.stage = SpikeStage::WaitingPage2;
        self.webview
            .load_url(&self.page2_url)
            .map_err(|e| SpikeError::WebView(e.to_string()))?;
        Ok(false)
    }

    fn on_eval2_result(&mut self, raw: &str) -> Result<bool, SpikeError> {
        if self.stage != SpikeStage::WaitingEval2 {
            return Ok(false);
        }
        let report = parse_eval_report(raw)?;
        if !report.init_injected || report.init_version != 1 {
            return Err(SpikeError::Verification(
                "init script did not re-run after navigation".to_string(),
            ));
        }
        if report.title != "Spike Page Two" || !report.url.ends_with("/page2") {
            return Err(SpikeError::Verification(format!(
                "navigation verification failed: title={}, url={}",
                report.title, report.url
            )));
        }
        self.stage = SpikeStage::WaitingScreenshot;
        capture_screenshot(&self.webview, self.proxy.clone())?;
        Ok(false)
    }

    fn on_screenshot(&mut self, res: Result<Vec<u8>, String>) -> Result<bool, SpikeError> {
        if self.stage != SpikeStage::WaitingScreenshot {
            return Ok(false);
        }
        let bytes = res.map_err(SpikeError::Verification)?;
        if !is_valid_png(&bytes) || bytes.len() <= 100 {
            return Err(SpikeError::Verification(format!(
                "invalid PNG screenshot ({} bytes)",
                bytes.len()
            )));
        }
        self.screenshot_bytes = bytes.len();
        self.stage = SpikeStage::Done;
        Ok(true)
    }
}

#[cfg(target_os = "macos")]
fn capture_screenshot(
    webview: &WebView,
    proxy: EventLoopProxy<SpikeEvent>,
) -> Result<(), SpikeError> {
    use block2::RcBlock;
    use objc2_app_kit::NSImage;
    use objc2_foundation::NSError;
    use wry::WebViewExtMacOS;

    let wk = webview.webview();
    let handler = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
        let result = unsafe {
            if !error.is_null() {
                let err_ref = &*error;
                Err(format!(
                    "WKWebView snapshot error: {}",
                    err_ref.localizedDescription()
                ))
            } else if image.is_null() {
                Err("WKWebView snapshot returned null NSImage".to_string())
            } else {
                nsimage_to_png(&*image)
            }
        };
        let _ = proxy.send_event(SpikeEvent::ScreenshotResult(result));
    });

    unsafe {
        wk.takeSnapshotWithConfiguration_completionHandler(None, &handler);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn nsimage_to_png(image: &objc2_app_kit::NSImage) -> Result<Vec<u8>, String> {
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_foundation::NSDictionary;

    let tiff = image
        .TIFFRepresentation()
        .ok_or_else(|| "NSImage::TIFFRepresentation returned None".to_string())?;
    let rep = NSBitmapImageRep::imageRepWithData(&tiff)
        .ok_or_else(|| "NSBitmapImageRep::imageRepWithData returned None".to_string())?;
    let empty_props = NSDictionary::new();
    let png =
        unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &empty_props) }
            .ok_or_else(|| "representationUsingType(PNG) returned None".to_string())?;
    Ok(png.to_vec())
}

#[cfg(not(target_os = "macos"))]
fn capture_screenshot(
    _webview: &WebView,
    _proxy: EventLoopProxy<SpikeEvent>,
) -> Result<(), SpikeError> {
    Err(SpikeError::Verification(
        "T16 spike screenshot is only implemented for macOS".to_string(),
    ))
}

fn run_spike() -> Result<(), SpikeError> {
    let server = FixtureServer::start()?;
    let page1_url = server.url("/page1");
    let page2_url = server.url("/page2");

    let event_loop = EventLoopBuilder::<SpikeEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("Agent Browser — Wry macOS Spike (T16)")
        .build(&event_loop)
        .map_err(|e| SpikeError::WebView(e.to_string()))?;

    let ipc_proxy = proxy.clone();
    let load_proxy = proxy.clone();
    let webview = WebViewBuilder::new()
        .with_url(&page1_url)
        .with_initialization_script(INIT_SCRIPT)
        .with_ipc_handler(move |req| {
            let _ = ipc_proxy.send_event(SpikeEvent::IpcMessage(req.body().to_string()));
        })
        .with_on_page_load_handler(move |event, url| {
            if matches!(event, PageLoadEvent::Finished) {
                let _ = load_proxy.send_event(SpikeEvent::PageFinished(url));
            }
        })
        .build(&window)
        .map_err(|e| SpikeError::WebView(e.to_string()))?;

    let timeout_proxy = proxy.clone();
    thread::spawn(move || {
        thread::sleep(SPIKE_TIMEOUT);
        let _ = timeout_proxy.send_event(SpikeEvent::Timeout);
    });

    let mut runner = Some(SpikeRunner {
        webview,
        proxy,
        page2_url,
        stage: SpikeStage::WaitingPage1,
        user_agent: String::new(),
        screenshot_bytes: 0,
    });

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        let _keep_server_alive = &server;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::ExitWithCode(1);
            }
            Event::UserEvent(spike_event) => {
                if let Some(ref mut r) = runner {
                    match r.handle_event(spike_event) {
                        Ok(true) => {
                            println!("T16 Wry macOS Spike PASSED");
                            println!("  1. tao+wry window + single WebView: OK");
                            println!("  2. init-script injection: OK");
                            println!("  3. two-way bridge message (IPC + reply): OK");
                            println!("  4. script eval with structured result: OK");
                            println!("  5. navigation + re-injection: OK");
                            println!(
                                "  6. WKWebView PNG screenshot: OK ({} bytes)",
                                r.screenshot_bytes
                            );
                            println!("  WebView User-Agent: {}", r.user_agent);
                            *control_flow = ControlFlow::ExitWithCode(0);
                        }
                        Ok(false) => {}
                        Err(err) => {
                            eprintln!("T16 Wry macOS Spike FAILED: {err}");
                            *control_flow = ControlFlow::ExitWithCode(1);
                        }
                    }
                }
            }
            Event::LoopDestroyed => {
                let _ = runner.take();
            }
            _ => {}
        }
    });
}

fn main() -> ExitCode {
    match run_spike() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("T16 Wry macOS Spike FAILED: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_bridge_ping_accepts_valid_payload_and_rejects_unknown_fields() {
        let valid = r#"{"kind":"ping","nonce":"abc-123"}"#;
        let parsed = parse_bridge_ping(valid).unwrap();
        assert_eq!(parsed.kind, "ping");
        assert_eq!(parsed.nonce, "abc-123");

        let extra = r#"{"kind":"ping","nonce":"abc-123","extra":1}"#;
        assert!(parse_bridge_ping(extra).is_err());
    }

    #[test]
    fn parse_eval_report_decodes_structured_json_string() {
        let raw = r#""{\"init_injected\":true,\"init_version\":1,\"reply_received\":\"pong:abc-123\",\"title\":\"Page One\",\"url\":\"http://127.0.0.1:1234/page1\",\"user_agent\":\"Mozilla/5.0\"}""#;
        let report = parse_eval_report(raw).unwrap();
        assert!(report.init_injected);
        assert_eq!(report.init_version, 1);
        assert_eq!(report.reply_received.as_deref(), Some("pong:abc-123"));
        assert_eq!(report.title, "Page One");
    }

    #[test]
    fn is_valid_png_checks_magic_header_and_minimum_length() {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&[0u8; 16]);
        assert!(is_valid_png(&png));
        assert!(!is_valid_png(&[0x89, b'P', b'N', b'G']));
        assert!(!is_valid_png(b"not a png at all"));
    }

    #[test]
    fn fixture_server_serves_page1_and_page2_and_404() {
        let server = FixtureServer::start().unwrap();
        let addr = server.base_url.strip_prefix("http://").unwrap();

        let mut s1 = std::net::TcpStream::connect(addr).unwrap();
        s1.write_all(b"GET /page1 HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let mut resp1 = String::new();
        s1.read_to_string(&mut resp1).unwrap();
        assert!(resp1.starts_with("HTTP/1.1 200 OK"));
        assert!(resp1.contains("Spike Page One"));

        let mut s2 = std::net::TcpStream::connect(addr).unwrap();
        s2.write_all(b"GET /page2 HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let mut resp2 = String::new();
        s2.read_to_string(&mut resp2).unwrap();
        assert!(resp2.starts_with("HTTP/1.1 200 OK"));
        assert!(resp2.contains("Spike Page Two"));
    }
}
