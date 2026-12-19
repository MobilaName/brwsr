//! macOS `WKWebView` screenshot capture and native helpers.
//!
//! All functions in this module must be called on the main/event-loop thread.

use block2::RcBlock;
use browser_domain::BrowserError;
use browser_engine::{ScreenshotData, ScreenshotFormat, ScreenshotOptions};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
use objc2_foundation::{NSDictionary, NSError};
use tao::event_loop::EventLoopBuilder;
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use wry::{WebView, WebViewExtMacOS};

use crate::protocol::{ReplyTx, WryUserEvent};

/// Configures macOS event-loop activation policy when running headless/hidden.
pub(crate) fn configure_event_loop(
    event_loop: &mut tao::event_loop::EventLoop<WryUserEvent>,
    visible: bool,
) {
    if !visible {
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }
}

/// Returns a new [`EventLoopBuilder`] for macOS.
pub(crate) fn build_event_loop() -> tao::event_loop::EventLoop<WryUserEvent> {
    EventLoopBuilder::<WryUserEvent>::with_user_event().build()
}

/// Configures macOS `WKWebView` settings after creation.
///
/// `WKWebView` enables `RTCPeerConnection` and `RTCDataChannel` by default,
/// but `navigator.mediaDevices` is gated behind `WKPreferences`'s
/// `_setMediaDevicesEnabled:` / `setMediaDevicesEnabled:` selector on macOS.
/// Enable it when supported so `navigator.mediaDevices` is exposed in secure
/// contexts.
pub(crate) fn configure_webview(webview: &WebView) {
    let wk = webview.webview();
    unsafe {
        let config: *mut objc2::runtime::AnyObject = objc2::msg_send![&*wk, configuration];
        if config.is_null() {
            return;
        }
        let prefs: *mut objc2::runtime::AnyObject = objc2::msg_send![config, preferences];
        if prefs.is_null() {
            return;
        }
        let responds_private: bool =
            objc2::msg_send![prefs, respondsToSelector: objc2::sel!(_setMediaDevicesEnabled:)];
        if responds_private {
            let _: () = objc2::msg_send![prefs, _setMediaDevicesEnabled: true];
            return;
        }
        let responds_public: bool =
            objc2::msg_send![prefs, respondsToSelector: objc2::sel!(setMediaDevicesEnabled:)];
        if responds_public {
            let _: () = objc2::msg_send![prefs, setMediaDevicesEnabled: true];
        }
    }
}

/// Captures a bounded PNG or JPEG screenshot from a `WKWebView` asynchronously
/// and delivers the result on `reply`.
pub(crate) fn capture_screenshot_async(
    webview: &WebView,
    options: ScreenshotOptions,
    reply: ReplyTx<ScreenshotData>,
) {
    let wk = webview.webview();
    let handler = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
        let result = unsafe {
            if !error.is_null() {
                let err_ref = &*error;
                Err(BrowserError::EngineError {
                    detail: format!(
                        "wkwebview snapshot failed: {}",
                        err_ref.localizedDescription()
                    ),
                })
            } else if image.is_null() {
                Err(BrowserError::EngineError {
                    detail: "wkwebview snapshot returned null image".to_owned(),
                })
            } else {
                encode_nsimage(&*image, options)
            }
        };
        let _ = reply.send(result);
    });

    unsafe {
        wk.takeSnapshotWithConfiguration_completionHandler(None, &handler);
    }
}

fn encode_nsimage(
    image: &NSImage,
    options: ScreenshotOptions,
) -> Result<ScreenshotData, BrowserError> {
    let tiff = image
        .TIFFRepresentation()
        .ok_or_else(|| BrowserError::EngineError {
            detail: "nsimage tiff representation returned none".to_owned(),
        })?;
    let rep =
        NSBitmapImageRep::imageRepWithData(&tiff).ok_or_else(|| BrowserError::EngineError {
            detail: "nsbitmapimagerep decode returned none".to_owned(),
        })?;

    let width = u32::try_from(rep.pixelsWide()).map_err(|_| BrowserError::EngineError {
        detail: "invalid screenshot width".to_owned(),
    })?;
    let height = u32::try_from(rep.pixelsHigh()).map_err(|_| BrowserError::EngineError {
        detail: "invalid screenshot height".to_owned(),
    })?;

    if width > options.limits.max_dimension || height > options.limits.max_dimension {
        return Err(BrowserError::ResourceLimit {
            limit: format!(
                "screenshot dimensions {}x{} exceed max_dimension {}",
                width, height, options.limits.max_dimension
            ),
        });
    }

    let file_type = match options.format {
        ScreenshotFormat::Png => NSBitmapImageFileType::PNG,
        ScreenshotFormat::Jpeg => NSBitmapImageFileType::JPEG,
    };
    let empty_props = NSDictionary::new();
    let encoded = unsafe { rep.representationUsingType_properties(file_type, &empty_props) }
        .ok_or_else(|| BrowserError::EngineError {
            detail: "nsbitmapimagerep encoding returned none".to_owned(),
        })?;
    let bytes = encoded.to_vec();

    if bytes.len() > options.limits.max_bytes {
        return Err(BrowserError::ResourceLimit {
            limit: format!(
                "screenshot size {} exceeds max_bytes {}",
                bytes.len(),
                options.limits.max_bytes
            ),
        });
    }

    Ok(ScreenshotData {
        format: options.format,
        bytes,
        width,
        height,
    })
}
