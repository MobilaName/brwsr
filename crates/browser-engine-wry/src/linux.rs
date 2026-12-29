//! Linux (`WebKitGTK`) `tao` + `wry` platform integration.
//!
//! **UNVERIFIED:** This module contains Linux code paths compiled only under
//! `#[cfg(target_os = "linux")]`. It has **not** been compiled or verified on
//! a Linux (X11 or Wayland) host.
//!
//! All functions in this module must be called on the main/event-loop thread.

use std::path::PathBuf;

use browser_domain::{BrowserError, Capability, DialogResponse, DownloadId, DownloadPolicy, TabId};
use browser_engine::{ScreenshotData, ScreenshotOptions};
use tao::event_loop::{EventLoop, EventLoopBuilder, EventLoopProxy};
use webkit2gtk::{SettingsExt, WebViewExt};
use wry::{WebView, WebViewExtUnix};

use crate::protocol::{ReplyTx, WryUserEvent};

/// Installs platform-native shortcut handlers for the event loop.
///
/// Unverified on Linux (`WebKitGTK`); Linux shortcuts are handled via
/// `WindowEvent::KeyboardInput` and the chrome view.
pub(crate) fn install_shortcuts(_proxy: EventLoopProxy<WryUserEvent>, _visible: bool) {}

/// Configures Linux event-loop options.
///
/// Unverified on Linux (X11/Wayland); currently a no-op because window
/// visibility is passed to `WindowBuilder::with_visible`.
pub(crate) fn configure_event_loop(_event_loop: &mut EventLoop<WryUserEvent>, _visible: bool) {}

/// Returns a new [`EventLoop`] for Linux.
///
/// Unverified on Linux (X11/Wayland).
pub(crate) fn build_event_loop() -> EventLoop<WryUserEvent> {
    EventLoopBuilder::<WryUserEvent>::with_user_event().build()
}

/// Returns `None` on Linux (`WebKitGTK`), leaving the native default `User-Agent`.
pub(crate) fn default_user_agent() -> Option<&'static str> {
    None
}

/// Configures Linux `WebKitGTK` `WebView` settings after creation.
///
/// `WebKitGTK` disables WebRTC and `getUserMedia` by default; enabling both
/// `set_enable_webrtc(true)` and `set_enable_media_stream(true)` aligns it
/// with `WKWebView` and `WebView2`.
///
/// Unverified on Linux (X11/Wayland); not compiled or executed on macOS host.
pub(crate) fn configure_webview(webview: &WebView) {
    if let Some(settings) = webview.webview().settings() {
        settings.set_enable_webrtc(true);
        settings.set_enable_media_stream(true);
    }
}

/// Brings a child `WebView` to the front of its container (unverified stub on Linux).
pub(crate) fn bring_webview_to_front(_webview: &WebView) {}

/// Captures a screenshot from a Linux `WebKitGTK` `WebView`.
///
/// Unverified and not yet implemented for `WebKitGTK`; returns
/// [`BrowserError::UnsupportedCapability`] for [`Capability::Screenshot`].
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
