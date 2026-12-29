//! Fallback platform module for non-macOS hosts (unverified).

use std::path::PathBuf;

use browser_domain::{BrowserError, Capability, DialogResponse, DownloadId, DownloadPolicy, TabId};
use browser_engine::{ScreenshotData, ScreenshotOptions};
use tao::event_loop::{EventLoop, EventLoopBuilder, EventLoopProxy};
use wry::WebView;

use crate::protocol::{ReplyTx, WryUserEvent};

pub(crate) fn install_shortcuts(_proxy: EventLoopProxy<WryUserEvent>, _visible: bool) {}

pub(crate) fn configure_event_loop(_event_loop: &mut EventLoop<WryUserEvent>, _visible: bool) {}

pub(crate) fn build_event_loop() -> EventLoop<WryUserEvent> {
    EventLoopBuilder::<WryUserEvent>::with_user_event().build()
}

pub(crate) fn default_user_agent() -> Option<&'static str> {
    None
}

pub(crate) fn configure_webview(_webview: &WebView) {}

pub(crate) fn bring_webview_to_front(_webview: &WebView) {}

pub(crate) fn capture_screenshot_async(
    _webview: &WebView,
    _options: ScreenshotOptions,
    reply: ReplyTx<ScreenshotData>,
) {
    let _ = reply.send(Err(BrowserError::UnsupportedCapability {
        capability: Capability::Screenshot,
    }));
}

pub(crate) fn capture_rgba_async(
    _webview: &WebView,
    on_done: impl FnOnce(Result<(Vec<u8>, u32, u32), BrowserError>) + 'static,
) {
    on_done(Err(BrowserError::UnsupportedCapability {
        capability: Capability::Screenshot,
    }));
}

pub(crate) fn encode_rgba_screenshot(
    _rgba: &[u8],
    _width: u32,
    _height: u32,
    _options: &ScreenshotOptions,
    _truncated: bool,
    _warnings: Vec<String>,
) -> Result<ScreenshotData, BrowserError> {
    Err(BrowserError::UnsupportedCapability {
        capability: Capability::Screenshot,
    })
}

pub(crate) type DialogDelegateGuard = ();

pub(crate) fn install_dialog_delegate(
    _webview: &WebView,
    _tab_id: TabId,
    _proxy: EventLoopProxy<WryUserEvent>,
) -> Option<DialogDelegateGuard> {
    None
}

pub(crate) fn resolve_dialog(_dialog_id: u64, _response: &DialogResponse) {}

pub(crate) type DownloadDelegateGuard = ();

pub(crate) fn install_download_delegate(
    _webview: &WebView,
    _tab_id: TabId,
    _proxy: EventLoopProxy<WryUserEvent>,
    _download_dir: PathBuf,
    _download_policy: DownloadPolicy,
) -> Option<DownloadDelegateGuard> {
    None
}

pub(crate) fn cancel_native_download(_download_id: DownloadId) -> bool {
    false
}

pub(crate) fn active_download_bytes(_download_id: DownloadId) -> Option<u64> {
    None
}
