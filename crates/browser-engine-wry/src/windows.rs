//! Windows (`WebView2`) `tao` + `wry` platform integration.
//!
//! **UNVERIFIED:** This module contains Windows code paths compiled only under
//! `#[cfg(target_os = "windows")]`. It has **not** been compiled or verified on
//! a Windows host.
//!
//! All functions in this module must be called on the main/event-loop thread.

use std::path::PathBuf;

use browser_domain::{BrowserError, Capability, DialogResponse, DownloadId, DownloadPolicy, TabId};
use browser_engine::{ScreenshotData, ScreenshotOptions};
use tao::event_loop::{EventLoop, EventLoopBuilder, EventLoopProxy};
use windows::Win32::UI::WindowsAndMessaging::{
    SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
};
use wry::{WebView, WebViewExtWindows};

use crate::protocol::{ReplyTx, WryUserEvent};

/// Installs platform-native shortcut handlers for the event loop.
///
/// Unverified on Windows (`WebView2`); Windows shortcuts are handled via
/// `WindowEvent::KeyboardInput` and the chrome view.
pub(crate) fn install_shortcuts(_proxy: EventLoopProxy<WryUserEvent>, _visible: bool) {}

/// Configures Windows event-loop options.
///
/// Unverified on Windows (`WebView2`); currently a no-op because window
/// visibility is passed to `WindowBuilder::with_visible`.
pub(crate) fn configure_event_loop(_event_loop: &mut EventLoop<WryUserEvent>, _visible: bool) {}

/// Returns a new [`EventLoop`] for Windows.
///
/// Unverified on Windows (`WebView2`).
pub(crate) fn build_event_loop() -> EventLoop<WryUserEvent> {
    EventLoopBuilder::<WryUserEvent>::with_user_event().build()
}

/// Returns `None` on Windows (`WebView2`), as Chromium/Edge already includes a
/// standard browser `User-Agent`.
pub(crate) fn default_user_agent() -> Option<&'static str> {
    None
}

/// Configures Windows `WebView2` `WebView` settings after creation.
///
/// Unverified on Windows (`WebView2`); Chromium/`WebView2` enables WebRTC by
/// default, so this is currently a no-op.
pub(crate) fn configure_webview(_webview: &WebView) {}

/// Brings a child `WebView` to the front of its parent container using Win32
/// `SetWindowPos` with `HWND_TOP` (unverified on a Windows host).
///
/// Must be called on the main/event-loop thread.
pub(crate) fn bring_webview_to_front(webview: &WebView) {
    let hwnd = webview.hwnd();
    unsafe {
        if let Err(err) = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        ) {
            tracing::warn!("SetWindowPos(HWND_TOP) failed: {err}");
        }
    }
}

/// Captures a screenshot from a Windows `WebView2` `WebView`.
///
/// Unverified and not yet implemented for `WebView2`; returns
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
