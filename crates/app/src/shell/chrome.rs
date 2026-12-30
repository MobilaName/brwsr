//! Event-loop-owned chrome `WebView` and desktop shell runner.
//!
//! `ChromeHost` lives exclusively on the `tao` event-loop thread alongside
//! `WryBackend`. All user actions from `chrome.html` are forwarded over a
//! bounded channel to a Tokio worker running [`ShellController`], which drives
//! `browser-core` (`BrowserHandle`) only.

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use browser_core::{BrowserEvent, BrowserHandle, EngineActor, DEFAULT_ENGINE_CHANNEL_CAPACITY};
use browser_domain::BrowserError;
use browser_engine_wry::{
    run_event_loop_with_shell, ShellHost, ShellShortcut, WryConfig, WryEngine,
};
use credentials::{CredentialService, SecretStore};
use persistence::Db;
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::window::Window;
use tokio::sync::{mpsc, watch};
use wry::{PageLoadEvent, Rect, WebView, WebViewBuilder};

use super::{McpStatus, ShellAction, ShellController, ShellState, WhisperModelStatus};

/// Height in logical pixels of the top browser chrome (tab bar + toolbar).
pub const CHROME_HEIGHT: f64 = 76.0;

const CHROME_HTML: &str = include_str!("../../assets/chrome.html");
const SHELL_ACTION_CHANNEL_CAPACITY: usize = 64;
const CALLER_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(6);

/// Configuration for launching the desktop shell.
#[derive(Debug, Clone)]
pub struct ShellConfig {
    /// Window title.
    pub title: String,
    /// Initial window width in logical pixels.
    pub width: f64,
    /// Initial window height in logical pixels.
    pub height: f64,
    /// Whether the window is visible (set `false` for headless smoke tests).
    pub visible: bool,
    /// Optional URL to open in the initial tab.
    pub initial_url: Option<String>,
    /// Initial MCP status indicator state.
    pub initial_mcp_status: McpStatus,
    /// Initial Whisper model status indicator state.
    pub initial_whisper_status: WhisperModelStatus,
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self {
            title: "Brwsr".to_owned(),
            width: 1100.0,
            height: 760.0,
            visible: true,
            initial_url: Some("about:blank".to_owned()),
            initial_mcp_status: McpStatus::Stopped,
            initial_whisper_status: WhisperModelStatus::Missing,
        }
    }
}

/// Control messages sent to the Tokio shell worker.
enum ShellControl {
    Action(ShellAction),
    SetMcpStatus(McpStatus),
    SetWhisperStatus(WhisperModelStatus),
    SetCredentialsService(Arc<CredentialService>),
    SetLegacyCredentials(Db, Arc<dyn SecretStore>),
    Sync,
    Shutdown,
}

/// Thread-safe handle to the running desktop shell worker.
#[derive(Clone)]
pub struct ShellRuntimeHandle {
    browser: BrowserHandle,
    control_tx: mpsc::Sender<ShellControl>,
    state_rx: watch::Receiver<ShellState>,
    closed_rx: watch::Receiver<bool>,
    download_rx: Arc<Mutex<Option<mpsc::Receiver<()>>>>,
}

impl ShellRuntimeHandle {
    /// Returns the underlying `browser-core` [`BrowserHandle`].
    pub fn browser(&self) -> &BrowserHandle {
        &self.browser
    }

    /// Submits a [`ShellAction`] to the shell controller.
    pub async fn send_action(&self, action: ShellAction) -> Result<(), BrowserError> {
        self.control_tx
            .send(ShellControl::Action(action))
            .await
            .map_err(|_| BrowserError::EngineError {
                detail: "shell worker closed".to_owned(),
            })
    }

    /// Updates the MCP status indicator in the chrome bar.
    pub async fn set_mcp_status(&self, status: McpStatus) -> Result<(), BrowserError> {
        self.control_tx
            .send(ShellControl::SetMcpStatus(status))
            .await
            .map_err(|_| BrowserError::EngineError {
                detail: "shell worker closed".to_owned(),
            })
    }

    /// Updates the Whisper model status indicator in the chrome bar.
    pub async fn set_whisper_status(&self, status: WhisperModelStatus) -> Result<(), BrowserError> {
        self.control_tx
            .send(ShellControl::SetWhisperStatus(status))
            .await
            .map_err(|_| BrowserError::EngineError {
                detail: "shell worker closed".to_owned(),
            })
    }

    /// Attaches the [`CredentialService`] for the UI credentials manager.
    pub async fn set_credentials_service(
        &self,
        credentials: Arc<CredentialService>,
    ) -> Result<(), BrowserError> {
        self.control_tx
            .send(ShellControl::SetCredentialsService(credentials))
            .await
            .map_err(|_| BrowserError::EngineError {
                detail: "shell worker closed".to_owned(),
            })
    }

    /// Attaches legacy SQLite + [`SecretStore`] context for UI-triggered migration.
    pub async fn set_legacy_credentials(
        &self,
        db: Db,
        store: Arc<dyn SecretStore>,
    ) -> Result<(), BrowserError> {
        self.control_tx
            .send(ShellControl::SetLegacyCredentials(db, store))
            .await
            .map_err(|_| BrowserError::EngineError {
                detail: "shell worker closed".to_owned(),
            })
    }

    /// Takes the bounded receiver of `DownloadWhisperModel` requests from the chrome UI.
    /// Returns `None` if already taken.
    pub fn take_download_requests(&self) -> Option<mpsc::Receiver<()>> {
        self.download_rx
            .lock()
            .ok()
            .and_then(|mut guard| guard.take())
    }

    /// Requests that the shell loop exit cleanly.
    pub async fn request_shutdown(&self) -> Result<(), BrowserError> {
        self.control_tx
            .send(ShellControl::Shutdown)
            .await
            .map_err(|_| BrowserError::EngineError {
                detail: "shell worker closed".to_owned(),
            })
    }

    /// Returns the latest [`ShellState`] snapshot.
    pub fn current_state(&self) -> ShellState {
        self.state_rx.borrow().clone()
    }

    /// Subscribes to [`ShellState`] updates.
    pub fn subscribe_state(&self) -> watch::Receiver<ShellState> {
        self.state_rx.clone()
    }

    /// Requests a clean shutdown of the desktop shell and event loop.
    pub async fn shutdown(&self) -> Result<(), BrowserError> {
        self.control_tx
            .send(ShellControl::Shutdown)
            .await
            .map_err(|_| BrowserError::EngineError {
                detail: "shell worker closed".to_owned(),
            })
    }

    /// Waits until the desktop shell window or event loop signals close.
    pub async fn wait_closed(&mut self) {
        while !*self.closed_rx.borrow() {
            if self.closed_rx.changed().await.is_err() {
                break;
            }
        }
    }
}

/// Event-loop-owned chrome `WebView` hosting `chrome.html`.
struct ChromeHost {
    webview: WebView,
    control_tx: mpsc::Sender<ShellControl>,
    shutdown_tx: watch::Sender<bool>,
    window_size: (f64, f64),
    credentials_open: bool,
    show_start_page: bool,
}

#[derive(serde::Deserialize)]
struct ChromeOverlayState {
    #[serde(default)]
    credentials_open: bool,
    #[serde(default)]
    address_url: String,
}

impl ChromeHost {
    fn new(
        window: &Window,
        control_tx: mpsc::Sender<ShellControl>,
        shutdown_tx: watch::Sender<bool>,
    ) -> Result<Self, BrowserError> {
        let size = window.inner_size().to_logical::<f64>(window.scale_factor());
        let ipc_tx = control_tx.clone();
        let load_tx = control_tx.clone();
        let webview = WebViewBuilder::new()
            .with_html(CHROME_HTML)
            .with_transparent(true)
            .with_visible(true)
            .with_bounds(chrome_rect(size.width))
            .with_ipc_handler(move |req| {
                if let Ok(action) = ShellAction::from_json(req.body()) {
                    // Never block the UI event-loop thread.
                    let _ = ipc_tx.try_send(ShellControl::Action(action));
                }
            })
            .with_on_page_load_handler(move |event, _| {
                if matches!(event, PageLoadEvent::Finished) {
                    let _ = load_tx.try_send(ShellControl::Sync);
                }
            })
            .build_as_child(window)
            .map_err(|err| BrowserError::EngineError {
                detail: format!("failed to build chrome webview: {err}"),
            })?;

        Ok(Self {
            webview,
            control_tx,
            shutdown_tx,
            window_size: (size.width, size.height),
            credentials_open: false,
            show_start_page: false,
        })
    }

    fn is_expanded(&self) -> bool {
        self.credentials_open || self.show_start_page
    }

    fn update_bounds(&self) {
        let (width, height) = self.window_size;
        let rect = if self.is_expanded() {
            Rect {
                position: LogicalPosition::new(0.0, 0.0).into(),
                size: LogicalSize::new(width.max(0.0), height.max(CHROME_HEIGHT)).into(),
            }
        } else {
            chrome_rect(width)
        };
        let _ = self.webview.set_bounds(rect);
        if self.is_expanded() {
            browser_engine_wry::bring_webview_to_front(&self.webview);
        }
    }
}

impl Drop for ChromeHost {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
    }
}

impl ShellHost for ChromeHost {
    fn on_resize(&mut self, width: f64, height: f64) {
        self.window_size = (width, height);
        self.update_bounds();
    }

    fn on_shell_message(&mut self, payload: String) {
        let (open, start_page) = match serde_json::from_str::<ChromeOverlayState>(&payload) {
            Ok(parsed) => (parsed.credentials_open, parsed.address_url == "about:blank"),
            Err(_) => (
                payload.contains("\"credentials_open\":true"),
                payload.contains("\"address_url\":\"about:blank\""),
            ),
        };
        let was_expanded = self.is_expanded();
        self.credentials_open = open;
        self.show_start_page = start_page;
        if self.is_expanded() || was_expanded {
            self.update_bounds();
        }
        let script = format!("window.__updateShellState && window.__updateShellState({payload});");
        let _ = self.webview.evaluate_script(&script);
    }

    fn on_page_load(&mut self) {
        let _ = self.control_tx.try_send(ShellControl::Sync);
    }

    fn on_shortcut(&mut self, shortcut: ShellShortcut) {
        match shortcut {
            ShellShortcut::FocusAddressBar => {
                let _ = self.webview.focus();
                let _ = self
                    .webview
                    .evaluate_script("window.__focusAddressBar && window.__focusAddressBar();");
            }
            ShellShortcut::NewTab => {
                let _ = self
                    .control_tx
                    .try_send(ShellControl::Action(ShellAction::NewTab));
            }
            ShellShortcut::CloseTab => {
                let _ = self
                    .control_tx
                    .try_send(ShellControl::Action(ShellAction::CloseActiveTab));
            }
            ShellShortcut::Reload => {
                let _ = self
                    .control_tx
                    .try_send(ShellControl::Action(ShellAction::Reload));
            }
            ShellShortcut::GoBack => {
                let _ = self
                    .control_tx
                    .try_send(ShellControl::Action(ShellAction::GoBack));
            }
            ShellShortcut::GoForward => {
                let _ = self
                    .control_tx
                    .try_send(ShellControl::Action(ShellAction::GoForward));
            }
            ShellShortcut::NextTab => {
                let _ = self
                    .control_tx
                    .try_send(ShellControl::Action(ShellAction::NextTab));
            }
            ShellShortcut::PreviousTab => {
                let _ = self
                    .control_tx
                    .try_send(ShellControl::Action(ShellAction::PreviousTab));
            }
            ShellShortcut::SwitchToTabNumber(number) => {
                let _ = self.control_tx.try_send(ShellControl::Action(
                    ShellAction::SwitchToTabNumber { number },
                ));
            }
        }
    }
}

fn chrome_rect(width: f64) -> Rect {
    Rect {
        position: LogicalPosition::new(0.0, 0.0).into(),
        size: LogicalSize::new(width.max(0.0), CHROME_HEIGHT).into(),
    }
}

fn emit_state(
    notify_shell: &impl Fn(&str),
    state_tx: &watch::Sender<ShellState>,
    state: ShellState,
) {
    let _ = state_tx.send(state.clone());
    if let Ok(json) = state.to_json() {
        notify_shell(&json);
    }
}

/// Launches the macOS desktop shell on the current (main) thread and runs
/// `on_ready` on a Tokio worker with a [`ShellRuntimeHandle`].
pub fn run_desktop_shell<F, Fut>(config: ShellConfig, on_ready: F) -> Result<(), BrowserError>
where
    F: FnOnce(ShellRuntimeHandle) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let (control_tx, control_rx) = mpsc::channel(SHELL_ACTION_CHANNEL_CAPACITY);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let ipc_tx = control_tx.clone();

    let wry_config = WryConfig {
        title: config.title.clone(),
        width: config.width,
        height: config.height,
        visible: config.visible,
        command_timeout: Duration::from_secs(30),
        content_top_inset: CHROME_HEIGHT,
        ..WryConfig::default()
    };

    run_event_loop_with_shell(
        wry_config,
        move |window| ChromeHost::new(window, ipc_tx, shutdown_tx),
        move |wry_engine| {
            thread::spawn(move || {
                run_shell_worker(
                    wry_engine,
                    control_tx,
                    control_rx,
                    shutdown_rx,
                    config,
                    on_ready,
                )
            })
        },
    )?
}

fn run_shell_worker<F, Fut>(
    wry_engine: WryEngine,
    control_tx: mpsc::Sender<ShellControl>,
    control_rx: mpsc::Receiver<ShellControl>,
    shutdown_rx: watch::Receiver<bool>,
    config: ShellConfig,
    on_ready: F,
) -> Result<(), BrowserError>
where
    F: FnOnce(ShellRuntimeHandle) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|err| BrowserError::EngineError {
            detail: format!("failed to build tokio runtime: {err}"),
        })?;

    rt.block_on(async move {
        let engine_for_actor = wry_engine.clone();
        let (browser, actor) = EngineActor::new(engine_for_actor, DEFAULT_ENGINE_CHANNEL_CAPACITY)?;
        let actor_task = tokio::task::spawn_blocking(move || actor.run_blocking());
        let engine_for_notify = wry_engine.clone();

        let loop_res = drive_shell_loop(
            browser,
            move |json| {
                let _ = engine_for_notify.send_shell_message(json.to_owned());
            },
            control_tx,
            control_rx,
            shutdown_rx,
            config,
            CALLER_SHUTDOWN_TIMEOUT,
            on_ready,
        )
        .await;

        let _ = wry_engine.shutdown();
        let _ = actor_task.await;
        loop_res
    })
}

#[allow(clippy::too_many_arguments)]
async fn drive_shell_loop<F, Fut>(
    browser: BrowserHandle,
    notify_shell: impl Fn(&str),
    control_tx: mpsc::Sender<ShellControl>,
    mut control_rx: mpsc::Receiver<ShellControl>,
    mut shutdown_rx: watch::Receiver<bool>,
    config: ShellConfig,
    caller_shutdown_timeout: Duration,
    on_ready: F,
) -> Result<(), BrowserError>
where
    F: FnOnce(ShellRuntimeHandle) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let mut controller = ShellController::new(browser.clone(), config.initial_mcp_status);
    controller.set_whisper_status(config.initial_whisper_status);
    let mut events = browser.event_bus().subscribe();
    let (state_tx, state_rx) = watch::channel(controller.state().clone());
    let (closed_tx, closed_rx) = watch::channel(false);
    let (download_tx, download_rx) = mpsc::channel(8);

    if let Some(url) = config.initial_url {
        let state = controller.handle_action(ShellAction::NewTab).await;
        emit_state(&notify_shell, &state_tx, state);
        if url != "about:blank" {
            let state = controller
                .handle_action(ShellAction::Navigate { url })
                .await;
            emit_state(&notify_shell, &state_tx, state);
        }
    } else {
        let state = controller.sync_from_core().await;
        emit_state(&notify_shell, &state_tx, state);
    }

    let runtime_handle = ShellRuntimeHandle {
        browser,
        control_tx,
        state_rx,
        closed_rx,
        download_rx: Arc::new(Mutex::new(Some(download_rx))),
    };

    let mut caller_task = tokio::spawn(on_ready(runtime_handle));
    let mut caller_finished = false;

    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            maybe_ctrl = control_rx.recv() => {
                match maybe_ctrl {
                    Some(ctrl) => {
                        if !handle_shell_control(
                            ctrl,
                            &mut controller,
                            &download_tx,
                            &notify_shell,
                            &state_tx,
                        )
                        .await
                        {
                            break;
                        }
                    }
                    None => break,
                }
            }
            maybe_event = events.recv() => {
                if let Some(event) = maybe_event {
                    let changed = match &event {
                        BrowserEvent::TabCreated { .. } | BrowserEvent::TabFocused { .. } => {
                            let _ = controller.sync_from_core().await;
                            true
                        }
                        BrowserEvent::TabClosed { .. } => {
                            let state = controller.sync_from_core().await;
                            if state.tabs.is_empty() {
                                let _ = controller.ensure_non_empty_tabs().await;
                            }
                            true
                        }
                        _ => controller.apply_browser_event(&event),
                    };
                    if changed {
                        emit_state(&notify_shell, &state_tx, controller.state().clone());
                    }
                }
            }
            res = &mut caller_task, if !caller_finished => {
                caller_finished = true;
                if let Err(join_err) = res {
                    if join_err.is_panic() {
                        return Err(BrowserError::EngineError {
                            detail: "shell worker task panicked".to_owned(),
                        });
                    }
                }
            }
        }
    }

    let _ = closed_tx.send(true);
    if !caller_finished
        && tokio::time::timeout(caller_shutdown_timeout, &mut caller_task)
            .await
            .is_err()
    {
        caller_task.abort();
    }
    Ok(())
}

async fn handle_shell_control<N>(
    ctrl: ShellControl,
    controller: &mut ShellController,
    download_tx: &mpsc::Sender<()>,
    notify_shell: &N,
    state_tx: &watch::Sender<ShellState>,
) -> bool
where
    N: Fn(&str),
{
    match ctrl {
        ShellControl::Action(ShellAction::DownloadWhisperModel) => {
            let _ = download_tx.try_send(());
        }
        ShellControl::Action(action) => {
            let state = controller.handle_action(action).await;
            emit_state(notify_shell, state_tx, state);
        }
        ShellControl::SetMcpStatus(status) => {
            let state = controller.set_mcp_status(status);
            emit_state(notify_shell, state_tx, state);
        }
        ShellControl::SetWhisperStatus(status) => {
            let state = controller.set_whisper_status(status);
            emit_state(notify_shell, state_tx, state);
        }
        ShellControl::SetCredentialsService(svc) => {
            controller.set_credentials_service(svc);
            emit_state(notify_shell, state_tx, controller.state().clone());
        }
        ShellControl::SetLegacyCredentials(db, store) => {
            controller.set_legacy_credentials(db, store);
            emit_state(notify_shell, state_tx, controller.state().clone());
        }
        ShellControl::Sync => {
            let state = controller.sync_from_core().await;
            emit_state(notify_shell, state_tx, state);
        }
        ShellControl::Shutdown => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use browser_engine::MockEngine;

    #[tokio::test]
    async fn window_close_signal_terminates_pending_shell_worker_cleanly() {
        let (browser, actor_thread) =
            EngineActor::spawn_thread(16, MockEngine::new).expect("actor");
        let (control_tx, control_rx) = mpsc::channel(SHELL_ACTION_CHANNEL_CAPACITY);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let worker = tokio::spawn(drive_shell_loop(
            browser,
            |_| {},
            control_tx,
            control_rx,
            shutdown_rx,
            ShellConfig::default(),
            Duration::from_millis(100),
            |_handle| async move {
                // Mirrors a hung worker that does not exit on close.
                std::future::pending::<()>().await;
            },
        ));

        // Simulate ChromeHost drop on WindowEvent::CloseRequested.
        let _ = shutdown_tx.send(true);

        let result = tokio::time::timeout(Duration::from_secs(2), worker)
            .await
            .expect("shell worker must exit promptly on close")
            .expect("worker task must not panic");
        assert!(result.is_ok());

        actor_thread.join().expect("actor thread joins cleanly");
    }

    #[tokio::test]
    async fn wait_closed_allows_caller_cleanup_before_worker_exits() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let (browser, actor_thread) =
            EngineActor::spawn_thread(16, MockEngine::new).expect("actor");
        let (control_tx, control_rx) = mpsc::channel(SHELL_ACTION_CHANNEL_CAPACITY);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let cleaned_up = Arc::new(AtomicBool::new(false));
        let cleaned_up_worker = Arc::clone(&cleaned_up);

        let worker = tokio::spawn(drive_shell_loop(
            browser,
            |_| {},
            control_tx,
            control_rx,
            shutdown_rx,
            ShellConfig::default(),
            Duration::from_secs(2),
            |mut handle| async move {
                handle.wait_closed().await;
                cleaned_up_worker.store(true, Ordering::SeqCst);
            },
        ));

        let _ = shutdown_tx.send(true);

        let result = tokio::time::timeout(Duration::from_secs(2), worker)
            .await
            .expect("shell worker must exit promptly on close")
            .expect("worker task must not panic");
        assert!(result.is_ok());
        assert!(
            cleaned_up.load(Ordering::SeqCst),
            "caller cleanup after wait_closed must complete before exit"
        );

        actor_thread.join().expect("actor thread joins cleanly");
    }

    #[tokio::test]
    async fn whisper_status_updates_and_download_requests_flow_through_runtime_handle() {
        let (browser, actor_thread) =
            EngineActor::spawn_thread(16, MockEngine::new).expect("actor");
        let (control_tx, control_rx) = mpsc::channel(SHELL_ACTION_CHANNEL_CAPACITY);
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);

        let worker = tokio::spawn(drive_shell_loop(
            browser,
            |_| {},
            control_tx,
            control_rx,
            shutdown_rx,
            ShellConfig {
                initial_url: None,
                ..ShellConfig::default()
            },
            Duration::from_secs(2),
            |handle| async move {
                let mut download_rx = handle
                    .take_download_requests()
                    .expect("download receiver available once");
                assert!(
                    handle.take_download_requests().is_none(),
                    "second take must return None"
                );

                handle
                    .send_action(ShellAction::DownloadWhisperModel)
                    .await
                    .expect("send download action");
                tokio::time::timeout(Duration::from_secs(1), download_rx.recv())
                    .await
                    .expect("download request received")
                    .expect("channel open");

                let mut state_rx = handle.subscribe_state();
                let _ = state_rx.borrow_and_update();
                handle
                    .set_whisper_status(WhisperModelStatus::Ready)
                    .await
                    .expect("set whisper status");
                state_rx
                    .wait_for(|s| s.whisper_status == WhisperModelStatus::Ready)
                    .await
                    .expect("state updated to Ready");

                handle.request_shutdown().await.expect("shutdown");
            },
        ));

        let result = tokio::time::timeout(Duration::from_secs(2), worker)
            .await
            .expect("shell worker exits")
            .expect("no panic");
        assert!(result.is_ok());

        actor_thread.join().expect("actor thread joins cleanly");
    }

    #[tokio::test]
    async fn external_tab_close_updates_shell_state_and_reopens_empty_tab_when_last() {
        let (browser, actor_thread) =
            EngineActor::spawn_thread(16, MockEngine::new).expect("actor");
        let (control_tx, control_rx) = mpsc::channel(SHELL_ACTION_CHANNEL_CAPACITY);
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);

        let worker = tokio::spawn(drive_shell_loop(
            browser,
            |_| {},
            control_tx,
            control_rx,
            shutdown_rx,
            ShellConfig {
                initial_url: Some("about:blank".to_owned()),
                ..ShellConfig::default()
            },
            Duration::from_secs(2),
            |handle| async move {
                let mut state_rx = handle.subscribe_state();
                let initial = state_rx
                    .wait_for(|s| s.tabs.len() == 1)
                    .await
                    .expect("initial tab")
                    .clone();
                let first_id = initial.tabs[0].tab_id;

                // Open a second tab directly via BrowserHandle (as MCP does).
                let second = handle
                    .browser()
                    .create_tab(Some("https://example.com"))
                    .await
                    .expect("create second tab");
                let two_tabs = state_rx
                    .wait_for(|s| s.tabs.len() == 2)
                    .await
                    .expect("shell state updated on TabCreated")
                    .clone();
                assert_eq!(two_tabs.active_tab, Some(second.tab_id));

                // Close the second tab externally; shell state must remove it.
                handle
                    .browser()
                    .close_tab(second.tab_id)
                    .await
                    .expect("close second tab");
                let one_tab = state_rx
                    .wait_for(|s| s.tabs.len() == 1)
                    .await
                    .expect("shell state updated on TabClosed")
                    .clone();
                assert_eq!(one_tab.tabs[0].tab_id, first_id);

                // Close the last remaining tab externally; shell opens a new empty tab.
                handle
                    .browser()
                    .close_tab(first_id)
                    .await
                    .expect("close last tab");
                let reopened = state_rx
                    .wait_for(|s| s.tabs.len() == 1 && s.tabs[0].tab_id != first_id)
                    .await
                    .expect("shell reopened empty tab after last tab closed")
                    .clone();
                assert_eq!(reopened.address_url, "about:blank");

                handle.request_shutdown().await.expect("shutdown");
            },
        ));

        let result = tokio::time::timeout(Duration::from_secs(2), worker)
            .await
            .expect("shell worker exits")
            .expect("no panic");
        assert!(result.is_ok());

        actor_thread.join().expect("actor thread joins cleanly");
    }
}
