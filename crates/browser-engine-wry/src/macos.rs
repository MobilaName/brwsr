//! macOS `WKWebView` screenshot capture and native helpers.
//!
//! All functions in this module must be called on the main/event-loop thread.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::{null_mut, NonNull};
use std::sync::atomic::{AtomicU64, Ordering};

use block2::{DynBlock, RcBlock};
use browser_domain::{BrowserError, DialogAction, DialogInfo, DialogKind, DialogResponse, TabId};
use browser_engine::{ScreenshotData, ScreenshotFormat, ScreenshotOptions};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject, Sel};
use objc2::{
    define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{
    NSApplication, NSBitmapImageFileType, NSBitmapImageRep, NSEvent, NSEventMask,
    NSEventModifierFlags, NSImage, NSMenu, NSMenuItem,
};
use objc2_foundation::{NSDictionary, NSError, NSObject, NSObjectProtocol, NSString};
use objc2_web_kit::{WKFrameInfo, WKUIDelegate, WKWebView};
use tao::event_loop::{EventLoopBuilder, EventLoopProxy};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use wry::{WebView, WebViewExtMacOS};

use crate::protocol::{ReplyTx, WryUserEvent};
use crate::shortcuts::{map_macos_key_event, MacModifiers, ShellShortcut};

pub(crate) use crate::macos_downloads::{
    active_download_bytes, cancel_native_download, install_download_delegate, DownloadDelegateGuard,
};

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

/// Default `User-Agent` for macOS `WKWebView` tabs.
///
/// `WKWebView` omits `Version/... Safari/...` from its default `User-Agent`,
/// causing sites such as Google Meet to reject it as an unsupported browser.
pub(crate) fn default_user_agent() -> Option<&'static str> {
    Some(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.3 Safari/605.1.15",
    )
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

/// Brings a child `WKWebView` to the front of its superview's subviews.
///
/// Must be called on the main/event-loop thread.
pub(crate) fn bring_webview_to_front(webview: &WebView) {
    let wk = webview.webview();
    unsafe {
        let superview: *mut AnyObject = msg_send![&*wk, superview];
        if !superview.is_null() {
            let _: () = msg_send![&*wk, removeFromSuperviewWithoutNeedingDisplay];
            let _: () = msg_send![superview, addSubview: &*wk];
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
                encode_nsimage(&*image, &options)
            }
        };
        let _ = reply.send(result);
    });

    unsafe {
        wk.takeSnapshotWithConfiguration_completionHandler(None, &handler);
    }
}

/// Captures raw RGBA8888 pixels `(rgba, width, height)` from a `WKWebView`
/// asynchronously and invokes `on_done` on the main thread.
pub(crate) fn capture_rgba_async(
    webview: &WebView,
    on_done: impl FnOnce(Result<(Vec<u8>, u32, u32), BrowserError>) + 'static,
) {
    let wk = webview.webview();
    let slot = std::cell::Cell::new(Some(on_done));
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
                extract_rgba_from_nsimage(&*image)
            }
        };
        if let Some(cb) = slot.take() {
            cb(result);
        }
    });

    unsafe {
        wk.takeSnapshotWithConfiguration_completionHandler(None, &handler);
    }
}

fn nsimage_to_bitmap_rep(
    image: &NSImage,
) -> Result<(Retained<NSBitmapImageRep>, u32, u32), BrowserError> {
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
    Ok((rep, width, height))
}

fn extract_rgba_from_nsimage(image: &NSImage) -> Result<(Vec<u8>, u32, u32), BrowserError> {
    let (rep, width, height) = nsimage_to_bitmap_rep(image)?;
    if rep.isPlanar() || rep.bitsPerSample() != 8 {
        return Err(BrowserError::EngineError {
            detail: "unsupported nsbitmapimagerep pixel layout".to_owned(),
        });
    }
    let samples = rep.samplesPerPixel();
    if samples != 3 && samples != 4 {
        return Err(BrowserError::EngineError {
            detail: format!("unsupported samplesPerPixel: {samples}"),
        });
    }
    let stride = usize::try_from(rep.bytesPerRow()).map_err(|_| BrowserError::EngineError {
        detail: "invalid bitmap bytesPerRow".to_owned(),
    })?;
    let ptr = rep.bitmapData();
    if ptr.is_null() {
        return Err(BrowserError::EngineError {
            detail: "nsbitmapimagerep bitmapData returned null".to_owned(),
        });
    }
    let h = height as usize;
    let w = width as usize;
    let raw = unsafe { std::slice::from_raw_parts(ptr, stride * h) };
    let mut rgba = vec![0u8; w * h * 4];
    if samples == 4 {
        let row_bytes = w * 4;
        for y in 0..h {
            rgba[y * row_bytes..(y + 1) * row_bytes]
                .copy_from_slice(&raw[y * stride..y * stride + row_bytes]);
        }
    } else {
        for y in 0..h {
            for x in 0..w {
                let s = y * stride + x * 3;
                let d = (y * w + x) * 4;
                rgba[d] = raw[s];
                rgba[d + 1] = raw[s + 1];
                rgba[d + 2] = raw[s + 2];
                rgba[d + 3] = 255;
            }
        }
    }
    Ok((rgba, width, height))
}

fn encode_bitmap_rep(
    rep: &NSBitmapImageRep,
    width: u32,
    height: u32,
    options: &ScreenshotOptions,
    truncated: bool,
    warnings: Vec<String>,
) -> Result<ScreenshotData, BrowserError> {
    if width > options.limits.max_dimension || height > options.limits.max_dimension {
        return Err(BrowserError::ResourceLimit {
            limit: format!(
                "screenshot dimensions {}x{} exceed max_dimension {}",
                width, height, options.limits.max_dimension
            ),
        });
    }
    if u64::from(width) * u64::from(height) > options.limits.max_pixels {
        return Err(BrowserError::ResourceLimit {
            limit: format!(
                "screenshot pixel count {}x{} exceeds max_pixels {}",
                width, height, options.limits.max_pixels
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
        truncated,
        warnings,
        document_revision: options.expected_revision,
        annotations: Vec::new(),
    })
}

fn encode_nsimage(
    image: &NSImage,
    options: &ScreenshotOptions,
) -> Result<ScreenshotData, BrowserError> {
    let (rep, width, height) = nsimage_to_bitmap_rep(image)?;
    encode_bitmap_rep(&rep, width, height, options, false, Vec::new())
}

/// Encodes a tightly packed RGBA8888 buffer into a bounded PNG or JPEG [`ScreenshotData`].
pub(crate) fn encode_rgba_screenshot(
    rgba: &[u8],
    width: u32,
    height: u32,
    options: &ScreenshotOptions,
    truncated: bool,
    warnings: Vec<String>,
) -> Result<ScreenshotData, BrowserError> {
    let expected = (width as usize) * (height as usize) * 4;
    if rgba.len() != expected {
        return Err(BrowserError::EngineError {
            detail: "rgba buffer length mismatch during encode".to_owned(),
        });
    }
    let color_space = NSString::from_str("NSDeviceRGBColorSpace");
    let mut plane_ptr = rgba.as_ptr().cast_mut();
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            &mut plane_ptr,
            width as isize,
            height as isize,
            8,
            4,
            true,
            false,
            &color_space,
            (width * 4) as isize,
            32,
        )
    }
    .ok_or_else(|| BrowserError::EngineError {
        detail: "failed to allocate nsbitmapimagerep from rgba".to_owned(),
    })?;
    encode_bitmap_rep(&rep, width, height, options, truncated, warnings)
}

struct MenuTargetIvars {
    proxy: EventLoopProxy<WryUserEvent>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = MenuTargetIvars]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(handleShortcut:))]
        fn handle_shortcut(&self, sender: &NSMenuItem) {
            if let Some(shortcut) = shortcut_from_tag(sender.tag()) {
                let _ = self.ivars().proxy.send_event(WryUserEvent::Shortcut(shortcut));
            }
        }
    }
);

impl MenuTarget {
    fn new(mtm: MainThreadMarker, proxy: EventLoopProxy<WryUserEvent>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(MenuTargetIvars { proxy });
        unsafe { msg_send![super(this), init] }
    }
}

/// Keeps the macOS menu target and `NSEvent` key-down monitor alive until the
/// event loop exits.
pub(crate) struct ShortcutGuard {
    _target: Retained<MenuTarget>,
    monitor: Option<Retained<AnyObject>>,
}

impl Drop for ShortcutGuard {
    fn drop(&mut self) {
        if let Some(monitor) = self.monitor.take() {
            unsafe {
                NSEvent::removeMonitor(&monitor);
            }
        }
    }
}

const TAG_NEW_TAB: isize = 1;
const TAG_CLOSE_TAB: isize = 2;
const TAG_FOCUS_ADDRESS_BAR: isize = 3;
const TAG_RELOAD: isize = 4;
const TAG_GO_BACK: isize = 5;
const TAG_GO_FORWARD: isize = 6;
const TAG_NEXT_TAB: isize = 7;
const TAG_PREVIOUS_TAB: isize = 8;

fn shortcut_from_tag(tag: isize) -> Option<ShellShortcut> {
    match tag {
        TAG_NEW_TAB => Some(ShellShortcut::NewTab),
        TAG_CLOSE_TAB => Some(ShellShortcut::CloseTab),
        TAG_FOCUS_ADDRESS_BAR => Some(ShellShortcut::FocusAddressBar),
        TAG_RELOAD => Some(ShellShortcut::Reload),
        TAG_GO_BACK => Some(ShellShortcut::GoBack),
        TAG_GO_FORWARD => Some(ShellShortcut::GoForward),
        TAG_NEXT_TAB => Some(ShellShortcut::NextTab),
        TAG_PREVIOUS_TAB => Some(ShellShortcut::PreviousTab),
        _ => None,
    }
}

/// Installs the macOS main menu bar (for standard Edit/App/Window/Browser key
/// equivalents) and a local `NSEvent` key-down monitor for tab-switching and
/// numeric tab shortcuts.
pub(crate) fn install_shortcuts(
    proxy: EventLoopProxy<WryUserEvent>,
    visible: bool,
) -> Option<ShortcutGuard> {
    if !visible {
        return None;
    }
    let mtm = MainThreadMarker::new()?;
    let app = NSApplication::sharedApplication(mtm);
    let target = MenuTarget::new(mtm, proxy.clone());

    let main_menu = build_main_menu(mtm, &target);
    app.setMainMenu(Some(&main_menu));

    let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { event.as_ref() };
        let flags = ev.modifierFlags();
        let mods = MacModifiers {
            command: flags.contains(NSEventModifierFlags::Command),
            shift: flags.contains(NSEventModifierFlags::Shift),
            option: flags.contains(NSEventModifierFlags::Option),
            control: flags.contains(NSEventModifierFlags::Control),
        };
        let chars = ev
            .charactersIgnoringModifiers()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let key_code = ev.keyCode();

        if let Some(shortcut) = map_macos_key_event(&chars, key_code, mods) {
            let _ = proxy.send_event(WryUserEvent::Shortcut(shortcut));
            return std::ptr::null_mut();
        }
        event.as_ptr()
    });

    let monitor = unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler)
    };

    Some(ShortcutGuard {
        _target: target,
        monitor,
    })
}

fn build_main_menu(mtm: MainThreadMarker, target: &MenuTarget) -> Retained<NSMenu> {
    let main_menu = NSMenu::new(mtm);

    // App menu
    let app_menu = NSMenu::new(mtm);
    add_responder_item(
        mtm,
        &app_menu,
        "Hide Brwsr",
        sel!(hide:),
        "h",
        NSEventModifierFlags::Command,
    );
    add_responder_item(
        mtm,
        &app_menu,
        "Hide Others",
        sel!(hideOtherApplications:),
        "h",
        NSEventModifierFlags::Command | NSEventModifierFlags::Option,
    );
    add_responder_item(
        mtm,
        &app_menu,
        "Show All",
        sel!(unhideAllApplications:),
        "",
        NSEventModifierFlags::empty(),
    );
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_responder_item(
        mtm,
        &app_menu,
        "Quit Brwsr",
        sel!(terminate:),
        "q",
        NSEventModifierFlags::Command,
    );
    add_submenu(mtm, &main_menu, "Brwsr", &app_menu);

    // File menu
    let file_menu = NSMenu::new(mtm);
    add_shortcut_item(
        mtm,
        &file_menu,
        target,
        "New Tab",
        "t",
        NSEventModifierFlags::Command,
        TAG_NEW_TAB,
    );
    add_shortcut_item(
        mtm,
        &file_menu,
        target,
        "Open Location...",
        "l",
        NSEventModifierFlags::Command,
        TAG_FOCUS_ADDRESS_BAR,
    );
    file_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_shortcut_item(
        mtm,
        &file_menu,
        target,
        "Close Tab",
        "w",
        NSEventModifierFlags::Command,
        TAG_CLOSE_TAB,
    );
    add_submenu(mtm, &main_menu, "File", &file_menu);

    // Edit menu (routes to active WKWebView / address bar first responder)
    let edit_menu = NSMenu::new(mtm);
    add_responder_item(
        mtm,
        &edit_menu,
        "Undo",
        sel!(undo:),
        "z",
        NSEventModifierFlags::Command,
    );
    add_responder_item(
        mtm,
        &edit_menu,
        "Redo",
        sel!(redo:),
        "z",
        NSEventModifierFlags::Command | NSEventModifierFlags::Shift,
    );
    edit_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_responder_item(
        mtm,
        &edit_menu,
        "Cut",
        sel!(cut:),
        "x",
        NSEventModifierFlags::Command,
    );
    add_responder_item(
        mtm,
        &edit_menu,
        "Copy",
        sel!(copy:),
        "c",
        NSEventModifierFlags::Command,
    );
    add_responder_item(
        mtm,
        &edit_menu,
        "Paste",
        sel!(paste:),
        "v",
        NSEventModifierFlags::Command,
    );
    add_responder_item(
        mtm,
        &edit_menu,
        "Select All",
        sel!(selectAll:),
        "a",
        NSEventModifierFlags::Command,
    );
    add_submenu(mtm, &main_menu, "Edit", &edit_menu);

    // View menu
    let view_menu = NSMenu::new(mtm);
    add_shortcut_item(
        mtm,
        &view_menu,
        target,
        "Reload This Page",
        "r",
        NSEventModifierFlags::Command,
        TAG_RELOAD,
    );
    add_submenu(mtm, &main_menu, "View", &view_menu);

    // History menu
    let history_menu = NSMenu::new(mtm);
    add_shortcut_item(
        mtm,
        &history_menu,
        target,
        "Back",
        "[",
        NSEventModifierFlags::Command,
        TAG_GO_BACK,
    );
    add_shortcut_item(
        mtm,
        &history_menu,
        target,
        "Forward",
        "]",
        NSEventModifierFlags::Command,
        TAG_GO_FORWARD,
    );
    add_submenu(mtm, &main_menu, "History", &history_menu);

    // Window menu
    let window_menu = NSMenu::new(mtm);
    add_responder_item(
        mtm,
        &window_menu,
        "Minimize",
        sel!(performMiniaturize:),
        "m",
        NSEventModifierFlags::Command,
    );
    add_responder_item(
        mtm,
        &window_menu,
        "Zoom",
        sel!(performZoom:),
        "",
        NSEventModifierFlags::empty(),
    );
    window_menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_shortcut_item(
        mtm,
        &window_menu,
        target,
        "Show Next Tab",
        "",
        NSEventModifierFlags::empty(),
        TAG_NEXT_TAB,
    );
    add_shortcut_item(
        mtm,
        &window_menu,
        target,
        "Show Previous Tab",
        "",
        NSEventModifierFlags::empty(),
        TAG_PREVIOUS_TAB,
    );
    add_submenu(mtm, &main_menu, "Window", &window_menu);

    main_menu
}

fn add_submenu(mtm: MainThreadMarker, parent: &NSMenu, title: &str, submenu: &NSMenu) {
    let title_ns = NSString::from_str(title);
    submenu.setTitle(&title_ns);
    let item = NSMenuItem::new(mtm);
    item.setTitle(&title_ns);
    item.setSubmenu(Some(submenu));
    parent.addItem(&item);
}

fn add_responder_item(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    title: &str,
    action: objc2::runtime::Sel,
    key_equiv: &str,
    mods: NSEventModifierFlags,
) {
    let title_ns = NSString::from_str(title);
    let key_ns = NSString::from_str(key_equiv);
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &title_ns,
            Some(action),
            &key_ns,
        )
    };
    item.setKeyEquivalentModifierMask(mods);
    menu.addItem(&item);
}

fn add_shortcut_item(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    target: &MenuTarget,
    title: &str,
    key_equiv: &str,
    mods: NSEventModifierFlags,
    tag: isize,
) {
    let title_ns = NSString::from_str(title);
    let key_ns = NSString::from_str(key_equiv);
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &title_ns,
            Some(sel!(handleShortcut:)),
            &key_ns,
        )
    };
    item.setKeyEquivalentModifierMask(mods);
    item.setTag(tag);
    unsafe {
        item.setTarget(Some(target));
    }
    menu.addItem(&item);
}

enum NativeDialogResponder {
    Alert(Option<RcBlock<dyn Fn()>>),
    Confirm(Option<RcBlock<dyn Fn(Bool)>>),
    Prompt(Option<RcBlock<dyn Fn(*mut NSString)>>),
}

impl NativeDialogResponder {
    fn resolve(mut self, response: &DialogResponse) {
        self.call_and_clear(response);
    }

    fn call_and_clear(&mut self, response: &DialogResponse) {
        let accepted = response.action == DialogAction::Accept;
        match self {
            Self::Alert(slot) => {
                if let Some(block) = slot.take() {
                    block.call(());
                }
            }
            Self::Confirm(slot) => {
                if let Some(block) = slot.take() {
                    block.call((Bool::new(accepted),));
                }
            }
            Self::Prompt(slot) => {
                if let Some(block) = slot.take() {
                    if accepted {
                        let ns = NSString::from_str(response.prompt_text.as_deref().unwrap_or(""));
                        block.call((Retained::as_ptr(&ns) as *mut NSString,));
                    } else {
                        block.call((null_mut(),));
                    }
                }
            }
        }
    }
}

impl Drop for NativeDialogResponder {
    fn drop(&mut self) {
        // WebKit throws NSInternalInconsistencyException if a completion handler
        // is deallocated without being invoked.
        self.call_and_clear(&DialogResponse {
            action: DialogAction::Dismiss,
            prompt_text: None,
        });
    }
}

static NEXT_DIALOG_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static PENDING_DIALOG_RESPONDERS: RefCell<HashMap<u64, NativeDialogResponder>> =
        RefCell::new(HashMap::new());
}

fn enqueue_dialog(
    proxy: &EventLoopProxy<WryUserEvent>,
    tab_id: TabId,
    dialog: DialogInfo,
    responder: NativeDialogResponder,
) {
    let dialog_id = NEXT_DIALOG_ID.fetch_add(1, Ordering::Relaxed);
    PENDING_DIALOG_RESPONDERS.with(|map| {
        map.borrow_mut().insert(dialog_id, responder);
    });
    if proxy
        .send_event(WryUserEvent::DialogOpened {
            tab_id,
            dialog,
            dialog_id,
        })
        .is_err()
    {
        // Event loop is closed; drop immediately so the WebKit completion handler is invoked.
        PENDING_DIALOG_RESPONDERS.with(|map| {
            map.borrow_mut().remove(&dialog_id);
        });
    }
}

/// Resolves (or dismisses) a pending macOS `WKUIDelegate` dialog completion handler
/// on the main/event-loop thread.
pub(crate) fn resolve_dialog(dialog_id: u64, response: &DialogResponse) {
    let responder = PENDING_DIALOG_RESPONDERS.with(|map| map.borrow_mut().remove(&dialog_id));
    if let Some(responder) = responder {
        responder.resolve(response);
    }
}

pub(crate) struct BrwsrUIDelegateIvars {
    tab_id: TabId,
    proxy: EventLoopProxy<WryUserEvent>,
    inner: Option<Retained<ProtocolObject<dyn WKUIDelegate>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = BrwsrUIDelegateIvars]
    pub(crate) struct BrwsrUIDelegate;

    unsafe impl NSObjectProtocol for BrwsrUIDelegate {
        #[unsafe(method(respondsToSelector:))]
        unsafe fn responds_to_selector(&self, a_selector: Sel) -> Bool {
            let super_responds: bool =
                unsafe { msg_send![super(self), respondsToSelector: a_selector] };
            if super_responds {
                return Bool::YES;
            }
            if let Some(ref inner) = self.ivars().inner {
                let inner_responds: bool =
                    unsafe { msg_send![&**inner, respondsToSelector: a_selector] };
                return Bool::new(inner_responds);
            }
            Bool::NO
        }
    }

    impl BrwsrUIDelegate {
        #[unsafe(method(forwardingTargetForSelector:))]
        unsafe fn forwarding_target_for_selector(&self, a_selector: Sel) -> *mut AnyObject {
            if let Some(ref inner) = self.ivars().inner {
                let inner_responds: bool =
                    unsafe { msg_send![&**inner, respondsToSelector: a_selector] };
                if inner_responds {
                    return Retained::as_ptr(inner) as *mut AnyObject;
                }
            }
            null_mut()
        }
    }

    unsafe impl WKUIDelegate for BrwsrUIDelegate {
        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        unsafe fn run_js_alert(
            &self,
            _web_view: &WKWebView,
            message: &NSString,
            _frame: &WKFrameInfo,
            completion_handler: &DynBlock<dyn Fn()>,
        ) {
            let dialog = DialogInfo::new(DialogKind::Alert, message.to_string(), None);
            let responder = NativeDialogResponder::Alert(Some(completion_handler.copy()));
            enqueue_dialog(&self.ivars().proxy, self.ivars().tab_id, dialog, responder);
        }

        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        unsafe fn run_js_confirm(
            &self,
            _web_view: &WKWebView,
            message: &NSString,
            _frame: &WKFrameInfo,
            completion_handler: &DynBlock<dyn Fn(Bool)>,
        ) {
            let dialog = DialogInfo::new(DialogKind::Confirm, message.to_string(), None);
            let responder = NativeDialogResponder::Confirm(Some(completion_handler.copy()));
            enqueue_dialog(&self.ivars().proxy, self.ivars().tab_id, dialog, responder);
        }

        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        unsafe fn run_js_prompt(
            &self,
            _web_view: &WKWebView,
            prompt: &NSString,
            default_text: Option<&NSString>,
            _frame: &WKFrameInfo,
            completion_handler: &DynBlock<dyn Fn(*mut NSString)>,
        ) {
            let dialog = DialogInfo::new(
                DialogKind::Prompt,
                prompt.to_string(),
                default_text.map(|s| s.to_string()),
            );
            let responder = NativeDialogResponder::Prompt(Some(completion_handler.copy()));
            enqueue_dialog(&self.ivars().proxy, self.ivars().tab_id, dialog, responder);
        }
    }
);

impl BrwsrUIDelegate {
    fn new(
        mtm: MainThreadMarker,
        tab_id: TabId,
        proxy: EventLoopProxy<WryUserEvent>,
        inner: Option<Retained<ProtocolObject<dyn WKUIDelegate>>>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(BrwsrUIDelegateIvars {
            tab_id,
            proxy,
            inner,
        });
        unsafe { msg_send![super(this), init] }
    }
}

/// Retains the `WKUIDelegate` wrapper for the lifetime of a `WryTab`.
pub(crate) type DialogDelegateGuard = Retained<BrwsrUIDelegate>;

/// Installs a non-blocking `WKUIDelegate` wrapper on `webview` to intercept
/// `alert()`, `confirm()`, `prompt()`, and `beforeunload` dialogs.
pub(crate) fn install_dialog_delegate(
    webview: &WebView,
    tab_id: TabId,
    proxy: EventLoopProxy<WryUserEvent>,
) -> Option<DialogDelegateGuard> {
    let mtm = MainThreadMarker::new()?;
    let wk = webview.webview();
    let inner = unsafe { wk.UIDelegate() };
    let delegate = BrwsrUIDelegate::new(mtm, tab_id, proxy, inner);
    unsafe {
        wk.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    }
    Some(delegate)
}
