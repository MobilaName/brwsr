//! Typed tab model, lifecycle management, and per-tab serialized command queues.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;

use browser_domain::{BrowserError, DocumentRevision, ElementId, OsRandom, Snapshot, TabId};
use browser_engine::{BrowserEngine, NavigationOutcome, TabState};
use page_bridge::SnapshotRequest;
use snapshot::{ElementRegistry, SnapshotBuilder, SnapshotCache};
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore, TryAcquireError};

use crate::event_bus::{BrowserEvent, EventBus};

/// Default maximum number of concurrent/queued commands per tab.
pub const DEFAULT_TAB_QUEUE_CAPACITY: usize = 32;

#[derive(Debug)]
pub(crate) struct TabQueue {
    pub(crate) semaphore: Arc<Semaphore>,
    pub(crate) gate: Arc<Mutex<()>>,
}

impl TabQueue {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(capacity)),
            gate: Arc::new(Mutex::new(())),
        }
    }

    pub(crate) fn try_reserve(
        &self,
        tab_id: TabId,
    ) -> Result<(OwnedSemaphorePermit, Arc<Mutex<()>>), BrowserError> {
        let permit = match self.semaphore.clone().try_acquire_owned() {
            Ok(permit) => permit,
            Err(TryAcquireError::NoPermits) => {
                return Err(BrowserError::ResourceLimit {
                    limit: "tab_command_queue".to_owned(),
                });
            }
            Err(TryAcquireError::Closed) => {
                return Err(BrowserError::TabNotFound { tab_id });
            }
        };
        Ok((permit, Arc::clone(&self.gate)))
    }

    pub(crate) fn close(&self) {
        self.semaphore.close();
    }
}

#[derive(Debug)]
pub(crate) struct TabEntry {
    pub(crate) state: TabState,
    pub(crate) queue: TabQueue,
}

#[derive(Debug, Default)]
pub(crate) struct TabRegistry {
    pub(crate) tabs: HashMap<TabId, TabEntry>,
    pub(crate) order: Vec<TabId>,
    pub(crate) active_tab: Option<TabId>,
    pub(crate) elements: ElementRegistry,
    pub(crate) snapshot_cache: SnapshotCache,
}

impl TabRegistry {
    pub(crate) fn invalidate_tab_state(&mut self, tab_id: TabId, new_revision: DocumentRevision) {
        self.elements.invalidate_tab(tab_id, new_revision);
        self.snapshot_cache.clear_tab(tab_id);
    }

    pub(crate) fn advance_tab_revision(&mut self, tab_id: TabId, new_revision: DocumentRevision) {
        self.elements.advance_revision(tab_id, new_revision);
    }
    pub(crate) fn snapshot(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
        let entry = self
            .tabs
            .get(&tab_id)
            .ok_or(BrowserError::TabNotFound { tab_id })?;
        let mut state = entry.state.clone();
        state.active = self.active_tab == Some(tab_id);
        Ok(state)
    }

    pub(crate) fn list(&self) -> Vec<TabState> {
        self.order
            .iter()
            .filter_map(|id| self.snapshot(*id).ok())
            .collect()
    }

    pub(crate) fn reserve_tab(
        &self,
        tab_id: TabId,
    ) -> Result<(OwnedSemaphorePermit, Arc<Mutex<()>>), BrowserError> {
        let entry = self
            .tabs
            .get(&tab_id)
            .ok_or(BrowserError::TabNotFound { tab_id })?;
        entry.queue.try_reserve(tab_id)
    }

    pub(crate) fn remove_tab(&mut self, tab_id: TabId) -> Result<Arc<Mutex<()>>, BrowserError> {
        let Some(entry) = self.tabs.remove(&tab_id) else {
            return Err(BrowserError::TabNotFound { tab_id });
        };
        entry.queue.close();
        self.order.retain(|id| *id != tab_id);
        self.elements.remove_tab(tab_id);
        self.snapshot_cache.clear_tab(tab_id);
        if self.active_tab == Some(tab_id) {
            self.active_tab = self.order.last().copied();
        }
        Ok(entry.queue.gate)
    }

    pub(crate) fn sync_tab_from_engine(
        &mut self,
        engine_state: &TabState,
    ) -> Option<browser_domain::DialogInfo> {
        enum SyncAction {
            None,
            InvalidateNavigation,
            AdvanceDomMutation,
        }
        let sync_action = {
            let entry = self.tabs.get(&engine_state.tab_id)?;
            if engine_state.navigation_epoch > entry.state.navigation_epoch {
                SyncAction::InvalidateNavigation
            } else if engine_state.revision > entry.state.revision {
                SyncAction::AdvanceDomMutation
            } else {
                SyncAction::None
            }
        };
        match sync_action {
            SyncAction::InvalidateNavigation => {
                self.invalidate_tab_state(engine_state.tab_id, engine_state.revision);
            }
            SyncAction::AdvanceDomMutation => {
                self.advance_tab_revision(engine_state.tab_id, engine_state.revision);
            }
            SyncAction::None => {}
        }
        let entry = self.tabs.get_mut(&engine_state.tab_id)?;
        let mut opened = None;
        if engine_state.revision >= entry.state.revision
            || engine_state.navigation_epoch > entry.state.navigation_epoch
        {
            if let Some(ref dialog) = engine_state.pending_dialog {
                if entry.state.pending_dialog.as_ref() != Some(dialog) {
                    opened = Some(dialog.clone());
                }
            }
            let active = entry.state.active;
            entry.state = engine_state.clone();
            entry.state.active = active;
        }
        opened
    }

    pub(crate) fn sync_from_engine(
        &mut self,
        engine_tabs: &[TabState],
    ) -> Vec<(TabId, browser_domain::DialogInfo)> {
        let mut opened = Vec::new();
        for engine_state in engine_tabs {
            if let Some(dialog) = self.sync_tab_from_engine(engine_state) {
                opened.push((engine_state.tab_id, dialog));
            }
        }
        opened
    }
}

/// Coordinates tab lifecycle, navigation revisions, and per-tab serialized commands.
pub struct TabManager<E: BrowserEngine> {
    engine: Arc<Mutex<E>>,
    registry: Arc<Mutex<TabRegistry>>,
    event_bus: EventBus,
    queue_capacity: usize,
}

impl<E: BrowserEngine> TabManager<E> {
    /// Creates a new [`TabManager`] with [`DEFAULT_TAB_QUEUE_CAPACITY`] and a default [`EventBus`].
    pub fn new(engine: E) -> Self {
        Self {
            engine: Arc::new(Mutex::new(engine)),
            registry: Arc::new(Mutex::new(TabRegistry::default())),
            event_bus: EventBus::default(),
            queue_capacity: DEFAULT_TAB_QUEUE_CAPACITY,
        }
    }

    /// Creates a new [`TabManager`] with a custom [`EventBus`].
    pub fn with_event_bus(engine: E, event_bus: EventBus) -> Self {
        Self {
            engine: Arc::new(Mutex::new(engine)),
            registry: Arc::new(Mutex::new(TabRegistry::default())),
            event_bus,
            queue_capacity: DEFAULT_TAB_QUEUE_CAPACITY,
        }
    }

    /// Creates a new [`TabManager`] with a custom bounded per-tab queue capacity.
    pub fn with_queue_capacity(engine: E, queue_capacity: usize) -> Result<Self, BrowserError> {
        if queue_capacity == 0 {
            return Err(BrowserError::InvalidArgument {
                message: "tab queue capacity must be greater than zero".to_owned(),
            });
        }
        Ok(Self {
            engine: Arc::new(Mutex::new(engine)),
            registry: Arc::new(Mutex::new(TabRegistry::default())),
            event_bus: EventBus::default(),
            queue_capacity,
        })
    }

    /// Returns a reference to the bounded [`EventBus`].
    pub fn event_bus(&self) -> &EventBus {
        &self.event_bus
    }

    /// Creates a new tab, optionally navigating to `initial_url`, and activates it.
    pub async fn create_tab(&self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
        let mut engine = self.engine.lock().await;
        let state = engine.create_tab(initial_url)?;
        let tab_id = state.tab_id;
        let url = state.url.clone();
        let revision = state.revision;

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
        registry.elements.invalidate_tab(tab_id, revision);

        if let Err(err) = self.event_bus.emit(BrowserEvent::TabCreated {
            tab_id,
            url,
            revision,
        }) {
            let _ = registry.remove_tab(tab_id);
            registry.active_tab = prev_active;
            let _ = engine.close_tab(tab_id);
            return Err(err);
        }

        registry.snapshot(tab_id)
    }

    /// Closes an existing tab and clears all references to it.
    pub async fn close_tab(&self, tab_id: TabId) -> Result<(), BrowserError> {
        let mut engine = self.engine.lock().await;
        let mut registry = self.registry.lock().await;
        if !registry.tabs.contains_key(&tab_id) {
            return Err(BrowserError::TabNotFound { tab_id });
        }
        engine.close_tab(tab_id)?;
        registry.remove_tab(tab_id)?;
        drop(registry);
        drop(engine);

        self.event_bus.emit(BrowserEvent::TabClosed { tab_id })?;
        Ok(())
    }

    /// Switches focus to `tab_id` via its serialized per-tab command queue.
    pub async fn switch_tab(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
        let snapshot = self
            .run_serialized(tab_id, |engine, registry| {
                engine.focus_tab(tab_id)?;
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
        self.run_navigation(
            tab_id,
            |_state| (url.to_owned(), true),
            |engine| engine.navigate(tab_id, url),
        )
        .await
    }

    /// Reloads the current document in `tab_id` via its serialized per-tab command queue.
    pub async fn reload(&self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.run_navigation(
            tab_id,
            |state| (state.url.clone(), true),
            |engine| engine.reload(tab_id),
        )
        .await
    }

    /// Navigates backward in `tab_id`'s session history.
    pub async fn go_back(&self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.run_navigation(
            tab_id,
            |state| (state.url.clone(), state.can_go_back),
            |engine| engine.go_back(tab_id),
        )
        .await
    }

    /// Navigates forward in `tab_id`'s session history.
    pub async fn go_forward(&self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.run_navigation(
            tab_id,
            |state| (state.url.clone(), state.can_go_forward),
            |engine| engine.go_forward(tab_id),
        )
        .await
    }

    async fn run_navigation<P, F>(
        &self,
        tab_id: TabId,
        prepare: P,
        op: F,
    ) -> Result<NavigationOutcome, BrowserError>
    where
        P: FnOnce(&TabState) -> (String, bool),
        F: FnOnce(&mut E) -> Result<NavigationOutcome, BrowserError>,
    {
        self.run_serialized(tab_id, |engine, registry| {
            if !registry.tabs.contains_key(&tab_id) {
                return Err(BrowserError::TabNotFound { tab_id });
            }
            if let Ok(engine_state) = engine.tab_state(tab_id) {
                registry.sync_tab_from_engine(&engine_state);
            }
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
            entry.state.navigation_epoch = entry.state.navigation_epoch.saturating_add(1);
            registry.elements.invalidate_tab(tab_id, next_revision);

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

            let result = op(engine);
            let Some(entry) = registry.tabs.get_mut(&tab_id) else {
                return Err(BrowserError::TabNotFound { tab_id });
            };

            match result {
                Ok(mut outcome) => {
                    entry.state.loading = false;
                    if outcome.navigated {
                        let final_revision = entry.state.revision.max(outcome.revision);
                        entry.state.url = outcome.url.clone();
                        entry.state.title = outcome.title.clone();
                        entry.state.revision = final_revision;
                        outcome.revision = final_revision;
                        if let Ok(engine_state) = engine.tab_state(tab_id) {
                            entry.state.can_go_back = engine_state.can_go_back;
                            entry.state.can_go_forward = engine_state.can_go_forward;
                        }
                        if final_revision != next_revision {
                            registry.elements.invalidate_tab(tab_id, final_revision);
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

    /// Captures a bounded [`Snapshot`] for `tab_id` at its current revision.
    pub async fn capture_snapshot(
        &self,
        tab_id: TabId,
        options: &SnapshotRequest,
    ) -> Result<Snapshot, BrowserError> {
        self.run_serialized(tab_id, |engine, registry| {
            let (revision, still_loading) = {
                let entry = registry
                    .tabs
                    .get(&tab_id)
                    .ok_or(BrowserError::TabNotFound { tab_id })?;
                if entry.state.loading && !entry.state.dom_ready {
                    return Err(BrowserError::NavigationInProgress { tab_id });
                }
                (entry.state.revision, entry.state.loading)
            };
            let raw = engine.capture_snapshot(tab_id, options)?;
            let mut rng = OsRandom;
            let mut snapshot = SnapshotBuilder::default().build(
                tab_id,
                revision,
                raw,
                &mut registry.elements,
                &mut rng,
            )?;
            crate::append_loading_warning(still_loading, &mut snapshot.warnings);
            Ok(snapshot)
        })
        .await
    }

    /// Resolves `element_id` for `(tab_id, expected_revision)`, rejecting stale IDs.
    pub async fn resolve_element(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        expected_revision: DocumentRevision,
    ) -> Result<String, BrowserError> {
        let registry = self.registry.lock().await;
        let entry = registry
            .tabs
            .get(&tab_id)
            .ok_or(BrowserError::TabNotFound { tab_id })?;
        if entry.state.loading {
            return Err(BrowserError::NavigationInProgress { tab_id });
        }
        if entry.state.revision != expected_revision {
            return Err(BrowserError::StaleElement { tab_id, element_id });
        }
        registry
            .elements
            .resolve(tab_id, element_id, expected_revision)
            .map(str::to_owned)
    }

    /// Runs a synchronous configuration closure against the underlying engine.
    pub async fn configure_engine<T, F>(&self, op: F) -> Result<T, BrowserError>
    where
        F: FnOnce(&mut E) -> Result<T, BrowserError>,
    {
        let mut engine = self.engine.lock().await;
        op(&mut engine)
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
        let engine_state = self.engine.lock().await.tab_state(tab_id)?;
        let mut registry = self.registry.lock().await;
        registry.sync_tab_from_engine(&engine_state);
        registry.snapshot(tab_id)
    }

    /// Lists all open tabs in creation order.
    pub async fn list_tabs(&self) -> Result<Vec<TabState>, BrowserError> {
        let engine_tabs = self.engine.lock().await.list_tabs()?;
        let mut registry = self.registry.lock().await;
        registry.sync_from_engine(&engine_tabs);
        Ok(registry.list())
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

    async fn run_serialized<T, F>(&self, tab_id: TabId, op: F) -> Result<T, BrowserError>
    where
        F: FnOnce(&mut E, &mut TabRegistry) -> Result<T, BrowserError>,
    {
        self.run_on_tab(tab_id, || async {
            let mut engine = self.engine.lock().await;
            let mut registry = self.registry.lock().await;
            if !registry.tabs.contains_key(&tab_id) {
                return Err(BrowserError::TabNotFound { tab_id });
            }
            op(&mut engine, &mut registry)
        })
        .await
    }
}
