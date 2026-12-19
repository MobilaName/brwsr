//! Linux (`WebKitGTK`) `tao` + `wry` platform integration.
//!
//! **UNVERIFIED:** This module contains Linux code paths compiled only under
//! `#[cfg(target_os = "linux")]`. It has **not** been compiled or verified on
//! a Linux (X11 or Wayland) host.
//!
//! All functions in this module must be called on the main/event-loop thread.

use browser_domain::{BrowserError, Capability};
use browser_engine::{ScreenshotData, ScreenshotOptions};
use tao::event_loop::{EventLoop, EventLoopBuilder};
use wry::WebView;

use crate::protocol::{ReplyTx, WryUserEvent};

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
