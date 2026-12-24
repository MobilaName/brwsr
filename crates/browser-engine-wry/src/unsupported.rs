//! Fallback platform module for non-macOS hosts (unverified).

use browser_domain::{BrowserError, Capability};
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
