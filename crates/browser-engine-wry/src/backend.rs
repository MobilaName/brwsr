//! Event-loop-owned `tao` + `wry` backend.
//!
//! [`WryBackend`] is intentionally `!Send` / `!Sync` (via `Window` and
//! `WebView`): it is constructed on the event-loop thread and never leaves it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use browser_domain::{
    BrowserError, DialogAction, DialogInfo, DialogPolicy, DialogResponse, DocumentRevision,
    OsRandom, TabId, UrlPolicy,
};
use browser_engine::{
    validate_window_size, NavigationOutcome, ScreenshotData, ScreenshotOptions, TabState,
    WindowSize,
};
use page_bridge::{
    ActionOutcome, BridgeEventKind, BridgeMessage, BridgeOp, BridgePayload, BridgeRequest,
    BridgeResponse, BridgeWaitCondition, ClickRequest, HoverRequest, RawReadResult, RawSnapshot,
    ReadRequest, SnapshotRequest, WaitRequest, BRIDGE_JS_V1,
};
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event_loop::EventLoopProxy;
use tao::window::Window;
use wry::{PageLoadEvent, PermissionKind, PermissionResponse, Rect, WebView, WebViewBuilder};

#[cfg(target_os = "linux")]
pub(crate) use crate::linux as platform;
#[cfg(target_os = "macos")]
pub(crate) use crate::macos as platform;
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub(crate) use crate::unsupported as platform;
#[cfg(target_os = "windows")]
pub(crate) use crate::windows as platform;

use crate::bridge;
use crate::protocol::{LoadStage, ReplyTx, WryCommand, WryUserEvent};

const DEFAULT_URL: &str = "about:blank";

pub(crate) struct WryTab {
    pub(crate) tab_id: TabId,
    pub(crate) webview: WebView,
    title: String,
    pub(crate) loading: bool,
    programmatic_nav_pending: bool,
    nav_url_recorded: bool,
    pub(crate) revision: DocumentRevision,
    history: Vec<String>,
    history_index: usize,
    pending_dialog: Option<(DialogInfo, u64)>,
    _dialog_delegate: Option<platform::DialogDelegateGuard>,
}

impl WryTab {
    fn current_url(&self) -> &str {
        self.history
            .get(self.history_index)
            .map(String::as_str)
            .unwrap_or(DEFAULT_URL)
    }

    fn to_state(&self, active_tab: Option<TabId>) -> TabState {
        TabState {
            tab_id: self.tab_id,
            url: self.current_url().to_owned(),
            title: self.title.clone(),
            loading: self.loading,
            active: active_tab == Some(self.tab_id),
            revision: self.revision,
            can_go_back: self.history_index > 0,
            can_go_forward: self.history_index + 1 < self.history.len(),
            pending_dialog: self.pending_dialog.as_ref().map(|(info, _)| info.clone()),
        }
    }
}

struct PendingWait {
    tab_id: TabId,
    request: WaitRequest,
    deadline: Instant,
    reply: ReplyTx<ActionOutcome>,
    in_flight: bool,
    done: Arc<AtomicBool>,
}

/// Owns the `tao::window::Window` and all per-tab `wry::WebView` instances on
/// the event-loop thread.
pub(crate) struct WryBackend {
    window: Window,
    pub(crate) proxy: EventLoopProxy<WryUserEvent>,
    content_top_inset: f64,
    url_policy: UrlPolicy,
    rng: OsRandom,
    pub(crate) tabs: HashMap<TabId, WryTab>,
    tab_order: Vec<TabId>,
    active_tab: Option<TabId>,
    next_wait_id: u64,
    pending_waits: HashMap<u64, PendingWait>,
    dialog_policy: DialogPolicy,
}

impl WryBackend {
    pub(crate) fn new(
        window: Window,
        proxy: EventLoopProxy<WryUserEvent>,
        content_top_inset: f64,
        dialog_policy: DialogPolicy,
    ) -> Self {
        Self {
            window,
            proxy,
            content_top_inset: content_top_inset.max(0.0),
            url_policy: UrlPolicy::default(),
            rng: OsRandom,
            tabs: HashMap::new(),
            tab_order: Vec::new(),
            active_tab: None,
            next_wait_id: 1,
            pending_waits: HashMap::new(),
            dialog_policy,
        }
    }

    pub(crate) fn window(&self) -> &Window {
        &self.window
    }

    pub(crate) fn handle_resize(&self, width: f64, height: f64) {
        if self.content_top_inset <= 0.0 {
            return;
        }
        let bounds = content_rect(width, height, self.content_top_inset);
        for tab in self.tabs.values() {
            let _ = tab.webview.set_bounds(bounds);
        }
    }

    pub(crate) fn resize_window(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<WindowSize, BrowserError> {
        let size = validate_window_size(width, height)?;
        let logical = LogicalSize::new(f64::from(size.width), f64::from(size.height));
        self.window.set_inner_size(logical);
        self.handle_resize(logical.width, logical.height);
        Ok(size)
    }

    fn current_content_rect(&self) -> Rect {
        let size = self
            .window
            .inner_size()
            .to_logical::<f64>(self.window.scale_factor());
        content_rect(size.width, size.height, self.content_top_inset)
    }

    /// Dispatches a command on the event-loop thread. Returns `true` when the
    /// event loop should exit.
    pub(crate) fn handle_command(&mut self, cmd: WryCommand) -> bool {
        match cmd {
            WryCommand::CreateTab { initial_url, reply } => {
                let _ = reply.send(self.create_tab(initial_url.as_deref()));
            }
            WryCommand::CloseTab { tab_id, reply } => {
                let _ = reply.send(self.close_tab(tab_id));
            }
            WryCommand::FocusTab { tab_id, reply } => {
                let _ = reply.send(self.focus_tab(tab_id));
            }
            WryCommand::ListTabs { reply } => {
                let _ = reply.send(Ok(self.list_tabs()));
            }
            WryCommand::Navigate { tab_id, url, reply } => {
                let _ = reply.send(self.navigate(tab_id, &url));
            }
            WryCommand::Reload { tab_id, reply } => {
                let _ = reply.send(self.reload(tab_id));
            }
            WryCommand::GoBack { tab_id, reply } => {
                let _ = reply.send(self.step_history(tab_id, -1));
            }
            WryCommand::GoForward { tab_id, reply } => {
                let _ = reply.send(self.step_history(tab_id, 1));
            }
            WryCommand::TabState { tab_id, reply } => {
                let _ = reply.send(self.tab_state(tab_id));
            }
            WryCommand::EvalBridge {
                tab_id,
                request,
                reply,
            } => {
                self.eval_bridge(tab_id, &request, reply);
            }
            WryCommand::CaptureSnapshot {
                tab_id,
                options,
                reply,
            } => {
                self.capture_snapshot(tab_id, &options, reply);
            }
            WryCommand::ReadPage {
                tab_id,
                options,
                reply,
            } => {
                self.read_page(tab_id, &options, reply);
            }
            WryCommand::Click {
                tab_id,
                element_id,
                reply,
            } => {
                self.run_interaction(
                    tab_id,
                    "click",
                    BridgeOp::Click(ClickRequest { element_id }),
                    reply,
                );
            }
            WryCommand::Hover {
                tab_id,
                element_id,
                reply,
            } => {
                self.run_interaction(
                    tab_id,
                    "hover",
                    BridgeOp::Hover(HoverRequest { element_id }),
                    reply,
                );
            }
            WryCommand::Drag {
                tab_id,
                request,
                reply,
            } => {
                self.run_interaction(tab_id, "drag", BridgeOp::Drag(request), reply);
            }
            WryCommand::TypeText {
                tab_id,
                request,
                reply,
            } => {
                self.run_interaction(tab_id, "type_text", BridgeOp::Type(request), reply);
            }
            WryCommand::PressKey {
                tab_id,
                request,
                reply,
            } => {
                self.run_interaction(tab_id, "press_key", BridgeOp::PressKey(request), reply);
            }
            WryCommand::Scroll {
                tab_id,
                request,
                reply,
            } => {
                self.run_interaction(tab_id, "scroll", BridgeOp::Scroll(request), reply);
            }
            WryCommand::Select {
                tab_id,
                request,
                reply,
            } => {
                self.run_interaction(tab_id, "select", BridgeOp::Select(request), reply);
            }
            WryCommand::Wait {
                tab_id,
                request,
                reply,
            } => {
                self.start_wait(tab_id, request, reply);
            }
            WryCommand::CaptureScreenshot {
                tab_id,
                options,
                reply,
            } => {
                self.capture_screenshot(tab_id, options, reply);
            }
            WryCommand::ResizeWindow {
                width,
                height,
                reply,
            } => {
                let _ = reply.send(self.resize_window(width, height));
            }
            WryCommand::RespondDialog {
                tab_id,
                response,
                reply,
            } => {
                let _ = reply.send(self.respond_dialog(tab_id, &response));
            }
            WryCommand::Shutdown { reply } => {
                for (_, wait) in self.pending_waits.drain() {
                    wait.done.store(true, Ordering::Relaxed);
                }
                for (_, mut tab) in self.tabs.drain() {
                    if let Some((_, dialog_id)) = tab.pending_dialog.take() {
                        platform::resolve_dialog(
                            dialog_id,
                            &DialogResponse {
                                action: DialogAction::Dismiss,
                                prompt_text: None,
                            },
                        );
                    }
                }
                self.tab_order.clear();
                self.active_tab = None;
                let _ = reply.send(Ok(()));
                return true;
            }
        }
        false
    }

    pub(crate) fn handle_page_load(&mut self, tab_id: TabId, stage: LoadStage, url: String) {
        let Some(tab) = self.tabs.get_mut(&tab_id) else {
            return;
        };
        match stage {
            LoadStage::Started => {
                tab.loading = true;
                if tab.programmatic_nav_pending {
                    tab.programmatic_nav_pending = false;
                    tab.nav_url_recorded = true;
                } else {
                    tab.revision = tab.revision.next();
                    if !url.is_empty() && tab.current_url() != url {
                        tab.history.truncate(tab.history_index + 1);
                        tab.history.push(url.clone());
                        tab.history_index = tab.history.len() - 1;
                        tab.title = url;
                        tab.nav_url_recorded = true;
                    } else {
                        tab.nav_url_recorded = false;
                    }
                }
            }
            LoadStage::Finished => {
                tab.loading = false;
                tab.programmatic_nav_pending = false;
                if !url.is_empty() {
                    if tab.current_url() != url {
                        if tab.nav_url_recorded {
                            if let Some(slot) = tab.history.get_mut(tab.history_index) {
                                *slot = url.clone();
                            }
                        } else {
                            tab.history.truncate(tab.history_index + 1);
                            tab.history.push(url.clone());
                            tab.history_index = tab.history.len() - 1;
                        }
                    }
                    tab.title = url;
                }
                tab.nav_url_recorded = false;
                bridge::sync_bridge_revision(&tab.webview, tab.revision);
            }
        }
        self.wake_waits_for_tab(tab_id);
    }

    fn tab(&self, tab_id: TabId) -> Result<&WryTab, BrowserError> {
        self.tabs
            .get(&tab_id)
            .ok_or(BrowserError::TabNotFound { tab_id })
    }

    fn tab_mut(&mut self, tab_id: TabId) -> Result<&mut WryTab, BrowserError> {
        self.tabs
            .get_mut(&tab_id)
            .ok_or(BrowserError::TabNotFound { tab_id })
    }

    fn set_tab_visible(&self, tab_id: TabId, visible: bool) {
        if let Some(tab) = self.tabs.get(&tab_id) {
            let _ = tab.webview.set_visible(visible);
        }
    }

    fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
        let url = match initial_url {
            Some(raw) => {
                self.url_policy.validate(raw)?;
                raw.to_owned()
            }
            None => DEFAULT_URL.to_owned(),
        };

        let tab_id = TabId::generate(&mut self.rng);
        let load_proxy = self.proxy.clone();
        let ipc_proxy = self.proxy.clone();

        let mut builder = WebViewBuilder::new()
            .with_url(&url)
            .with_visible(true)
            .with_initialization_script(BRIDGE_JS_V1)
            .with_permission_handler(permission_policy)
            .with_ipc_handler(move |req| {
                // Validate untrusted page-bridge events without logging payloads.
                if let Ok(msg) = BridgeMessage::from_json(req.body()) {
                    if let BridgePayload::Event(ev) = msg.payload {
                        if matches!(
                            ev.event,
                            BridgeEventKind::DomReady { .. } | BridgeEventKind::DomMutated { .. }
                        ) {
                            let _ = ipc_proxy.send_event(WryUserEvent::WakeWaits { tab_id });
                        }
                    }
                }
            })
            .with_on_page_load_handler(move |event, loaded_url| {
                let stage = match event {
                    PageLoadEvent::Started => LoadStage::Started,
                    PageLoadEvent::Finished => LoadStage::Finished,
                };
                let _ = load_proxy.send_event(WryUserEvent::PageLoad {
                    tab_id,
                    stage,
                    url: loaded_url,
                });
            });
        if let Some(user_agent) = platform::default_user_agent() {
            builder = builder.with_user_agent(user_agent);
        }

        let webview = if self.content_top_inset > 0.0 {
            builder
                .with_bounds(self.current_content_rect())
                .build_as_child(&self.window)
        } else {
            builder.build(&self.window)
        }
        .map_err(|err| BrowserError::EngineError {
            detail: format!("failed to build webview: {err}"),
        })?;

        platform::configure_webview(&webview);
        let dialog_delegate =
            platform::install_dialog_delegate(&webview, tab_id, self.proxy.clone());

        if let Some(prev_id) = self.active_tab {
            self.set_tab_visible(prev_id, false);
        }

        let is_initial_nav = initial_url.is_some();
        let tab = WryTab {
            tab_id,
            webview,
            title: url.clone(),
            loading: false,
            programmatic_nav_pending: is_initial_nav,
            nav_url_recorded: true,
            revision: DocumentRevision::FIRST,
            history: vec![url],
            history_index: 0,
            pending_dialog: None,
            _dialog_delegate: dialog_delegate,
        };
        let state = tab.to_state(Some(tab_id));
        self.tabs.insert(tab_id, tab);
        self.tab_order.push(tab_id);
        self.active_tab = Some(tab_id);
        Ok(state)
    }

    fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
        let Some(mut tab) = self.tabs.remove(&tab_id) else {
            return Err(BrowserError::TabNotFound { tab_id });
        };
        if let Some((_, dialog_id)) = tab.pending_dialog.take() {
            platform::resolve_dialog(
                dialog_id,
                &DialogResponse {
                    action: DialogAction::Dismiss,
                    prompt_text: None,
                },
            );
        }
        let _ = tab.webview.set_visible(false);
        drop(tab);
        self.cancel_waits_for_tab(tab_id);
        self.tab_order.retain(|id| *id != tab_id);
        if self.active_tab == Some(tab_id) {
            self.active_tab = self.tab_order.last().copied();
            if let Some(next_id) = self.active_tab {
                self.set_tab_visible(next_id, true);
            }
        }
        Ok(())
    }

    fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
        let _ = self.tab(tab_id)?;
        if let Some(prev_id) = self.active_tab {
            if prev_id != tab_id {
                self.set_tab_visible(prev_id, false);
            }
        }
        self.set_tab_visible(tab_id, true);
        self.active_tab = Some(tab_id);
        Ok(())
    }

    fn list_tabs(&self) -> Vec<TabState> {
        self.tab_order
            .iter()
            .filter_map(|id| self.tabs.get(id))
            .map(|tab| tab.to_state(self.active_tab))
            .collect()
    }

    fn tab_state(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
        Ok(self.tab(tab_id)?.to_state(self.active_tab))
    }

    fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<NavigationOutcome, BrowserError> {
        self.url_policy.validate(url)?;
        let tab = self.tab_mut(tab_id)?;
        tab.webview
            .load_url(url)
            .map_err(|err| BrowserError::EngineError {
                detail: format!("webview load_url failed: {err}"),
            })?;

        tab.history.truncate(tab.history_index + 1);
        tab.history.push(url.to_owned());
        tab.history_index = tab.history.len() - 1;
        tab.loading = true;
        tab.programmatic_nav_pending = true;
        tab.nav_url_recorded = true;
        tab.revision = tab.revision.next();
        tab.title = url.to_owned();

        Ok(NavigationOutcome {
            url: url.to_owned(),
            title: tab.title.clone(),
            revision: tab.revision,
            navigated: true,
        })
    }

    fn reload(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        let tab = self.tab_mut(tab_id)?;
        tab.webview
            .reload()
            .map_err(|err| BrowserError::EngineError {
                detail: format!("webview reload failed: {err}"),
            })?;
        tab.loading = true;
        tab.programmatic_nav_pending = true;
        tab.nav_url_recorded = true;
        tab.revision = tab.revision.next();
        Ok(NavigationOutcome {
            url: tab.current_url().to_owned(),
            title: tab.title.clone(),
            revision: tab.revision,
            navigated: true,
        })
    }

    fn step_history(
        &mut self,
        tab_id: TabId,
        delta: isize,
    ) -> Result<NavigationOutcome, BrowserError> {
        let tab = self.tab_mut(tab_id)?;
        let next_idx = tab.history_index.checked_add_signed(delta);
        let Some(idx) = next_idx.filter(|&i| i < tab.history.len()) else {
            return Ok(NavigationOutcome {
                url: tab.current_url().to_owned(),
                title: tab.title.clone(),
                revision: tab.revision,
                navigated: false,
            });
        };

        let target_url = tab.history[idx].clone();
        tab.webview
            .load_url(&target_url)
            .map_err(|err| BrowserError::EngineError {
                detail: format!("webview history navigation failed: {err}"),
            })?;

        tab.history_index = idx;
        tab.loading = true;
        tab.programmatic_nav_pending = true;
        tab.nav_url_recorded = true;
        tab.revision = tab.revision.next();
        tab.title = target_url.clone();

        Ok(NavigationOutcome {
            url: target_url,
            title: tab.title.clone(),
            revision: tab.revision,
            navigated: true,
        })
    }

    pub(crate) fn with_tab<T>(
        &self,
        tab_id: TabId,
        reply: ReplyTx<T>,
        f: impl FnOnce(&WryTab, ReplyTx<T>),
    ) {
        match self.tab(tab_id) {
            Ok(tab) => f(tab, reply),
            Err(err) => {
                let _ = reply.send(Err(err));
            }
        }
    }

    fn eval_bridge(&self, tab_id: TabId, request: &BridgeRequest, reply: ReplyTx<BridgeResponse>) {
        self.with_tab(tab_id, reply, |tab, reply| {
            bridge::eval_bridge_async(&tab.webview, tab.revision, request, reply);
        });
    }

    fn capture_snapshot(
        &self,
        tab_id: TabId,
        options: &SnapshotRequest,
        reply: ReplyTx<RawSnapshot>,
    ) {
        self.with_tab(tab_id, reply, |tab, reply| {
            if let Some((ref dialog, _)) = tab.pending_dialog {
                // JS execution in WKWebView is paused while a native dialog is open;
                // return immediately with the pending dialog warning instead of timing out.
                let _ = reply.send(Ok(RawSnapshot {
                    url: tab.current_url().to_owned(),
                    title: tab.title.clone(),
                    elements: Vec::new(),
                    truncated: false,
                    warnings: vec![dialog.warning_text()],
                }));
                return;
            }
            bridge::capture_snapshot_async(&tab.webview, tab_id, tab.revision, options, reply);
        });
    }

    fn read_page(&self, tab_id: TabId, options: &ReadRequest, reply: ReplyTx<RawReadResult>) {
        self.with_tab(tab_id, reply, |tab, reply| {
            if let Some((ref dialog, _)) = tab.pending_dialog {
                let _ = reply.send(Ok(RawReadResult {
                    url: tab.current_url().to_owned(),
                    title: tab.title.clone(),
                    markdown: String::new(),
                    truncated: false,
                    char_count: 0,
                    warnings: vec![dialog.warning_text()],
                }));
                return;
            }
            bridge::read_page_async(&tab.webview, tab_id, tab.revision, options, reply);
        });
    }

    pub(crate) fn handle_dialog_opened(
        &mut self,
        tab_id: TabId,
        dialog: DialogInfo,
        dialog_id: u64,
    ) {
        if self.dialog_policy == DialogPolicy::AutoDismiss {
            platform::resolve_dialog(
                dialog_id,
                &DialogResponse {
                    action: DialogAction::Dismiss,
                    prompt_text: None,
                },
            );
            return;
        }
        let Some(tab) = self.tabs.get_mut(&tab_id) else {
            platform::resolve_dialog(
                dialog_id,
                &DialogResponse {
                    action: DialogAction::Dismiss,
                    prompt_text: None,
                },
            );
            return;
        };
        if let Some((_, prev_id)) = tab.pending_dialog.replace((dialog, dialog_id)) {
            platform::resolve_dialog(
                prev_id,
                &DialogResponse {
                    action: DialogAction::Dismiss,
                    prompt_text: None,
                },
            );
        }
    }

    fn respond_dialog(
        &mut self,
        tab_id: TabId,
        response: &DialogResponse,
    ) -> Result<(), BrowserError> {
        let tab = self.tab_mut(tab_id)?;
        let Some((_, dialog_id)) = tab.pending_dialog.take() else {
            return Err(BrowserError::InvalidArgument {
                message: format!("no active dialog in tab {tab_id}"),
            });
        };
        platform::resolve_dialog(dialog_id, response);
        Ok(())
    }

    fn capture_screenshot(
        &self,
        tab_id: TabId,
        options: ScreenshotOptions,
        reply: ReplyTx<ScreenshotData>,
    ) {
        self.start_screenshot(tab_id, options, reply);
    }

    fn run_interaction(
        &self,
        tab_id: TabId,
        operation: &'static str,
        op: BridgeOp,
        reply: ReplyTx<ActionOutcome>,
    ) {
        self.with_tab(tab_id, reply, |tab, reply| {
            if tab.loading {
                let _ = reply.send(Err(BrowserError::NavigationInProgress { tab_id }));
                return;
            }
            let request = BridgeRequest {
                request_id: format!("{operation}-{}", tab.revision.value()),
                revision: tab.revision,
                op,
            };
            bridge::eval_interaction_async(&tab.webview, tab_id, operation, &request, reply);
        });
    }

    fn cancel_waits_for_tab(&mut self, tab_id: TabId) {
        let stale_ids: Vec<u64> = self
            .pending_waits
            .iter()
            .filter_map(|(id, wait)| (wait.tab_id == tab_id).then_some(*id))
            .collect();
        for id in stale_ids {
            if let Some(wait) = self.pending_waits.remove(&id) {
                wait.done.store(true, Ordering::Relaxed);
                let _ = wait.reply.send(Err(BrowserError::TabNotFound { tab_id }));
            }
        }
    }

    pub(crate) fn wake_waits_for_tab(&mut self, tab_id: TabId) {
        let wait_ids: Vec<u64> = self
            .pending_waits
            .iter()
            .filter_map(|(id, wait)| (wait.tab_id == tab_id).then_some(*id))
            .collect();
        for wait_id in wait_ids {
            self.poll_wait(wait_id);
        }
    }

    fn start_wait(&mut self, tab_id: TabId, request: WaitRequest, reply: ReplyTx<ActionOutcome>) {
        if let Err(err) = self.tab(tab_id) {
            let _ = reply.send(Err(err));
            return;
        }
        let wait_id = self.next_wait_id;
        self.next_wait_id = self.next_wait_id.wrapping_add(1);
        let deadline = Instant::now() + Duration::from_millis(u64::from(request.timeout_ms));
        let fallback_step = match request.condition {
            BridgeWaitCondition::NetworkIdle { idle_ms } => {
                Duration::from_millis(u64::from(idle_ms).min(200))
            }
            _ => Duration::from_millis(200),
        };
        let done = Arc::new(AtomicBool::new(false));
        self.pending_waits.insert(
            wait_id,
            PendingWait {
                tab_id,
                request,
                deadline,
                reply,
                in_flight: false,
                done: Arc::clone(&done),
            },
        );

        self.poll_wait(wait_id);

        if self.pending_waits.contains_key(&wait_id) {
            let proxy = self.proxy.clone();
            thread::spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    let now = Instant::now();
                    let sleep_for = deadline.saturating_duration_since(now).min(fallback_step);
                    if !sleep_for.is_zero() {
                        thread::sleep(sleep_for);
                    }
                    if done.load(Ordering::Relaxed) {
                        break;
                    }
                    if proxy
                        .send_event(WryUserEvent::PollWait { wait_id })
                        .is_err()
                    {
                        break;
                    }
                    if Instant::now() >= deadline {
                        break;
                    }
                }
            });
        }
    }

    pub(crate) fn poll_wait(&mut self, wait_id: u64) {
        let Some(wait) = self.pending_waits.get(&wait_id) else {
            return;
        };
        if Instant::now() >= wait.deadline {
            self.finish_wait_timeout(wait_id);
            return;
        }
        if wait.in_flight {
            return;
        }
        let tab_id = wait.tab_id;
        let Some(tab) = self.tabs.get(&tab_id) else {
            if let Some(wait) = self.pending_waits.remove(&wait_id) {
                wait.done.store(true, Ordering::Relaxed);
                let _ = wait.reply.send(Err(BrowserError::TabNotFound { tab_id }));
            }
            return;
        };
        if matches!(
            wait.request.condition,
            BridgeWaitCondition::NavigationComplete
        ) && tab.loading
        {
            return;
        }

        let request = wait.request.clone();
        let revision = tab.revision;
        let proxy = self.proxy.clone();
        if let Some(wait_mut) = self.pending_waits.get_mut(&wait_id) {
            wait_mut.in_flight = true;
        }
        bridge::check_wait_condition_async(
            &tab.webview,
            tab_id,
            revision,
            wait_id,
            &request,
            proxy,
        );
    }

    pub(crate) fn handle_wait_check_result(
        &mut self,
        wait_id: u64,
        result: Result<bool, BrowserError>,
    ) {
        let Some(wait) = self.pending_waits.get_mut(&wait_id) else {
            return;
        };
        wait.in_flight = false;
        match result {
            Ok(true) => {
                if let Some(wait) = self.pending_waits.remove(&wait_id) {
                    wait.done.store(true, Ordering::Relaxed);
                    let _ = wait.reply.send(Ok(ActionOutcome {
                        performed: true,
                        navigation_observed: false,
                        dom_changed: false,
                    }));
                }
            }
            Ok(false) | Err(BrowserError::EngineError { .. }) => {
                if Instant::now() >= wait.deadline {
                    self.finish_wait_timeout(wait_id);
                }
            }
            Err(err) => {
                if let Some(wait) = self.pending_waits.remove(&wait_id) {
                    wait.done.store(true, Ordering::Relaxed);
                    let _ = wait.reply.send(Err(err));
                }
            }
        }
    }

    fn finish_wait_timeout(&mut self, wait_id: u64) {
        if let Some(wait) = self.pending_waits.remove(&wait_id) {
            wait.done.store(true, Ordering::Relaxed);
            let _ = wait.reply.send(Err(BrowserError::Timeout {
                operation: "wait".to_owned(),
                timeout_ms: u64::from(wait.request.timeout_ms),
            }));
        }
    }
}

fn permission_policy(kind: PermissionKind) -> PermissionResponse {
    match kind {
        PermissionKind::ClipboardRead => PermissionResponse::Deny,
        _ => PermissionResponse::Default,
    }
}

fn content_rect(width: f64, height: f64, top_inset: f64) -> Rect {
    Rect {
        position: LogicalPosition::new(0.0, top_inset).into(),
        size: LogicalSize::new(width.max(0.0), (height - top_inset).max(0.0)).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::permission_policy;
    use wry::{PermissionKind, PermissionResponse};

    #[test]
    fn permission_policy_denies_clipboard_read() {
        assert_eq!(
            permission_policy(PermissionKind::ClipboardRead),
            PermissionResponse::Deny
        );
    }

    #[test]
    fn permission_policy_uses_default_for_media_and_other_permissions() {
        let default_kinds = [
            PermissionKind::Camera,
            PermissionKind::Microphone,
            PermissionKind::DisplayCapture,
            PermissionKind::Geolocation,
            PermissionKind::Notifications,
            PermissionKind::Midi,
            PermissionKind::Sensors,
            PermissionKind::MediaKeySystemAccess,
            PermissionKind::LocalFonts,
            PermissionKind::WindowManagement,
            PermissionKind::PointerLock,
            PermissionKind::AutomaticDownloads,
            PermissionKind::FileSystemAccess,
            PermissionKind::Autoplay,
            PermissionKind::Other,
        ];

        for kind in default_kinds {
            assert_eq!(
                permission_policy(kind),
                PermissionResponse::Default,
                "expected Default for {kind}"
            );
            assert_ne!(
                permission_policy(kind),
                PermissionResponse::Allow,
                "must never auto-grant {kind}"
            );
        }
    }
}
