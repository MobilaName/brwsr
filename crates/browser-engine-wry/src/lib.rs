//! Wry and native platform integration.
//!
//! Implements [`BrowserEngine`](browser_engine::BrowserEngine) over `tao` and
//! `wry`: all `Window` and `WebView` objects live exclusively on the
//! event-loop thread and are driven from caller/Tokio threads via a bounded
//! command/reply channel (`WryEngine`).
//!
//! macOS (`WKWebView`) is the verified platform; Linux (`WebKitGTK`) and
//! Windows (`WebView2`) modules are `#[cfg(target_os)]`-gated with unverified
//! code paths; other targets compile with unverified stubs.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod backend;
mod bridge;
mod downloads;
mod engine;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_downloads;
mod permissions;
mod protocol;
mod screenshot;
mod shortcuts;
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod unsupported;
mod waits;
#[cfg(target_os = "windows")]
mod windows;

use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::Duration;

use browser_domain::{
    BrowserError, Capability, DialogPolicy, DownloadPolicy, EngineCapabilities, UploadApprover,
    UploadPolicy,
};
use tao::dpi::LogicalSize;
use tao::event::{ElementState, Event, WindowEvent};
use tao::event_loop::ControlFlow;
use tao::keyboard::ModifiersState;
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::{Window, WindowBuilder};

#[cfg(target_os = "linux")]
use crate::linux as platform;
#[cfg(target_os = "macos")]
use crate::macos as platform;
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
use crate::unsupported as platform;
#[cfg(target_os = "windows")]
use crate::windows as platform;

use crate::backend::WryBackend;
pub use crate::downloads::default_download_dir;
pub use crate::engine::{
    WryEngine, DEFAULT_WRY_COMMAND_TIMEOUT, MAX_SCROLL_AMOUNT, MAX_WAIT_TIMEOUT_MS,
};
use crate::protocol::WryUserEvent;
pub use crate::shortcuts::ShellShortcut;

/// Target operating system recognized by the `wry` engine adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetPlatform {
    /// macOS (`WKWebView`, verified on host).
    MacOs,
    /// Linux (`WebKitGTK`, code present, unverified on host).
    Linux,
    /// Windows (`WebView2`, code present, unverified on host).
    Windows,
    /// Any other target operating system (unsupported stub).
    Other,
}

/// Static engine metadata and declared capabilities for a [`TargetPlatform`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformDescriptor {
    /// Target platform this descriptor applies to.
    pub platform: TargetPlatform,
    /// Engine name reported via [`BrowserEngine::engine_info`](browser_engine::BrowserEngine::engine_info).
    pub engine_name: &'static str,
    /// Whether this platform's adapter has been verified on a real host.
    pub verified: bool,
    /// Capabilities declared for this platform.
    pub capabilities: EngineCapabilities,
}

/// Returns the [`TargetPlatform`] for the current compilation target.
pub const fn current_platform() -> TargetPlatform {
    if cfg!(target_os = "macos") {
        TargetPlatform::MacOs
    } else if cfg!(target_os = "linux") {
        TargetPlatform::Linux
    } else if cfg!(target_os = "windows") {
        TargetPlatform::Windows
    } else {
        TargetPlatform::Other
    }
}

/// Returns the [`PlatformDescriptor`] for `platform`.
pub fn platform_descriptor(platform: TargetPlatform) -> PlatformDescriptor {
    const BASE_CAPABILITIES: [Capability; 6] = [
        Capability::Tabs,
        Capability::Navigation,
        Capability::State,
        Capability::BridgeScript,
        Capability::Snapshot,
        Capability::Input,
    ];

    match platform {
        TargetPlatform::MacOs => PlatformDescriptor {
            platform,
            engine_name: "wry-webkit",
            verified: true,
            capabilities: EngineCapabilities::declare([
                Capability::Tabs,
                Capability::Navigation,
                Capability::State,
                Capability::BridgeScript,
                Capability::Snapshot,
                Capability::Input,
                Capability::Screenshot,
                Capability::Downloads,
                Capability::Dialogs,
                Capability::Read,
                Capability::FileUpload,
            ]),
        },
        TargetPlatform::Linux => PlatformDescriptor {
            platform,
            engine_name: "wry-webkitgtk",
            verified: false,
            capabilities: EngineCapabilities::declare(BASE_CAPABILITIES),
        },
        TargetPlatform::Windows => PlatformDescriptor {
            platform,
            engine_name: "wry-webview2",
            verified: false,
            capabilities: EngineCapabilities::declare(BASE_CAPABILITIES),
        },
        TargetPlatform::Other => PlatformDescriptor {
            platform,
            engine_name: "wry-unsupported",
            verified: false,
            capabilities: EngineCapabilities::default(),
        },
    }
}

/// Configuration for the `tao` + `wry` host window and event loop.
#[derive(Clone)]
pub struct WryConfig {
    /// Initial window title.
    pub title: String,
    /// Initial window width in logical pixels.
    pub width: f64,
    /// Initial window height in logical pixels.
    pub height: f64,
    /// Whether the host window should be visible.
    pub visible: bool,
    /// Timeout applied to each [`BrowserEngine`](browser_engine::BrowserEngine)
    /// command sent to the event loop.
    pub command_timeout: Duration,
    /// Top inset in logical pixels reserved for desktop shell chrome.
    pub content_top_inset: f64,
    /// Policy controlling how newly opened JavaScript dialogs are handled.
    pub dialog_policy: DialogPolicy,
    /// Directory where managed browser downloads are saved.
    pub download_dir: PathBuf,
    /// Policy controlling whether managed downloads are permitted (`SECURITY.md` §4).
    pub download_policy: DownloadPolicy,
    /// Policy controlling which local files may be attached via `page_upload_file` (`SECURITY.md` §4).
    pub upload_policy: UploadPolicy,
    /// Optional human-approval callback used when `upload_policy.prompt_if_outside` is enabled.
    pub upload_approver: Option<UploadApprover>,
}

impl std::fmt::Debug for WryConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WryConfig")
            .field("title", &self.title)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("visible", &self.visible)
            .field("command_timeout", &self.command_timeout)
            .field("content_top_inset", &self.content_top_inset)
            .field("dialog_policy", &self.dialog_policy)
            .field("download_dir", &self.download_dir)
            .field("download_policy", &self.download_policy)
            .field("upload_policy", &self.upload_policy)
            .field(
                "upload_approver",
                &self.upload_approver.as_ref().map(|_| "<approver>"),
            )
            .finish()
    }
}

impl Default for WryConfig {
    fn default() -> Self {
        Self {
            title: "Brwsr".to_owned(),
            width: 1024.0,
            height: 768.0,
            visible: true,
            command_timeout: DEFAULT_WRY_COMMAND_TIMEOUT,
            content_top_inset: 0.0,
            dialog_policy: DialogPolicy::Pending,
            download_dir: default_download_dir(),
            download_policy: DownloadPolicy::Allow,
            upload_policy: UploadPolicy::deny(),
            upload_approver: None,
        }
    }
}

/// Event-loop-owned desktop shell host (e.g. chrome toolbar + tab bar).
pub trait ShellHost {
    /// Called when the host window is resized (logical pixels).
    fn on_resize(&mut self, _width: f64, _height: f64) {}
    /// Called when [`WryEngine::send_shell_message`] delivers a payload.
    fn on_shell_message(&mut self, _payload: String) {}
    /// Called when a tab's native `PageLoadEvent` updates loading/title state.
    fn on_page_load(&mut self) {}
    /// Called when the user triggers a native browser keyboard shortcut or menu item.
    fn on_shortcut(&mut self, _shortcut: ShellShortcut) {}
}

impl ShellHost for () {}

/// Starts the `tao` event loop on the current (main) thread, passes a
/// [`WryEngine`] handle to `spawn_worker` to run off-thread logic, and joins
/// the worker handle once the event loop exits.
pub fn run_event_loop<T, F>(config: WryConfig, spawn_worker: F) -> Result<T, BrowserError>
where
    F: FnOnce(WryEngine) -> JoinHandle<T>,
{
    run_event_loop_with_shell(config, |_| Ok(()), spawn_worker)
}

/// Starts the `tao` event loop with an event-loop-owned [`ShellHost`]
/// initialized from the host [`Window`].
pub fn run_event_loop_with_shell<T, S, H, F>(
    config: WryConfig,
    init_shell: H,
    spawn_worker: F,
) -> Result<T, BrowserError>
where
    S: ShellHost,
    H: FnOnce(&Window) -> Result<S, BrowserError>,
    F: FnOnce(WryEngine) -> JoinHandle<T>,
{
    let mut event_loop = platform::build_event_loop();
    platform::configure_event_loop(&mut event_loop, config.visible);

    let window = WindowBuilder::new()
        .with_title(&config.title)
        .with_inner_size(LogicalSize::new(config.width, config.height))
        .with_min_inner_size(LogicalSize::new(
            f64::from(browser_engine::MIN_WINDOW_WIDTH),
            f64::from(browser_engine::MIN_WINDOW_HEIGHT),
        ))
        .with_visible(config.visible)
        .build(&event_loop)
        .map_err(|err| BrowserError::EngineError {
            detail: format!("failed to build host window: {err}"),
        })?;

    let mut shell = Some(init_shell(&window)?);
    let proxy = event_loop.create_proxy();
    let _shortcut_guard = platform::install_shortcuts(proxy.clone(), config.visible);
    let engine = WryEngine::new(
        proxy.clone(),
        config.command_timeout,
        config.upload_policy,
        config.upload_approver,
    );
    let mut backend = Some(WryBackend::new(
        window,
        proxy,
        config.content_top_inset,
        config.dialog_policy,
        config.download_dir,
        config.download_policy,
    ));
    let worker = spawn_worker(engine);
    let mut modifiers = ModifiersState::empty();

    event_loop.run_return(|event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                let _ = shell.take();
                let _ = backend.take();
                *control_flow = ControlFlow::ExitWithCode(0);
            }
            Event::WindowEvent {
                event: WindowEvent::ModifiersChanged(new_mods),
                ..
            } => {
                modifiers = new_mods;
            }
            Event::WindowEvent {
                event:
                    WindowEvent::KeyboardInput {
                        event: key_event, ..
                    },
                ..
            } => {
                if key_event.state == ElementState::Pressed && !key_event.repeat {
                    if let Some(shortcut) = shortcuts::map_window_shortcut(
                        cfg!(target_os = "macos"),
                        modifiers,
                        &key_event.logical_key,
                    ) {
                        if let Some(ref mut shell_host) = shell {
                            shell_host.on_shortcut(shortcut);
                        }
                    }
                }
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(physical_size),
                ..
            } => {
                if let Some(ref state) = backend {
                    let scale = state.window().scale_factor();
                    let logical = physical_size.to_logical::<f64>(scale);
                    state.handle_resize(logical.width, logical.height);
                    if let Some(ref mut shell_host) = shell {
                        shell_host.on_resize(logical.width, logical.height);
                    }
                }
            }
            Event::UserEvent(user_event) => match user_event {
                WryUserEvent::ShellMessage(payload) => {
                    if let Some(ref mut shell_host) = shell {
                        shell_host.on_shell_message(payload);
                    }
                }
                WryUserEvent::Shortcut(shortcut) => {
                    if let Some(ref mut shell_host) = shell {
                        shell_host.on_shortcut(shortcut);
                    }
                }
                other => {
                    if let Some(ref mut state) = backend {
                        match other {
                            WryUserEvent::Command(cmd) => {
                                if state.handle_command(cmd) {
                                    let _ = shell.take();
                                    *control_flow = ControlFlow::ExitWithCode(0);
                                }
                            }
                            WryUserEvent::PageLoad { tab_id, stage, url } => {
                                state.handle_page_load(tab_id, stage, url);
                                if let Some(ref mut shell_host) = shell {
                                    shell_host.on_page_load();
                                }
                            }
                            WryUserEvent::PollWait { wait_id } => {
                                state.poll_wait(wait_id);
                            }
                            WryUserEvent::DomReady { tab_id, url, title } => {
                                state.handle_dom_ready(tab_id, url, title);
                            }
                            WryUserEvent::LoadComplete { tab_id, url, title } => {
                                state.handle_load_complete(tab_id, url, title);
                            }
                            WryUserEvent::NavigationStarted { tab_id } => {
                                state.handle_navigation_started(tab_id);
                            }
                            WryUserEvent::DomMutated {
                                tab_id,
                                significant,
                            } => {
                                state.handle_dom_mutated(tab_id, significant);
                            }
                            WryUserEvent::WaitCheckResult { wait_id, result } => {
                                state.handle_wait_check_result(wait_id, result);
                            }
                            WryUserEvent::DialogOpened {
                                tab_id,
                                dialog,
                                dialog_id,
                            } => {
                                state.handle_dialog_opened(tab_id, dialog, dialog_id);
                            }
                            WryUserEvent::DownloadUpdated { download } => {
                                state.handle_download_updated(download);
                            }
                            WryUserEvent::ScreenshotMetricsReady {
                                tab_id,
                                options,
                                result,
                                reply,
                            } => {
                                state.handle_screenshot_metrics_ready(
                                    tab_id, options, result, reply,
                                );
                            }
                            WryUserEvent::FullPageInitSlice {
                                tab_id,
                                options,
                                metrics,
                                result,
                                reply,
                            } => {
                                state.handle_full_page_init_slice(
                                    tab_id, options, metrics, result, reply,
                                );
                            }
                            WryUserEvent::FullPageScrolled { job, result } => {
                                state.handle_full_page_scrolled(job, result);
                            }
                            WryUserEvent::FullPageCaptured {
                                job,
                                actual_y_css,
                                result,
                            } => {
                                state.handle_full_page_captured(job, actual_y_css, result);
                            }
                            WryUserEvent::ShellMessage(_) | WryUserEvent::Shortcut(_) => {}
                        }
                    }
                }
            },
            Event::LoopDestroyed => {
                let _ = shell.take();
                let _ = backend.take();
            }
            _ => {}
        }
    });

    drop(event_loop);

    worker.join().map_err(|_| BrowserError::EngineError {
        detail: "worker thread panicked".to_owned(),
    })
}

/// Brings a child `WebView` to the front of its sibling views in the host window.
///
/// Must be called on the event-loop thread. Implemented on macOS (`NSView`
/// subview ordering) and Windows (`SetWindowPos` with `HWND_TOP`, unverified on
/// a Windows host); a no-op on other platforms.
pub fn bring_webview_to_front(webview: &wry::WebView) {
    platform::bring_webview_to_front(webview);
}
