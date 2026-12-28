use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use browser_domain::{
    BrowserError, DialogResponse, DocumentRevision, ElementId, EngineCapabilities, TabId,
};
use browser_engine::{
    EngineInfo, NavigationOutcome, ScreenshotData, ScreenshotOptions, SelectRequest, TabState,
    WindowSize,
};
use page_bridge::{
    ActionOutcome, BridgeWaitCondition, DragRequest, PressKeyRequest, ScrollRequest, TypeRequest,
    WaitRequest,
};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot, Mutex};

use crate::event_bus::{BrowserEvent, EventBus};
use crate::tab_manager::{TabEntry, TabQueue, TabRegistry};

use super::{EngineCommand, EngineEnvelope, EngineReply};

/// Async, cloneable handle for dispatching typed browser commands to an [`super::EngineActor`].
#[derive(Clone, Debug)]
pub struct BrowserHandle {
    sender: mpsc::Sender<EngineEnvelope>,
    pub(super) registry: Arc<Mutex<TabRegistry>>,
    event_bus: EventBus,
    queue_capacity: usize,
    command_timeout: Duration,
}

impl BrowserHandle {
    /// Constructs a [`BrowserHandle`] from an existing bounded [`EngineEnvelope`] sender.
    pub fn new(
        sender: mpsc::Sender<EngineEnvelope>,
        queue_capacity: usize,
        command_timeout: Duration,
        event_bus: EventBus,
    ) -> Result<Self, BrowserError> {
        if queue_capacity == 0 {
            return Err(BrowserError::InvalidArgument {
                message: "tab queue capacity must be greater than zero".to_owned(),
            });
        }
        if command_timeout.is_zero() {
            return Err(BrowserError::InvalidArgument {
                message: "command timeout must be greater than zero".to_owned(),
            });
        }
        Ok(Self {
            sender,
            registry: Arc::new(Mutex::new(TabRegistry::default())),
            event_bus,
            queue_capacity,
            command_timeout,
        })
    }

    /// Returns a cloned handle with a different default command timeout.
    pub fn with_timeout(&self, command_timeout: Duration) -> Result<Self, BrowserError> {
        if command_timeout.is_zero() {
            return Err(BrowserError::InvalidArgument {
                message: "command timeout must be greater than zero".to_owned(),
            });
        }
        Ok(Self {
            sender: self.sender.clone(),
            registry: Arc::clone(&self.registry),
            event_bus: self.event_bus.clone(),
            queue_capacity: self.queue_capacity,
            command_timeout,
        })
    }

    /// Returns a reference to the bounded [`EventBus`].
    pub fn event_bus(&self) -> &EventBus {
        &self.event_bus
    }

    /// Sends `command` over the bounded channel and awaits the reply up to the default timeout.
    pub async fn send_and_wait(
        &self,
        operation: &'static str,
        command: EngineCommand,
    ) -> Result<EngineReply, BrowserError> {
        self.send_and_wait_with_timeout(operation, command, self.command_timeout)
            .await
    }

    /// Sends `command` over the bounded channel and awaits the reply up to `timeout`.
    pub async fn send_and_wait_with_timeout(
        &self,
        operation: &'static str,
        command: EngineCommand,
        timeout: Duration,
    ) -> Result<EngineReply, BrowserError> {
        if timeout.is_zero() {
            return Err(BrowserError::InvalidArgument {
                message: "command timeout must be greater than zero".to_owned(),
            });
        }

        let (reply_tx, reply_rx) = oneshot::channel();
        let envelope = EngineEnvelope {
            command,
            reply: reply_tx,
        };

        match self.sender.try_send(envelope) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                return Err(BrowserError::ResourceLimit {
                    limit: "engine_command_queue".to_owned(),
                });
            }
            Err(TrySendError::Closed(_)) => {
                return Err(BrowserError::EngineError {
                    detail: "engine actor stopped".to_owned(),
                });
            }
        }

        let timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
        match tokio::time::timeout(timeout, reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(BrowserError::EngineError {
                detail: "engine actor dropped reply".to_owned(),
            }),
            Err(_) => Err(BrowserError::Timeout {
                operation: operation.to_owned(),
                timeout_ms,
            }),
        }
    }

    /// Queries the engine's supported capabilities.
    pub async fn capabilities(&self) -> Result<EngineCapabilities, BrowserError> {
        match self
            .send_and_wait("capabilities", EngineCommand::Capabilities)
            .await?
        {
            EngineReply::Capabilities(caps) => Ok(caps),
            _ => Err(unexpected_reply("capabilities")),
        }
    }

    /// Queries the engine's name and version metadata.
    pub async fn engine_info(&self) -> Result<EngineInfo, BrowserError> {
        match self
            .send_and_wait("engine_info", EngineCommand::EngineInfo)
            .await?
        {
            EngineReply::EngineInfo(info) => Ok(info),
            _ => Err(unexpected_reply("engine_info")),
        }
    }

    /// Creates a new tab, optionally navigating to `initial_url`, and activates it.
    pub async fn create_tab(&self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
        let state = match self
            .send_and_wait(
                "create_tab",
                EngineCommand::CreateTab {
                    initial_url: initial_url.map(str::to_owned),
                },
            )
            .await?
        {
            EngineReply::TabState(state) => state,
            _ => return Err(unexpected_reply("create_tab")),
        };

        let tab_id = state.tab_id;
        let url = state.url.clone();
        let revision = state.revision;

        let snapshot = {
            let mut registry = self.registry.lock().await;
            let prev_active = registry.active_tab;
            registry.tabs.insert(
                tab_id,
                TabEntry {
                    state,
                    queue: TabQueue::new(self.queue_capacity),
                },
            );
            registry.order.push(tab_id);
            registry.active_tab = Some(tab_id);
            registry.invalidate_tab_state(tab_id, revision);

            if let Err(err) = self.event_bus.emit(BrowserEvent::TabCreated {
                tab_id,
                url,
                revision,
            }) {
                let _ = registry.remove_tab(tab_id);
                registry.active_tab = prev_active;
                drop(registry);
                let _ = self
                    .send_and_wait("close_tab", EngineCommand::CloseTab { tab_id })
                    .await;
                return Err(err);
            }

            registry.snapshot(tab_id)?
        };

        Ok(snapshot)
    }

    /// Closes `tab_id`, ensuring no queued or subsequent commands reach the engine actor.
    pub async fn close_tab(&self, tab_id: TabId) -> Result<(), BrowserError> {
        let gate = {
            let mut registry = self.registry.lock().await;
            registry.remove_tab(tab_id)?
        };

        // Wait for any single in-flight command on this tab to finish before closing on the engine.
        let _in_flight_guard = gate.lock().await;

        self.send_and_wait("close_tab", EngineCommand::CloseTab { tab_id })
            .await?;
        self.event_bus.emit(BrowserEvent::TabClosed { tab_id })?;
        Ok(())
    }

    /// Switches focus to `tab_id` via its serialized per-tab command queue.
    pub async fn switch_tab(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
        let snapshot = self
            .run_on_tab(tab_id, || async {
                self.send_and_wait("focus_tab", EngineCommand::FocusTab { tab_id })
                    .await?;
                let mut registry = self.registry.lock().await;
                if !registry.tabs.contains_key(&tab_id) {
                    return Err(BrowserError::TabNotFound { tab_id });
                }
                registry.active_tab = Some(tab_id);
                registry.snapshot(tab_id)
            })
            .await?;

        self.event_bus.emit(BrowserEvent::TabFocused { tab_id })?;
        Ok(snapshot)
    }

    /// Navigates `tab_id` to `url` via its serialized per-tab command queue.
    pub async fn navigate(
        &self,
        tab_id: TabId,
        url: &str,
    ) -> Result<NavigationOutcome, BrowserError> {
        let owned_url = url.to_owned();
        self.run_navigation(
            tab_id,
            "navigate",
            |_| (owned_url.clone(), true),
            EngineCommand::Navigate {
                tab_id,
                url: url.to_owned(),
            },
        )
        .await
    }

    /// Reloads the current document in `tab_id` via its serialized per-tab command queue.
    pub async fn reload(&self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.run_navigation(
            tab_id,
            "reload",
            |state| (state.url.clone(), true),
            EngineCommand::Reload { tab_id },
        )
        .await
    }

    /// Navigates backward in `tab_id`'s session history.
    pub async fn go_back(&self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.run_navigation(
            tab_id,
            "go_back",
            |state| (state.url.clone(), state.can_go_back),
            EngineCommand::GoBack { tab_id },
        )
        .await
    }

    /// Navigates forward in `tab_id`'s session history.
    pub async fn go_forward(&self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.run_navigation(
            tab_id,
            "go_forward",
            |state| (state.url.clone(), state.can_go_forward),
            EngineCommand::GoForward { tab_id },
        )
        .await
    }

    async fn run_navigation<P>(
        &self,
        tab_id: TabId,
        operation: &'static str,
        prepare: P,
        command: EngineCommand,
    ) -> Result<NavigationOutcome, BrowserError>
    where
        P: FnOnce(&TabState) -> (String, bool),
    {
        self.run_on_tab(tab_id, || async {
            if !self.registry.lock().await.tabs.contains_key(&tab_id) {
                return Err(BrowserError::TabNotFound { tab_id });
            }

            if let Ok(EngineReply::TabState(engine_state)) = self
                .send_and_wait("tab_state", EngineCommand::TabState { tab_id })
                .await
            {
                self.registry
                    .lock()
                    .await
                    .sync_tab_from_engine(&engine_state);
            }

            let next_revision = {
                let mut registry = self.registry.lock().await;
                let entry = registry
                    .tabs
                    .get_mut(&tab_id)
                    .ok_or(BrowserError::TabNotFound { tab_id })?;
                let (target_url, will_navigate) = prepare(&entry.state);
                if !will_navigate {
                    return Ok(NavigationOutcome {
                        url: entry.state.url.clone(),
                        title: entry.state.title.clone(),
                        revision: entry.state.revision,
                        navigated: false,
                    });
                }

                let next_revision: DocumentRevision = entry.state.revision.next();
                entry.state.loading = true;
                entry.state.revision = next_revision;
                registry.invalidate_tab_state(tab_id, next_revision);

                if let Err(err) = self.event_bus.emit(BrowserEvent::NavigationStarted {
                    tab_id,
                    url: target_url,
                    revision: next_revision,
                }) {
                    if let Some(entry) = registry.tabs.get_mut(&tab_id) {
                        entry.state.loading = false;
                    }
                    return Err(err);
                }
                next_revision
            };

            let engine_result = self.send_and_wait(operation, command).await;
            let engine_state = match &engine_result {
                Ok(EngineReply::Navigation(outcome)) if outcome.navigated => self
                    .send_and_wait("tab_state", EngineCommand::TabState { tab_id })
                    .await
                    .ok(),
                _ => None,
            };

            let mut registry = self.registry.lock().await;
            let Some(entry) = registry.tabs.get_mut(&tab_id) else {
                return Err(BrowserError::TabNotFound { tab_id });
            };

            match engine_result {
                Ok(EngineReply::Navigation(mut outcome)) => {
                    entry.state.loading = false;
                    if outcome.navigated {
                        let final_revision = entry.state.revision.max(outcome.revision);
                        entry.state.url = outcome.url.clone();
                        entry.state.title = outcome.title.clone();
                        entry.state.revision = final_revision;
                        outcome.revision = final_revision;
                        if let Some(EngineReply::TabState(state)) = engine_state {
                            entry.state.can_go_back = state.can_go_back;
                            entry.state.can_go_forward = state.can_go_forward;
                        }
                        if final_revision != next_revision {
                            registry.invalidate_tab_state(tab_id, final_revision);
                        }
                        self.event_bus.emit(BrowserEvent::NavigationCompleted {
                            tab_id,
                            url: outcome.url.clone(),
                            title: outcome.title.clone(),
                            revision: final_revision,
                        })?;
                    }
                    Ok(outcome)
                }
                Ok(_) => {
                    entry.state.loading = false;
                    Err(unexpected_reply(operation))
                }
                Err(err) => {
                    entry.state.loading = false;
                    let _ = self.event_bus.emit(BrowserEvent::NavigationFailed {
                        tab_id,
                        revision: next_revision,
                        error_code: err.error_code().to_owned(),
                    });
                    Err(err)
                }
            }
        })
        .await
    }

    async fn send_action(
        &self,
        operation: &'static str,
        command: EngineCommand,
    ) -> Result<ActionOutcome, BrowserError> {
        match self.send_and_wait(operation, command).await? {
            EngineReply::Action(outcome) => Ok(outcome),
            _ => Err(unexpected_reply(operation)),
        }
    }

    async fn resolve_and_send_action<F>(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        expected_revision: DocumentRevision,
        operation: &'static str,
        build_command: F,
    ) -> Result<ActionOutcome, BrowserError>
    where
        F: FnOnce(String) -> EngineCommand,
    {
        self.run_on_tab(tab_id, || async move {
            let bridge_id = {
                let registry = self.registry.lock().await;
                Self::resolve_element_locked(&registry, tab_id, element_id, expected_revision)?
            };
            self.send_action(operation, build_command(bridge_id)).await
        })
        .await
    }

    /// Clicks an element in `tab_id` after verifying `expected_revision`.
    pub async fn click(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        expected_revision: DocumentRevision,
    ) -> Result<ActionOutcome, BrowserError> {
        self.resolve_and_send_action(
            tab_id,
            element_id,
            expected_revision,
            "click",
            |bridge_id| EngineCommand::Click {
                tab_id,
                element_id: bridge_id,
            },
        )
        .await
    }

    /// Hovers over an element in `tab_id` after verifying `expected_revision`.
    pub async fn hover(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        expected_revision: DocumentRevision,
    ) -> Result<ActionOutcome, BrowserError> {
        self.resolve_and_send_action(
            tab_id,
            element_id,
            expected_revision,
            "hover",
            |bridge_id| EngineCommand::Hover {
                tab_id,
                element_id: bridge_id,
            },
        )
        .await
    }

    /// Drags `source_element_id` onto `target_element_id` or by `delta_x`/`delta_y` after verifying `expected_revision`.
    pub async fn drag(
        &self,
        tab_id: TabId,
        source_element_id: ElementId,
        target_element_id: Option<ElementId>,
        expected_revision: DocumentRevision,
        mut request: DragRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.run_on_tab(tab_id, || async move {
            let (source_bridge_id, target_bridge_id) = {
                let registry = self.registry.lock().await;
                let src = Self::resolve_element_locked(
                    &registry,
                    tab_id,
                    source_element_id,
                    expected_revision,
                )?;
                let dst = target_element_id
                    .map(|id| {
                        Self::resolve_element_locked(&registry, tab_id, id, expected_revision)
                    })
                    .transpose()?;
                (src, dst)
            };
            request.source_element_id = source_bridge_id;
            request.target_element_id = target_bridge_id;
            request.validate()?;
            self.send_action("drag", EngineCommand::Drag { tab_id, request })
                .await
        })
        .await
    }

    /// Types text into an element in `tab_id` after verifying `expected_revision`.
    pub async fn type_text(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        expected_revision: DocumentRevision,
        mut request: TypeRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.resolve_and_send_action(
            tab_id,
            element_id,
            expected_revision,
            "type_text",
            |bridge_id| {
                request.element_id = bridge_id;
                EngineCommand::TypeText { tab_id, request }
            },
        )
        .await
    }

    /// Presses a key or modifier chord in `tab_id` after verifying `expected_revision`.
    ///
    /// When `element_id` is `Some`, the element is resolved and focused first;
    /// when `None`, the currently focused element in `tab_id` receives the key events.
    pub async fn press_key(
        &self,
        tab_id: TabId,
        element_id: Option<ElementId>,
        expected_revision: DocumentRevision,
        mut request: PressKeyRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        if let Some(el_id) = element_id {
            return self
                .resolve_and_send_action(
                    tab_id,
                    el_id,
                    expected_revision,
                    "press_key",
                    |bridge_id| {
                        request.element_id = Some(bridge_id);
                        EngineCommand::PressKey { tab_id, request }
                    },
                )
                .await;
        }

        request.element_id = None;
        self.run_on_tab(tab_id, || async move {
            {
                let registry = self.registry.lock().await;
                let entry = registry
                    .tabs
                    .get(&tab_id)
                    .ok_or(BrowserError::TabNotFound { tab_id })?;
                if entry.state.loading {
                    return Err(BrowserError::NavigationInProgress { tab_id });
                }
                if entry.state.revision != expected_revision {
                    let sentinel = ElementId::parse("el_0000000000000000")?;
                    return Err(BrowserError::StaleElement {
                        tab_id,
                        element_id: sentinel,
                    });
                }
            }
            self.send_action("press_key", EngineCommand::PressKey { tab_id, request })
                .await
        })
        .await
    }

    /// Scrolls `tab_id` via its serialized per-tab command queue.
    pub async fn scroll(
        &self,
        tab_id: TabId,
        request: ScrollRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.run_on_tab(tab_id, || async move {
            self.send_action("scroll", EngineCommand::Scroll { tab_id, request })
                .await
        })
        .await
    }

    /// Selects an option in a `<select>` or listbox element in `tab_id`.
    pub async fn select(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        expected_revision: DocumentRevision,
        mut request: SelectRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        request.validate()?;
        self.resolve_and_send_action(
            tab_id,
            element_id,
            expected_revision,
            "select",
            |bridge_id| {
                request.element_id = bridge_id;
                EngineCommand::Select { tab_id, request }
            },
        )
        .await
    }

    /// Waits for a page condition in `tab_id` up to a bounded timeout.
    pub async fn wait(
        &self,
        tab_id: TabId,
        request: WaitRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.run_on_tab(tab_id, || async move {
            self.send_action("wait", EngineCommand::Wait { tab_id, request })
                .await
        })
        .await
    }

    async fn wait_for_element(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        timeout_ms: u32,
        build_condition: impl FnOnce(String) -> BridgeWaitCondition,
    ) -> Result<ActionOutcome, BrowserError> {
        self.run_on_tab(tab_id, || async move {
            let bridge_id = {
                let registry = self.registry.lock().await;
                let revision = registry
                    .tabs
                    .get(&tab_id)
                    .ok_or(BrowserError::TabNotFound { tab_id })?
                    .state
                    .revision;
                Self::resolve_element_locked(&registry, tab_id, element_id, revision)?
            };
            self.send_action(
                "wait",
                EngineCommand::Wait {
                    tab_id,
                    request: WaitRequest {
                        condition: build_condition(bridge_id),
                        timeout_ms,
                    },
                },
            )
            .await
        })
        .await
    }

    /// Waits for `element_id` to become visible in `tab_id`, resolving the opaque ID on the tab queue.
    pub async fn wait_element_visible(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        timeout_ms: u32,
    ) -> Result<ActionOutcome, BrowserError> {
        self.wait_for_element(tab_id, element_id, timeout_ms, |bridge_id| {
            BridgeWaitCondition::ElementVisible {
                element_id: bridge_id,
            }
        })
        .await
    }

    /// Waits for `element_id` to become enabled in `tab_id`, resolving the opaque ID on the tab queue.
    pub async fn wait_element_enabled(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        timeout_ms: u32,
    ) -> Result<ActionOutcome, BrowserError> {
        self.wait_for_element(tab_id, element_id, timeout_ms, |bridge_id| {
            BridgeWaitCondition::ElementEnabled {
                element_id: bridge_id,
            }
        })
        .await
    }

    /// Captures a bounded screenshot of `tab_id`, optionally cropped to
    /// `element_id` (validated against `expected_revision`), `full_page`, or
    /// `annotate` (Set-of-Mark visual grounding).
    pub async fn capture_screenshot(
        &self,
        tab_id: TabId,
        element_id: Option<ElementId>,
        expected_revision: Option<DocumentRevision>,
        mut options: ScreenshotOptions,
    ) -> Result<ScreenshotData, BrowserError> {
        let target = match (element_id, expected_revision) {
            (Some(_), _) if options.full_page => {
                return Err(BrowserError::InvalidArgument {
                    message: "element_id and full_page are mutually exclusive".to_owned(),
                });
            }
            (Some(el_id), Some(rev)) => Some((el_id, rev)),
            (Some(_), None) => {
                return Err(BrowserError::InvalidArgument {
                    message: "expected_revision is required when element_id is provided".to_owned(),
                });
            }
            (None, _) => None,
        };
        if let Some((el_id, rev)) = target {
            options.element_id = Some(el_id.to_string());
            options.expected_revision = Some(rev);
        } else {
            options.element_id = None;
            options.expected_revision = None;
        }
        options.validate()?;

        self.run_on_tab(tab_id, || async move {
            if let Some((el_id, rev)) = target {
                let bridge_id = {
                    let registry = self.registry.lock().await;
                    Self::resolve_element_locked(&registry, tab_id, el_id, rev)?
                };
                options.element_id = Some(bridge_id);
                options.expected_revision = Some(rev);
            } else if options.annotate {
                let (revision, targets) = self.prepare_annotation_targets(tab_id).await?;
                options.expected_revision = Some(revision);
                options.annotate_targets = targets;
            }
            match self
                .send_and_wait(
                    "capture_screenshot",
                    EngineCommand::CaptureScreenshot { tab_id, options },
                )
                .await?
            {
                EngineReply::Screenshot(data) => Ok(data),
                _ => Err(unexpected_reply("capture_screenshot")),
            }
        })
        .await
    }

    async fn prepare_annotation_targets(
        &self,
        tab_id: TabId,
    ) -> Result<
        (
            DocumentRevision,
            Vec<browser_engine::ScreenshotAnnotationTarget>,
        ),
        BrowserError,
    > {
        use browser_domain::{OsRandom, SnapshotLimits};
        use page_bridge::SnapshotRequest;
        use snapshot::SnapshotBuilder;

        let (revision, cached_snap) = {
            let mut registry = self.registry.lock().await;
            let entry = registry
                .tabs
                .get(&tab_id)
                .ok_or(BrowserError::TabNotFound { tab_id })?;
            if entry.state.loading {
                return Err(BrowserError::NavigationInProgress { tab_id });
            }
            let rev = entry.state.revision;
            let has_active = registry.elements.current_revision(tab_id) == Some(rev)
                && registry.elements.active_count(tab_id) > 0;
            let cached = if has_active {
                registry
                    .snapshot_cache
                    .get_with_mode(tab_id, rev, false)
                    .cloned()
            } else {
                None
            };
            (rev, cached)
        };

        let snapshot = if let Some(snap) = cached_snap {
            snap
        } else {
            let limits = SnapshotLimits::default();
            let raw = match self
                .send_and_wait(
                    "capture_snapshot",
                    EngineCommand::CaptureSnapshot {
                        tab_id,
                        options: SnapshotRequest {
                            include_non_interactive: false,
                            max_elements: limits.max_elements,
                            max_text_len: limits.max_text_chars,
                            max_depth: 32,
                            root_element_id: None,
                            viewport_only: false,
                        },
                    },
                )
                .await?
            {
                EngineReply::Snapshot(raw) => raw,
                _ => return Err(unexpected_reply("capture_snapshot")),
            };

            let mut registry = self.registry.lock().await;
            let entry = registry
                .tabs
                .get(&tab_id)
                .ok_or(BrowserError::TabNotFound { tab_id })?;
            if entry.state.revision != revision {
                return Err(BrowserError::NavigationInProgress { tab_id });
            }
            let base_opt = registry
                .snapshot_cache
                .get_with_mode(tab_id, revision, true)
                .cloned();
            let mut rng = OsRandom;
            let snap = SnapshotBuilder::new(limits).build_with_baseline(
                tab_id,
                revision,
                raw,
                &mut registry.elements,
                &mut rng,
                base_opt.as_ref(),
            )?;
            registry
                .snapshot_cache
                .insert_with_mode(snap.clone(), false);
            snap
        };

        let registry = self.registry.lock().await;
        let targets = snapshot
            .elements
            .iter()
            .filter(|el| el.visible)
            .filter_map(|el| {
                registry
                    .elements
                    .resolve(tab_id, el.element_id, revision)
                    .ok()
                    .map(|bridge_id| browser_engine::ScreenshotAnnotationTarget {
                        element_id: el.element_id.to_string(),
                        bridge_id: bridge_id.to_owned(),
                        role: el.role.clone(),
                        name: el.name.clone(),
                    })
            })
            .collect();
        Ok((revision, targets))
    }

    /// Resizes the host browser window to the requested logical dimensions.
    pub async fn resize_window(&self, width: u32, height: u32) -> Result<WindowSize, BrowserError> {
        match self
            .send_and_wait(
                "resize_window",
                EngineCommand::ResizeWindow { width, height },
            )
            .await?
        {
            EngineReply::WindowSize(size) => Ok(size),
            _ => Err(unexpected_reply("resize_window")),
        }
    }

    /// Resolves an active native JavaScript dialog on `tab_id`.
    ///
    /// Intentionally bypasses `run_on_tab` so a dialog opened synchronously by an
    /// in-flight interaction (such as `click` or `navigate`) can be resolved
    /// without deadlocking the per-tab command queue.
    pub async fn respond_dialog(
        &self,
        tab_id: TabId,
        response: DialogResponse,
    ) -> Result<(), BrowserError> {
        if !self.registry.lock().await.tabs.contains_key(&tab_id) {
            return Err(BrowserError::TabNotFound { tab_id });
        }
        match self
            .send_and_wait(
                "respond_dialog",
                EngineCommand::RespondDialog { tab_id, response },
            )
            .await?
        {
            EngineReply::Unit => {
                let mut registry = self.registry.lock().await;
                if let Some(entry) = registry.tabs.get_mut(&tab_id) {
                    entry.state.pending_dialog = None;
                }
                Ok(())
            }
            _ => Err(unexpected_reply("respond_dialog")),
        }
    }

    /// Returns the currently active tab identifier, if any.
    pub async fn active_tab(&self) -> Option<TabId> {
        self.registry.lock().await.active_tab
    }

    /// Returns the current state of `tab_id`.
    pub async fn tab_state(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
        if !self.registry.lock().await.tabs.contains_key(&tab_id) {
            return Err(BrowserError::TabNotFound { tab_id });
        }
        match self
            .send_and_wait("tab_state", EngineCommand::TabState { tab_id })
            .await?
        {
            EngineReply::TabState(engine_state) => {
                let (opened, snapshot) = {
                    let mut registry = self.registry.lock().await;
                    let opened = registry.sync_tab_from_engine(&engine_state);
                    (opened, registry.snapshot(tab_id)?)
                };
                if let Some(dialog) = opened {
                    let _ = self
                        .event_bus
                        .emit(BrowserEvent::DialogOpened { tab_id, dialog });
                }
                Ok(snapshot)
            }
            _ => Err(unexpected_reply("tab_state")),
        }
    }

    /// Lists all open tabs in creation order.
    pub async fn list_tabs(&self) -> Result<Vec<TabState>, BrowserError> {
        match self
            .send_and_wait("list_tabs", EngineCommand::ListTabs)
            .await?
        {
            EngineReply::TabList(engine_tabs) => {
                let (opened, list) = {
                    let mut registry = self.registry.lock().await;
                    let opened = registry.sync_from_engine(&engine_tabs);
                    (opened, registry.list())
                };
                for (tab_id, dialog) in opened {
                    let _ = self
                        .event_bus
                        .emit(BrowserEvent::DialogOpened { tab_id, dialog });
                }
                Ok(list)
            }
            _ => Err(unexpected_reply("list_tabs")),
        }
    }

    /// Executes an async operation serialized on `tab_id`'s per-tab command queue.
    pub async fn run_on_tab<T, F, Fut>(&self, tab_id: TabId, op: F) -> Result<T, BrowserError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, BrowserError>>,
    {
        let (_permit, gate) = self.registry.lock().await.reserve_tab(tab_id)?;
        let _tab_guard = gate.lock().await;
        if !self.registry.lock().await.tabs.contains_key(&tab_id) {
            return Err(BrowserError::TabNotFound { tab_id });
        }
        op().await
    }
}

pub(super) fn unexpected_reply(operation: &'static str) -> BrowserError {
    BrowserError::EngineError {
        detail: format!("unexpected reply for {operation}"),
    }
}
