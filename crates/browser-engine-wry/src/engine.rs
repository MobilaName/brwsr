//! `Send + Clone` [`BrowserEngine`] handle communicating with the event-loop thread.

use std::time::Duration;

use browser_domain::{
    BrowserError, Capability, DialogResponse, DownloadId, DownloadInfo, EngineCapabilities, TabId,
    UploadApprover, UploadPolicy,
};
use browser_engine::{
    validate_window_size, BrowserEngine, EngineInfo, NavigationOutcome, ScreenshotData,
    ScreenshotOptions, SelectRequest, TabState, WindowSize,
};
use page_bridge::{
    ActionOutcome, BridgeRequest, BridgeResponse, DragRequest, PressKeyRequest, RawReadResult,
    RawSnapshot, ReadRequest, ScrollRequest, SnapshotRequest, TypeRequest, WaitRequest,
};
use tao::event_loop::EventLoopProxy;

use crate::protocol::{send_command, WryCommand, WryUserEvent};

/// Default timeout for synchronous [`BrowserEngine`] calls over the
/// event-loop command channel.
pub const DEFAULT_WRY_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// Maximum bounded scroll distance in pixels per `scroll` call.
pub const MAX_SCROLL_AMOUNT: u32 = 10_000;

/// Maximum bounded wait timeout in milliseconds per `wait` call.
pub const MAX_WAIT_TIMEOUT_MS: u32 = 30_000;

fn validate_bounded_u32(name: &str, value: u32, max: u32) -> Result<(), BrowserError> {
    if value == 0 {
        Err(BrowserError::InvalidArgument {
            message: format!("{name} must be at least 1, got 0"),
        })
    } else if value > max {
        Err(BrowserError::ResourceLimit {
            limit: format!("{name} must be at most {max}, got {value}"),
        })
    } else {
        Ok(())
    }
}

pub(crate) fn validate_scroll_request(request: &ScrollRequest) -> Result<(), BrowserError> {
    validate_bounded_u32("scroll amount", request.amount, MAX_SCROLL_AMOUNT)
}

pub(crate) fn validate_wait_request(request: &WaitRequest) -> Result<(), BrowserError> {
    request.validate()
}

/// Thread-safe handle to the `wry` backend running on the `tao` event loop.
///
/// [`WryEngine`] holds only an [`EventLoopProxy`] and never stores or touches
/// `WebView` or `Window` objects directly, making it safe to pass to Tokio
/// worker threads or [`browser_core::EngineActor`].
#[derive(Clone)]
pub struct WryEngine {
    proxy: EventLoopProxy<WryUserEvent>,
    capabilities: EngineCapabilities,
    timeout: Duration,
    upload_policy: UploadPolicy,
    upload_approver: Option<UploadApprover>,
}

impl WryEngine {
    pub(crate) fn new(
        proxy: EventLoopProxy<WryUserEvent>,
        timeout: Duration,
        upload_policy: UploadPolicy,
        upload_approver: Option<UploadApprover>,
    ) -> Self {
        Self {
            proxy,
            capabilities: Self::default_capabilities(),
            timeout,
            upload_policy,
            upload_approver,
        }
    }

    /// Capabilities declared by the `wry` adapter for the current target OS.
    pub fn default_capabilities() -> EngineCapabilities {
        crate::platform_descriptor(crate::current_platform()).capabilities
    }

    /// Requests the event loop to close all tabs and exit cleanly.
    pub fn shutdown(&self) -> Result<(), BrowserError> {
        send_command(&self.proxy, "shutdown", self.timeout, |reply| {
            WryCommand::Shutdown { reply }
        })
    }

    /// Posts an opaque shell payload to the event-loop-owned [`ShellHost`](crate::ShellHost).
    pub fn send_shell_message(&self, payload: String) -> Result<(), BrowserError> {
        self.proxy
            .send_event(WryUserEvent::ShellMessage(payload))
            .map_err(|_| BrowserError::EngineError {
                detail: "event loop closed before shell message".to_owned(),
            })
    }

    fn require(&self, capability: Capability) -> Result<(), BrowserError> {
        if self.capabilities.has(capability) {
            Ok(())
        } else {
            Err(BrowserError::UnsupportedCapability { capability })
        }
    }
}

impl BrowserEngine for WryEngine {
    fn capabilities(&self) -> EngineCapabilities {
        self.capabilities
    }

    fn engine_info(&self) -> EngineInfo {
        let descriptor = crate::platform_descriptor(crate::current_platform());
        EngineInfo {
            name: descriptor.engine_name.to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
        }
    }

    fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
        self.require(Capability::Tabs)?;
        let initial_url = initial_url.map(str::to_owned);
        send_command(&self.proxy, "create_tab", self.timeout, |reply| {
            WryCommand::CreateTab { initial_url, reply }
        })
    }

    fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
        self.require(Capability::Tabs)?;
        send_command(&self.proxy, "close_tab", self.timeout, |reply| {
            WryCommand::CloseTab { tab_id, reply }
        })
    }

    fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
        self.require(Capability::Tabs)?;
        send_command(&self.proxy, "focus_tab", self.timeout, |reply| {
            WryCommand::FocusTab { tab_id, reply }
        })
    }

    fn list_tabs(&self) -> Result<Vec<TabState>, BrowserError> {
        self.require(Capability::Tabs)?;
        send_command(&self.proxy, "list_tabs", self.timeout, |reply| {
            WryCommand::ListTabs { reply }
        })
    }

    fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<NavigationOutcome, BrowserError> {
        self.require(Capability::Navigation)?;
        let url = url.to_owned();
        send_command(&self.proxy, "navigate", self.timeout, |reply| {
            WryCommand::Navigate { tab_id, url, reply }
        })
    }

    fn reload(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.require(Capability::Navigation)?;
        send_command(&self.proxy, "reload", self.timeout, |reply| {
            WryCommand::Reload { tab_id, reply }
        })
    }

    fn go_back(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.require(Capability::Navigation)?;
        send_command(&self.proxy, "go_back", self.timeout, |reply| {
            WryCommand::GoBack { tab_id, reply }
        })
    }

    fn go_forward(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.require(Capability::Navigation)?;
        send_command(&self.proxy, "go_forward", self.timeout, |reply| {
            WryCommand::GoForward { tab_id, reply }
        })
    }

    fn tab_state(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
        self.require(Capability::State)?;
        send_command(&self.proxy, "tab_state", self.timeout, |reply| {
            WryCommand::TabState { tab_id, reply }
        })
    }

    fn eval_bridge(
        &mut self,
        tab_id: TabId,
        request: &BridgeRequest,
    ) -> Result<BridgeResponse, BrowserError> {
        self.require(Capability::BridgeScript)?;
        let request = request.clone();
        send_command(&self.proxy, "eval_bridge", self.timeout, |reply| {
            WryCommand::EvalBridge {
                tab_id,
                request,
                reply,
            }
        })
    }

    fn capture_snapshot(
        &mut self,
        tab_id: TabId,
        options: &SnapshotRequest,
    ) -> Result<RawSnapshot, BrowserError> {
        self.require(Capability::Snapshot)?;
        let options = options.clone();
        send_command(&self.proxy, "capture_snapshot", self.timeout, |reply| {
            WryCommand::CaptureSnapshot {
                tab_id,
                options,
                reply,
            }
        })
    }

    fn read_page(
        &mut self,
        tab_id: TabId,
        options: &ReadRequest,
    ) -> Result<RawReadResult, BrowserError> {
        self.require(Capability::Read)?;
        options.validate()?;
        let options = options.clone();
        send_command(&self.proxy, "read_page", self.timeout, |reply| {
            WryCommand::ReadPage {
                tab_id,
                options,
                reply,
            }
        })
    }

    fn click(&mut self, tab_id: TabId, element_id: &str) -> Result<ActionOutcome, BrowserError> {
        self.require(Capability::Input)?;
        tracing::debug!(operation = "click", %tab_id, %element_id, "dispatching wry interaction");
        let element_id = element_id.to_owned();
        send_command(&self.proxy, "click", self.timeout, |reply| {
            WryCommand::Click {
                tab_id,
                element_id,
                reply,
            }
        })
    }

    fn hover(&mut self, tab_id: TabId, element_id: &str) -> Result<ActionOutcome, BrowserError> {
        self.require(Capability::Input)?;
        tracing::debug!(operation = "hover", %tab_id, %element_id, "dispatching wry interaction");
        let element_id = element_id.to_owned();
        send_command(&self.proxy, "hover", self.timeout, |reply| {
            WryCommand::Hover {
                tab_id,
                element_id,
                reply,
            }
        })
    }

    fn drag(
        &mut self,
        tab_id: TabId,
        request: &DragRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.require(Capability::Input)?;
        request.validate()?;
        tracing::debug!(
            operation = "drag",
            %tab_id,
            source_element_id = %request.source_element_id,
            target_element_id = ?request.target_element_id,
            delta_x = ?request.delta_x,
            delta_y = ?request.delta_y,
            "dispatching wry interaction"
        );
        let request = request.clone();
        send_command(&self.proxy, "drag", self.timeout, |reply| {
            WryCommand::Drag {
                tab_id,
                request,
                reply,
            }
        })
    }

    fn type_text(
        &mut self,
        tab_id: TabId,
        request: &TypeRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.require(Capability::Input)?;
        // Never log `request.text` (security policy).
        tracing::debug!(
            operation = "type_text",
            %tab_id,
            element_id = %request.element_id,
            clear_first = request.clear_first,
            "dispatching wry interaction"
        );
        let request = request.clone();
        send_command(&self.proxy, "type_text", self.timeout, |reply| {
            WryCommand::TypeText {
                tab_id,
                request,
                reply,
            }
        })
    }

    fn press_key(
        &mut self,
        tab_id: TabId,
        request: &PressKeyRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.require(Capability::Input)?;
        // Never log `request.key` (security policy).
        tracing::debug!(
            operation = "press_key",
            %tab_id,
            has_element_id = request.element_id.is_some(),
            modifier_count = request.modifiers.len(),
            "dispatching wry interaction"
        );
        let request = request.clone();
        send_command(&self.proxy, "press_key", self.timeout, |reply| {
            WryCommand::PressKey {
                tab_id,
                request,
                reply,
            }
        })
    }

    fn scroll(
        &mut self,
        tab_id: TabId,
        request: &ScrollRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.require(Capability::Input)?;
        validate_scroll_request(request)?;
        tracing::debug!(
            operation = "scroll",
            %tab_id,
            direction = ?request.direction,
            amount = request.amount,
            "dispatching wry interaction"
        );
        let request = request.clone();
        send_command(&self.proxy, "scroll", self.timeout, |reply| {
            WryCommand::Scroll {
                tab_id,
                request,
                reply,
            }
        })
    }

    fn select(
        &mut self,
        tab_id: TabId,
        request: &SelectRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.require(Capability::Input)?;
        request.validate()?;
        // Never log `request.value` or `request.label` (security policy).
        tracing::debug!(
            operation = "select",
            %tab_id,
            element_id = %request.element_id,
            by_value = request.value.is_some(),
            by_label = request.label.is_some(),
            by_index = request.index.is_some(),
            "dispatching wry interaction"
        );
        let request = request.clone();
        send_command(&self.proxy, "select", self.timeout, |reply| {
            WryCommand::Select {
                tab_id,
                request,
                reply,
            }
        })
    }

    fn wait(
        &mut self,
        tab_id: TabId,
        request: &WaitRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.require(Capability::Input)?;
        validate_wait_request(request)?;
        tracing::debug!(
            operation = "wait",
            %tab_id,
            timeout_ms = request.timeout_ms,
            "dispatching wry wait"
        );
        let wait_timeout = self.timeout.max(
            Duration::from_millis(u64::from(request.timeout_ms))
                .saturating_add(Duration::from_secs(1)),
        );
        let request = request.clone();
        send_command(&self.proxy, "wait", wait_timeout, |reply| {
            WryCommand::Wait {
                tab_id,
                request,
                reply,
            }
        })
    }

    fn capture_screenshot(
        &mut self,
        tab_id: TabId,
        options: &ScreenshotOptions,
    ) -> Result<ScreenshotData, BrowserError> {
        self.require(Capability::Screenshot)?;
        options.validate()?;
        if options.element_id.is_some() || options.full_page || options.annotate {
            self.require(Capability::BridgeScript)?;
        }
        let options = options.clone();
        send_command(&self.proxy, "capture_screenshot", self.timeout, |reply| {
            WryCommand::CaptureScreenshot {
                tab_id,
                options,
                reply,
            }
        })
    }

    fn resize_window(&mut self, width: u32, height: u32) -> Result<WindowSize, BrowserError> {
        validate_window_size(width, height)?;
        send_command(&self.proxy, "resize_window", self.timeout, |reply| {
            WryCommand::ResizeWindow {
                width,
                height,
                reply,
            }
        })
    }

    fn respond_dialog(
        &mut self,
        tab_id: TabId,
        response: &DialogResponse,
    ) -> Result<(), BrowserError> {
        self.require(Capability::Dialogs)?;
        let response = response.clone();
        send_command(&self.proxy, "respond_dialog", self.timeout, |reply| {
            WryCommand::RespondDialog {
                tab_id,
                response,
                reply,
            }
        })
    }

    fn list_downloads(&self) -> Result<Vec<DownloadInfo>, BrowserError> {
        self.require(Capability::Downloads)?;
        send_command(&self.proxy, "list_downloads", self.timeout, |reply| {
            WryCommand::ListDownloads { reply }
        })
    }

    fn cancel_download(&mut self, download_id: DownloadId) -> Result<DownloadInfo, BrowserError> {
        self.require(Capability::Downloads)?;
        send_command(&self.proxy, "cancel_download", self.timeout, |reply| {
            WryCommand::CancelDownload { download_id, reply }
        })
    }

    fn upload_files(
        &mut self,
        tab_id: TabId,
        element_id: &str,
        paths: &[String],
    ) -> Result<ActionOutcome, BrowserError> {
        self.require(Capability::FileUpload)?;
        // Never log file paths or file contents (SECURITY.md §5).
        tracing::debug!(
            operation = "upload_file",
            %tab_id,
            %element_id,
            file_count = paths.len(),
            "dispatching wry file upload"
        );
        // Perform policy checks, optional human approval, file I/O, and base64 encoding
        // on the caller/EngineActor worker thread so the UI event-loop thread never blocks.
        let request = browser_engine::prepare_upload_request(
            element_id,
            paths,
            &self.upload_policy,
            self.upload_approver.as_ref(),
        )?;
        send_command(&self.proxy, "upload_file", self.timeout, |reply| {
            WryCommand::UploadFiles {
                tab_id,
                request,
                reply,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use page_bridge::{BridgeWaitCondition, ScrollDirection};

    #[test]
    fn validate_scroll_request_enforces_bounds() {
        assert!(matches!(
            validate_scroll_request(&ScrollRequest {
                direction: ScrollDirection::Down,
                amount: 0,
            }),
            Err(BrowserError::InvalidArgument { .. })
        ));
        assert!(validate_scroll_request(&ScrollRequest {
            direction: ScrollDirection::Down,
            amount: 1,
        })
        .is_ok());
        assert!(validate_scroll_request(&ScrollRequest {
            direction: ScrollDirection::Up,
            amount: MAX_SCROLL_AMOUNT,
        })
        .is_ok());
        assert!(matches!(
            validate_scroll_request(&ScrollRequest {
                direction: ScrollDirection::Down,
                amount: MAX_SCROLL_AMOUNT + 1,
            }),
            Err(BrowserError::ResourceLimit { .. })
        ));
    }

    #[test]
    fn validate_wait_request_enforces_bounds() {
        assert!(matches!(
            validate_wait_request(&WaitRequest {
                condition: BridgeWaitCondition::DomReady,
                timeout_ms: 0,
            }),
            Err(BrowserError::InvalidArgument { .. })
        ));
        assert!(validate_wait_request(&WaitRequest {
            condition: BridgeWaitCondition::DomReady,
            timeout_ms: 1,
        })
        .is_ok());
        assert!(validate_wait_request(&WaitRequest {
            condition: BridgeWaitCondition::NavigationComplete,
            timeout_ms: MAX_WAIT_TIMEOUT_MS,
        })
        .is_ok());
        assert!(matches!(
            validate_wait_request(&WaitRequest {
                condition: BridgeWaitCondition::DomReady,
                timeout_ms: MAX_WAIT_TIMEOUT_MS + 1,
            }),
            Err(BrowserError::ResourceLimit { .. })
        ));
    }

    fn assert_caps(caps: EngineCapabilities, present: &[Capability], absent: &[Capability]) {
        for &cap in present {
            assert!(caps.has(cap), "expected capability {cap}");
        }
        for &cap in absent {
            assert!(!caps.has(cap), "unexpected capability {cap}");
        }
    }

    #[test]
    fn platform_descriptors_reflect_verified_status_and_capabilities() {
        let mac = crate::platform_descriptor(crate::TargetPlatform::MacOs);
        assert_eq!(mac.engine_name, "wry-webkit");
        assert!(mac.verified);
        assert_caps(
            mac.capabilities,
            &[
                Capability::Tabs,
                Capability::Screenshot,
                Capability::Downloads,
                Capability::Dialogs,
                Capability::Read,
            ],
            &[],
        );

        let base = [
            Capability::Tabs,
            Capability::Navigation,
            Capability::Snapshot,
            Capability::Input,
        ];
        let mac_only = [
            Capability::Screenshot,
            Capability::Downloads,
            Capability::Dialogs,
            Capability::Read,
        ];

        for (target, expected_name) in [
            (crate::TargetPlatform::Linux, "wry-webkitgtk"),
            (crate::TargetPlatform::Windows, "wry-webview2"),
        ] {
            let desc = crate::platform_descriptor(target);
            assert_eq!(desc.engine_name, expected_name);
            assert!(!desc.verified);
            assert_caps(desc.capabilities, &base, &mac_only);
        }

        let other = crate::platform_descriptor(crate::TargetPlatform::Other);
        assert_eq!(other.engine_name, "wry-unsupported");
        assert!(!other.verified);
        assert_eq!(other.capabilities, EngineCapabilities::default());
    }

    #[test]
    fn default_capabilities_match_current_platform_descriptor() {
        let desc = crate::platform_descriptor(crate::current_platform());
        assert_eq!(WryEngine::default_capabilities(), desc.capabilities);
    }
}
