//! macOS `WKWebView` screenshot capture and native helpers.
//!
//! All functions in this module must be called on the main/event-loop thread.

use std::ptr::NonNull;

use block2::RcBlock;
use browser_domain::BrowserError;
use browser_engine::{ScreenshotData, ScreenshotFormat, ScreenshotOptions};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSBitmapImageFileType, NSBitmapImageRep, NSEvent, NSEventMask,
    NSEventModifierFlags, NSImage, NSMenu, NSMenuItem,
};
use objc2_foundation::{NSDictionary, NSError, NSObject, NSString};
use tao::event_loop::{EventLoopBuilder, EventLoopProxy};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use wry::{WebView, WebViewExtMacOS};

use crate::protocol::{ReplyTx, WryUserEvent};
use crate::shortcuts::{map_macos_key_event, MacModifiers, ShellShortcut};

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
