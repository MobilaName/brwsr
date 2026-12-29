use browser_domain::{BrowserError, DocumentRevision, ElementId, TabId};
use browser_engine::SelectRequest;
use page_bridge::{
    ActionOutcome, BridgeWaitCondition, DragRequest, PressKeyRequest, ScrollRequest, TypeRequest,
    WaitRequest,
};

use crate::tab_manager::TabRegistry;

use super::handle::unexpected_reply;
use super::{BrowserHandle, EngineCommand, EngineReply};

impl BrowserHandle {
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
            self.sync_tab_state(tab_id).await;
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
            self.sync_tab_state(tab_id).await;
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

    fn ensure_tab_revision_locked(
        registry: &TabRegistry,
        tab_id: TabId,
        expected_revision: DocumentRevision,
    ) -> Result<(), BrowserError> {
        let entry = registry
            .tabs
            .get(&tab_id)
            .ok_or(BrowserError::TabNotFound { tab_id })?;
        if entry.state.revision != expected_revision {
            let sentinel = ElementId::parse("el_0000000000000000")?;
            return Err(BrowserError::StaleElement {
                tab_id,
                element_id: sentinel,
            });
        }
        if entry.state.loading {
            return Err(BrowserError::NavigationInProgress { tab_id });
        }
        Ok(())
    }

    /// Verifies that `tab_id` exists, is not currently loading, and matches `expected_revision`.
    pub async fn ensure_tab_revision(
        &self,
        tab_id: TabId,
        expected_revision: DocumentRevision,
    ) -> Result<(), BrowserError> {
        let registry = self.registry.lock().await;
        Self::ensure_tab_revision_locked(&registry, tab_id, expected_revision)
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
            self.sync_tab_state(tab_id).await;
            {
                let registry = self.registry.lock().await;
                Self::ensure_tab_revision_locked(&registry, tab_id, expected_revision)?;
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

    /// Attaches host-authorized local files to an `<input type="file">` element in `tab_id`
    /// after verifying `expected_revision`.
    pub async fn upload_files(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        expected_revision: DocumentRevision,
        paths: Vec<String>,
    ) -> Result<ActionOutcome, BrowserError> {
        self.resolve_and_send_action(
            tab_id,
            element_id,
            expected_revision,
            "upload_files",
            |bridge_id| EngineCommand::UploadFiles {
                tab_id,
                element_id: bridge_id,
                paths,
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
            self.sync_tab_state(tab_id).await;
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
}
