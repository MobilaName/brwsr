//! Bridge script invocation and response parsing on the event-loop thread.
//!
//! All `WebView` interactions here must run on the owning event-loop thread.
//! Bridge payloads are treated as untrusted input and never logged.

use browser_domain::{BrowserError, DocumentRevision, TabId};
use page_bridge::{
    ActionOutcome, BridgeErrorCode, BridgeMessage, BridgeOp, BridgePayload, BridgeRequest,
    BridgeResponse, BridgeResult, BridgeWaitCondition, RawReadResult, RawSnapshot, ReadRequest,
    ScreenshotMetrics, ScreenshotMetricsRequest, SnapshotRequest, WaitRequest,
    BRIDGE_PROTOCOL_VERSION,
};
use tao::event_loop::EventLoopProxy;
use wry::WebView;

use crate::protocol::{ReplyTx, WryUserEvent};

fn build_bridge_script(
    sync_revision: Option<DocumentRevision>,
    request: &BridgeRequest,
) -> Result<String, BrowserError> {
    let msg_json = BridgeMessage::request(request.clone())
        .to_json()
        .map_err(|err| BrowserError::EngineError {
            detail: format!("failed to serialize bridge request: {err}"),
        })?;
    let msg_literal =
        serde_json::to_string(&msg_json).map_err(|err| BrowserError::EngineError {
            detail: format!("failed to encode bridge request literal: {err}"),
        })?;
    let req_id_literal =
        serde_json::to_string(&request.request_id).map_err(|err| BrowserError::EngineError {
            detail: format!("failed to encode request_id literal: {err}"),
        })?;
    let rev = sync_revision.unwrap_or(request.revision).value();
    let sync_stmt = match sync_revision {
        Some(tab_rev) => {
            let r = tab_rev.value();
            format!("window.__agentBridge.init({{ revision: {r}, preserveRegistry: true }});")
        }
        None => String::new(),
    };

    Ok(format!(
        "(() => {{\
            if (!window.__agentBridge || typeof window.__agentBridge.handleRequest !== 'function') {{\
                return JSON.stringify({{\
                    version: {BRIDGE_PROTOCOL_VERSION},\
                    payload: {{\
                        kind: 'response',\
                        request_id: {req_id_literal},\
                        revision: {rev},\
                        result: {{ status: 'error', code: 'internal', message: 'page bridge not initialized' }}\
                    }}\
                }});\
            }}\
            {sync_stmt}\
            return window.__agentBridge.handleRequest({msg_literal});\
        }})()"
    ))
}

/// Builds the JS snippet that syncs the bridge revision (if needed) and
/// dispatches a [`BridgeRequest`] through `window.__agentBridge.handleRequest`.
pub(crate) fn build_eval_bridge_script(
    tab_revision: DocumentRevision,
    request: &BridgeRequest,
) -> Result<String, BrowserError> {
    build_bridge_script(Some(tab_revision), request)
}

/// Builds the JS snippet for an interaction or wait check without re-initializing
/// `window.__agentBridge`, preserving the element registry and enforcing revision
/// validation at execution time.
pub(crate) fn build_interaction_bridge_script(
    request: &BridgeRequest,
) -> Result<String, BrowserError> {
    build_bridge_script(None, request)
}

/// Parses a raw string returned by `evaluate_script_with_callback` into a
/// validated [`BridgeResponse`].
pub(crate) fn parse_bridge_eval_output(raw: &str) -> Result<BridgeResponse, BrowserError> {
    let trimmed = raw.trim();
    let unwrapped_storage: String;
    let json_str = if trimmed.starts_with('"') {
        unwrapped_storage =
            serde_json::from_str(trimmed).map_err(|err| BrowserError::EngineError {
                detail: format!("failed to unwrap bridge eval string: {err}"),
            })?;
        unwrapped_storage.as_str()
    } else {
        trimmed
    };

    let msg = BridgeMessage::from_json(json_str).map_err(|err| BrowserError::EngineError {
        detail: format!("invalid bridge response: {err}"),
    })?;

    match msg.payload {
        BridgePayload::Response(resp) => Ok(resp),
        _ => Err(BrowserError::EngineError {
            detail: "unexpected bridge payload kind in eval response".to_owned(),
        }),
    }
}

/// Converts a [`BridgeResponse`] from a snapshot request into a [`RawSnapshot`].
pub(crate) fn response_to_raw_snapshot(
    tab_id: TabId,
    response: BridgeResponse,
) -> Result<RawSnapshot, BrowserError> {
    match response.result {
        BridgeResult::Snapshot(raw) => Ok(raw),
        BridgeResult::Error(err) => Err(map_bridge_error(
            tab_id,
            "capture_snapshot",
            err.code,
            err.message,
        )),
        BridgeResult::Action(_) | BridgeResult::Read(_) | BridgeResult::ScreenshotMetrics(_) => {
            Err(BrowserError::EngineError {
                detail: "unexpected result for snapshot request".to_owned(),
            })
        }
    }
}

/// Converts a [`BridgeResponse`] from a read request into a [`RawReadResult`].
pub(crate) fn response_to_raw_read(
    tab_id: TabId,
    response: BridgeResponse,
) -> Result<RawReadResult, BrowserError> {
    match response.result {
        BridgeResult::Read(raw) => Ok(raw),
        BridgeResult::Error(err) => {
            Err(map_bridge_error(tab_id, "read_page", err.code, err.message))
        }
        BridgeResult::Snapshot(_)
        | BridgeResult::Action(_)
        | BridgeResult::ScreenshotMetrics(_) => Err(BrowserError::EngineError {
            detail: "unexpected result for read request".to_owned(),
        }),
    }
}

/// Converts a [`BridgeResponse`] from an interaction request into an [`ActionOutcome`].
pub(crate) fn response_to_action(
    tab_id: TabId,
    operation: &str,
    response: BridgeResponse,
) -> Result<ActionOutcome, BrowserError> {
    match response.result {
        BridgeResult::Action(outcome) => Ok(outcome),
        BridgeResult::Error(err) => Err(map_bridge_error(tab_id, operation, err.code, err.message)),
        BridgeResult::Snapshot(_) | BridgeResult::Read(_) | BridgeResult::ScreenshotMetrics(_) => {
            Err(BrowserError::EngineError {
                detail: "unexpected result for action request".to_owned(),
            })
        }
    }
}

fn map_bridge_error(
    tab_id: TabId,
    operation: &str,
    code: BridgeErrorCode,
    message: String,
) -> BrowserError {
    match code {
        BridgeErrorCode::StaleRevision => BrowserError::NavigationInProgress { tab_id },
        BridgeErrorCode::InvalidRequest
        | BridgeErrorCode::ElementNotFound
        | BridgeErrorCode::ElementNotInteractable => BrowserError::InvalidArgument { message },
        BridgeErrorCode::Timeout => BrowserError::Timeout {
            operation: operation.to_owned(),
            timeout_ms: 0,
        },
        _ => BrowserError::EngineError { detail: message },
    }
}

/// Synchronizes `window.__agentBridge`'s revision with `tab_revision` if needed.
pub(crate) fn sync_bridge_revision(
    webview: &WebView,
    tab_revision: DocumentRevision,
    preserve_registry: bool,
) {
    let rev = tab_revision.value();
    let preserve = if preserve_registry { "true" } else { "false" };
    let script = format!(
        "(() => {{ if (window.__agentBridge && window.__agentBridge.getRevision() !== {rev}) {{ window.__agentBridge.init({{ revision: {rev}, preserveRegistry: {preserve} }}); }} }})()"
    );
    let _ = webview.evaluate_script(&script);
}

fn eval_script_and_reply<T: Send + 'static>(
    webview: &WebView,
    script: Result<String, BrowserError>,
    reply: ReplyTx<T>,
    map: impl Fn(BridgeResponse) -> Result<T, BrowserError> + Send + 'static,
) {
    let script = match script {
        Ok(script) => script,
        Err(err) => {
            let _ = reply.send(Err(err));
            return;
        }
    };

    let cb_reply = reply.clone();
    if let Err(err) = webview.evaluate_script_with_callback(&script, move |raw| {
        let result = parse_bridge_eval_output(&raw).and_then(&map);
        let _ = cb_reply.send(result);
    }) {
        let _ = reply.send(Err(BrowserError::EngineError {
            detail: format!("webview evaluate_script failed: {err}"),
        }));
    }
}

/// Evaluates `request` in `webview` asynchronously and sends the [`BridgeResponse`]
/// on `reply`.
pub(crate) fn eval_bridge_async(
    webview: &WebView,
    tab_revision: DocumentRevision,
    request: &BridgeRequest,
    reply: ReplyTx<BridgeResponse>,
) {
    eval_script_and_reply(
        webview,
        build_eval_bridge_script(tab_revision, request),
        reply,
        Ok,
    );
}

/// Captures a [`RawSnapshot`] from `webview` asynchronously and sends it on `reply`.
pub(crate) fn capture_snapshot_async(
    webview: &WebView,
    tab_id: TabId,
    tab_revision: DocumentRevision,
    options: &SnapshotRequest,
    reply: ReplyTx<RawSnapshot>,
) {
    let scoped = options.root_element_id.is_some();
    let request = BridgeRequest {
        request_id: format!("snap-{}", tab_revision.value()),
        revision: tab_revision,
        op: BridgeOp::Snapshot(options.clone()),
    };
    let script = if scoped {
        build_interaction_bridge_script(&request)
    } else {
        build_eval_bridge_script(tab_revision, &request)
    };
    eval_script_and_reply(webview, script, reply, move |resp| {
        response_to_raw_snapshot(tab_id, resp)
    });
}

/// Extracts readable Markdown content from `webview` asynchronously and sends it on `reply`.
pub(crate) fn read_page_async(
    webview: &WebView,
    tab_id: TabId,
    tab_revision: DocumentRevision,
    options: &ReadRequest,
    reply: ReplyTx<RawReadResult>,
) {
    let scoped = options.root_element_id.is_some();
    let request = BridgeRequest {
        request_id: format!("read-{}", tab_revision.value()),
        revision: tab_revision,
        op: BridgeOp::Read(options.clone()),
    };
    let script = if scoped {
        build_interaction_bridge_script(&request)
    } else {
        build_eval_bridge_script(tab_revision, &request)
    };
    eval_script_and_reply(webview, script, reply, move |resp| {
        response_to_raw_read(tab_id, resp)
    });
}

/// Converts a [`BridgeResponse`] from a screenshot metrics request into [`ScreenshotMetrics`].
pub(crate) fn response_to_screenshot_metrics(
    tab_id: TabId,
    response: BridgeResponse,
) -> Result<ScreenshotMetrics, BrowserError> {
    match response.result {
        BridgeResult::ScreenshotMetrics(metrics) => Ok(metrics),
        BridgeResult::Error(err) => Err(map_bridge_error(
            tab_id,
            "capture_screenshot",
            err.code,
            err.message,
        )),
        BridgeResult::Snapshot(_) | BridgeResult::Read(_) | BridgeResult::Action(_) => {
            Err(BrowserError::EngineError {
                detail: "unexpected result for screenshot_metrics request".to_owned(),
            })
        }
    }
}

/// Queries viewport/scroll metrics and optional element bounding rect from `webview`.
pub(crate) fn screenshot_metrics_async(
    webview: &WebView,
    tab_id: TabId,
    tab_revision: DocumentRevision,
    element_id: Option<String>,
    annotate_element_ids: Vec<String>,
    on_done: impl FnOnce(Result<ScreenshotMetrics, BrowserError>) + Send + 'static,
) {
    let scoped = element_id.is_some() || !annotate_element_ids.is_empty();
    let request = BridgeRequest {
        request_id: format!("shot-metrics-{}", tab_revision.value()),
        revision: tab_revision,
        op: BridgeOp::ScreenshotMetrics(ScreenshotMetricsRequest {
            element_id,
            annotate_element_ids,
        }),
    };
    let script = if scoped {
        build_interaction_bridge_script(&request)
    } else {
        build_eval_bridge_script(tab_revision, &request)
    };
    let script = match script {
        Ok(s) => s,
        Err(err) => {
            on_done(Err(err));
            return;
        }
    };
    let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(on_done)));
    let slot_cb = std::sync::Arc::clone(&slot);
    if let Err(err) = webview.evaluate_script_with_callback(&script, move |raw| {
        let result = parse_bridge_eval_output(&raw)
            .and_then(|resp| response_to_screenshot_metrics(tab_id, resp));
        if let Ok(mut guard) = slot_cb.lock() {
            if let Some(cb) = guard.take() {
                cb(result);
            }
        }
    }) {
        if let Ok(mut guard) = slot.lock() {
            if let Some(cb) = guard.take() {
                cb(Err(BrowserError::EngineError {
                    detail: format!("webview evaluate_script failed: {err}"),
                }));
            }
        }
    }
}

/// Scrolls the window to finite coordinates `(x, y)` and returns the actual `window.scrollY`.
///
/// On macOS, the subsequent `takeSnapshotWithConfiguration` uses `afterScreenUpdates: YES`
/// by default so WebKit commits the scrolled frame before capturing.
pub(crate) fn scroll_to_async(
    webview: &WebView,
    x: f64,
    y: f64,
    on_done: impl FnOnce(Result<f64, BrowserError>) + Send + 'static,
) {
    if !x.is_finite() || !y.is_finite() {
        on_done(Err(BrowserError::InvalidArgument {
            message: "scroll coordinates must be finite".to_owned(),
        }));
        return;
    }
    let script = format!(
        "(() => {{ window.scrollTo({x}, {y}); return Number(window.scrollY || window.pageYOffset || 0) || 0; }})()"
    );
    let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(on_done)));
    let slot_cb = std::sync::Arc::clone(&slot);
    if let Err(err) = webview.evaluate_script_with_callback(&script, move |raw| {
        let actual_y = raw.trim().parse::<f64>().unwrap_or(y);
        if let Ok(mut guard) = slot_cb.lock() {
            if let Some(cb) = guard.take() {
                cb(Ok(actual_y));
            }
        }
    }) {
        if let Ok(mut guard) = slot.lock() {
            if let Some(cb) = guard.take() {
                cb(Err(BrowserError::EngineError {
                    detail: format!("webview scrollTo failed: {err}"),
                }));
            }
        }
    }
}

/// Executes an interaction (`click`, `type`, `scroll`) in `webview` without
/// re-initializing `window.__agentBridge`, enforcing revision validation at
/// execution time.
pub(crate) fn eval_interaction_async(
    webview: &WebView,
    tab_id: TabId,
    operation: &'static str,
    request: &BridgeRequest,
    reply: ReplyTx<ActionOutcome>,
) {
    eval_script_and_reply(
        webview,
        build_interaction_bridge_script(request),
        reply,
        move |resp| response_to_action(tab_id, operation, resp),
    );
}

struct WaitCallbackGuard {
    wait_id: u64,
    proxy: std::sync::Mutex<Option<EventLoopProxy<WryUserEvent>>>,
}

impl WaitCallbackGuard {
    fn new(wait_id: u64, proxy: EventLoopProxy<WryUserEvent>) -> Self {
        Self {
            wait_id,
            proxy: std::sync::Mutex::new(Some(proxy)),
        }
    }

    fn finish(&self, result: Result<bool, BrowserError>) {
        self.send_once(result);
    }

    fn send_once(&self, result: Result<bool, BrowserError>) {
        let proxy = self.proxy.lock().ok().and_then(|mut slot| slot.take());
        if let Some(proxy) = proxy {
            let _ = proxy.send_event(WryUserEvent::WaitCheckResult {
                wait_id: self.wait_id,
                result,
            });
        }
    }
}

impl Drop for WaitCallbackGuard {
    fn drop(&mut self) {
        self.send_once(Ok(false));
    }
}

/// Evaluates a single non-blocking wait condition check and posts
/// [`WryUserEvent::WaitCheckResult`] back to the event loop.
pub(crate) fn check_wait_condition_async(
    webview: &WebView,
    tab_id: TabId,
    tab_revision: DocumentRevision,
    wait_id: u64,
    request: &WaitRequest,
    proxy: EventLoopProxy<WryUserEvent>,
) {
    let bridge_req = BridgeRequest {
        request_id: format!("wait-{wait_id}"),
        revision: tab_revision,
        op: BridgeOp::Wait(request.clone()),
    };
    let sync_rev = match request.condition {
        BridgeWaitCondition::ElementVisible { .. } | BridgeWaitCondition::ElementEnabled { .. } => {
            None
        }
        BridgeWaitCondition::DomReady
        | BridgeWaitCondition::NavigationComplete
        | BridgeWaitCondition::TextPresent { .. }
        | BridgeWaitCondition::TextGone { .. }
        | BridgeWaitCondition::UrlMatches { .. }
        | BridgeWaitCondition::NetworkIdle { .. } => Some(tab_revision),
    };
    let script = match build_bridge_script(sync_rev, &bridge_req) {
        Ok(script) => script,
        Err(err) => {
            let _ = proxy.send_event(WryUserEvent::WaitCheckResult {
                wait_id,
                result: Err(err),
            });
            return;
        }
    };

    let guard = WaitCallbackGuard::new(wait_id, proxy.clone());
    if let Err(err) = webview.evaluate_script_with_callback(&script, move |raw| {
        let result = match parse_bridge_eval_output(&raw)
            .and_then(|resp| response_to_action(tab_id, "wait", resp))
        {
            Ok(outcome) => Ok(outcome.performed),
            Err(BrowserError::Timeout { .. }) => Ok(false),
            Err(err) => Err(err),
        };
        guard.finish(result);
    }) {
        let _ = proxy.send_event(WryUserEvent::WaitCheckResult {
            wait_id,
            result: Err(BrowserError::EngineError {
                detail: format!("webview evaluate_script failed: {err}"),
            }),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use browser_domain::{DeterministicRandom, TabId};
    use page_bridge::{ActionOutcome, BridgeProtocolError};

    fn test_tab_id() -> TabId {
        let mut rng = DeterministicRandom::new(42);
        TabId::generate(&mut rng)
    }

    #[test]
    fn parse_bridge_eval_output_handles_double_encoded_and_plain_json() {
        let resp = BridgeResponse {
            request_id: "r1".to_owned(),
            revision: DocumentRevision::FIRST,
            result: BridgeResult::Snapshot(RawSnapshot {
                url: "http://127.0.0.1:8080/page1".to_owned(),
                title: "Page 1".to_owned(),
                elements: Vec::new(),
                truncated: false,
                warnings: Vec::new(),
            }),
        };
        let plain = BridgeMessage::response(resp.clone()).to_json().unwrap();
        let double_encoded = serde_json::to_string(&plain).unwrap();

        assert_eq!(parse_bridge_eval_output(&plain).unwrap(), resp);
        assert_eq!(parse_bridge_eval_output(&double_encoded).unwrap(), resp);
    }

    #[test]
    fn parse_bridge_eval_output_rejects_non_response_payload() {
        let req = BridgeRequest {
            request_id: "r1".to_owned(),
            revision: DocumentRevision::FIRST,
            op: BridgeOp::Snapshot(SnapshotRequest {
                include_non_interactive: false,
                max_elements: 10,
                max_text_len: 100,
                max_depth: 8,
                root_element_id: None,
                viewport_only: false,
                focus: None,
            }),
        };
        let json = BridgeMessage::request(req).to_json().unwrap();
        assert!(matches!(
            parse_bridge_eval_output(&json),
            Err(BrowserError::EngineError { .. })
        ));
    }

    #[test]
    fn response_to_raw_snapshot_maps_stale_revision_and_rejects_action() {
        let tab_id = test_tab_id();
        let stale = BridgeResponse {
            request_id: "r1".to_owned(),
            revision: DocumentRevision::FIRST.next(),
            result: BridgeResult::Error(BridgeProtocolError {
                code: BridgeErrorCode::StaleRevision,
                message: "stale".to_owned(),
            }),
        };
        assert_eq!(
            response_to_raw_snapshot(tab_id, stale),
            Err(BrowserError::NavigationInProgress { tab_id })
        );

        let action = BridgeResponse {
            request_id: "r2".to_owned(),
            revision: DocumentRevision::FIRST,
            result: BridgeResult::Action(ActionOutcome {
                performed: true,
                navigation_observed: false,
                dom_changed: false,
                effect: None,
            }),
        };
        assert!(matches!(
            response_to_raw_snapshot(tab_id, action),
            Err(BrowserError::EngineError { .. })
        ));
    }

    #[test]
    fn response_to_action_maps_outcome_and_errors() {
        let tab_id = test_tab_id();
        let ok_resp = BridgeResponse {
            request_id: "a1".to_owned(),
            revision: DocumentRevision::FIRST,
            result: BridgeResult::Action(ActionOutcome {
                performed: true,
                navigation_observed: false,
                dom_changed: true,
                effect: None,
            }),
        };
        assert_eq!(
            response_to_action(tab_id, "click", ok_resp).unwrap(),
            ActionOutcome {
                performed: true,
                navigation_observed: false,
                dom_changed: true,
                effect: None,
            }
        );

        let stale = BridgeResponse {
            request_id: "a2".to_owned(),
            revision: DocumentRevision::FIRST,
            result: BridgeResult::Error(BridgeProtocolError {
                code: BridgeErrorCode::StaleRevision,
                message: "stale".to_owned(),
            }),
        };
        assert_eq!(
            response_to_action(tab_id, "click", stale),
            Err(BrowserError::NavigationInProgress { tab_id })
        );

        let timeout = BridgeResponse {
            request_id: "a3".to_owned(),
            revision: DocumentRevision::FIRST,
            result: BridgeResult::Error(BridgeProtocolError {
                code: BridgeErrorCode::Timeout,
                message: "timed out".to_owned(),
            }),
        };
        assert!(matches!(
            response_to_action(tab_id, "wait", timeout),
            Err(BrowserError::Timeout { ref operation, .. }) if operation == "wait"
        ));

        let snap = BridgeResponse {
            request_id: "a4".to_owned(),
            revision: DocumentRevision::FIRST,
            result: BridgeResult::Snapshot(RawSnapshot {
                url: "http://127.0.0.1/".to_owned(),
                title: "T".to_owned(),
                elements: Vec::new(),
                truncated: false,
                warnings: Vec::new(),
            }),
        };
        assert!(matches!(
            response_to_action(tab_id, "click", snap),
            Err(BrowserError::EngineError { .. })
        ));
    }

    #[test]
    fn interaction_script_validates_revision_without_reinitializing_bridge() {
        let req = BridgeRequest {
            request_id: "act-1".to_owned(),
            revision: DocumentRevision::FIRST.next(),
            op: BridgeOp::Click(page_bridge::ClickRequest {
                element_id: "b1".to_owned(),
            }),
        };
        let script = build_interaction_bridge_script(&req).unwrap();
        assert!(!script.contains(".init("));
        assert!(script.contains("handleRequest("));
    }
}
