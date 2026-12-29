//! Tab- and revision-scoped opaque element registry.
//!
//! Maps opaque [`ElementId`] handles exposed to MCP clients to bridge-local
//! element identifiers, invalidating prior IDs whenever a tab's
//! [`DocumentRevision`] advances or a fresh snapshot replaces the active set.

use std::collections::{HashMap, HashSet, VecDeque};

use browser_domain::{BrowserError, DocumentRevision, ElementId, RandomSource, TabId};

/// Upper bound on retained stale [`ElementId`]s per tab so repeated
/// navigations cannot cause unbounded memory growth.
const MAX_STALE_IDS_PER_TAB: usize = 4_096;

#[derive(Debug)]
struct RegisteredElement {
    bridge_id: String,
    frame_id: Option<String>,
}

#[derive(Debug)]
struct TabRegistry {
    current_revision: DocumentRevision,
    active: HashMap<ElementId, RegisteredElement>,
    preserved_candidates: HashMap<String, ElementId>,
    preserved_ids: HashSet<ElementId>,
    stale_set: HashSet<ElementId>,
    stale_order: VecDeque<ElementId>,
}

impl TabRegistry {
    fn new(revision: DocumentRevision) -> Self {
        Self {
            current_revision: revision,
            active: HashMap::new(),
            preserved_candidates: HashMap::new(),
            preserved_ids: HashSet::new(),
            stale_set: HashSet::new(),
            stale_order: VecDeque::new(),
        }
    }

    fn push_stale(&mut self, id: ElementId) {
        if self.stale_set.insert(id) {
            self.stale_order.push_back(id);
            if self.stale_order.len() > MAX_STALE_IDS_PER_TAB {
                if let Some(evicted) = self.stale_order.pop_front() {
                    self.stale_set.remove(&evicted);
                }
            }
        }
    }

    fn flush_unclaimed_preserved(&mut self) {
        self.preserved_candidates.clear();
        let unclaimed: Vec<ElementId> = self.preserved_ids.drain().collect();
        for id in unclaimed {
            self.push_stale(id);
        }
    }

    fn invalidate_active(&mut self, next_revision: DocumentRevision) {
        self.current_revision = next_revision;
        self.flush_unclaimed_preserved();
        let drained: Vec<ElementId> = self.active.drain().map(|(id, _)| id).collect();
        for id in drained {
            self.push_stale(id);
        }
    }

    fn advance_revision(&mut self, next_revision: DocumentRevision) {
        if next_revision > self.current_revision {
            self.current_revision = next_revision;
        }
    }

    fn begin_snapshot(&mut self, next_revision: DocumentRevision) {
        self.current_revision = next_revision;
        self.flush_unclaimed_preserved();
        let drained: Vec<(ElementId, RegisteredElement)> = self.active.drain().collect();
        for (id, entry) in drained {
            self.preserved_candidates
                .entry(entry.bridge_id)
                .or_insert(id);
            self.preserved_ids.insert(id);
        }
    }

    fn invalidate_frame(&mut self, frame_id: &str) {
        let matching: Vec<ElementId> = self
            .active
            .iter()
            .filter_map(|(id, entry)| (entry.frame_id.as_deref() == Some(frame_id)).then_some(*id))
            .collect();
        for id in matching {
            self.active.remove(&id);
            self.preserved_ids.remove(&id);
            self.preserved_candidates
                .retain(|_, candidate| *candidate != id);
            self.push_stale(id);
        }
    }
}

/// In-memory registry binding opaque [`ElementId`]s to `(TabId, DocumentRevision)`.
#[derive(Debug, Default)]
pub struct ElementRegistry {
    tabs: HashMap<TabId, TabRegistry>,
}

impl ElementRegistry {
    /// Creates an empty element registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Invalidates all active element IDs for `tab_id` and advances its
    /// tracked revision to `new_revision`.
    pub fn invalidate_tab(&mut self, tab_id: TabId, new_revision: DocumentRevision) {
        match self.tabs.get_mut(&tab_id) {
            Some(tab) => tab.invalidate_active(new_revision),
            None => {
                self.tabs.insert(tab_id, TabRegistry::new(new_revision));
            }
        }
    }

    /// Advances `tab_id`'s tracked revision to `new_revision` without
    /// invalidating active element IDs (used for non-navigation DOM-mutation
    /// revision bumps).
    pub fn advance_revision(&mut self, tab_id: TabId, new_revision: DocumentRevision) {
        match self.tabs.get_mut(&tab_id) {
            Some(tab) => tab.advance_revision(new_revision),
            None => {
                self.tabs.insert(tab_id, TabRegistry::new(new_revision));
            }
        }
    }

    /// Invalidates all active element IDs belonging to `frame_id` in `tab_id`
    /// without bumping the tab's main document revision.
    pub fn invalidate_frame(&mut self, tab_id: TabId, frame_id: &str) {
        if let Some(tab) = self.tabs.get_mut(&tab_id) {
            tab.invalidate_frame(frame_id);
        }
    }
    /// Prepares `tab_id` for a fresh snapshot at `revision`, invalidating any
    /// previously active elements for that tab.
    pub fn begin_snapshot(
        &mut self,
        tab_id: TabId,
        revision: DocumentRevision,
    ) -> Result<(), BrowserError> {
        match self.tabs.get_mut(&tab_id) {
            Some(tab) if revision < tab.current_revision => Err(BrowserError::InvalidArgument {
                message: format!(
                    "snapshot revision {} precedes current revision {} for tab {}",
                    revision.value(),
                    tab.current_revision.value(),
                    tab_id
                ),
            }),
            Some(tab) => {
                tab.begin_snapshot(revision);
                Ok(())
            }
            None => {
                self.tabs.insert(tab_id, TabRegistry::new(revision));
                Ok(())
            }
        }
    }

    /// Mints a fresh opaque [`ElementId`] for `bridge_id` scoped to `(tab_id, revision)`.
    ///
    /// If `revision` is newer than the tab's currently tracked revision, prior
    /// active IDs for `tab_id` are invalidated as stale.
    pub fn register(
        &mut self,
        tab_id: TabId,
        revision: DocumentRevision,
        bridge_id: impl Into<String>,
        rng: &mut dyn RandomSource,
    ) -> Result<ElementId, BrowserError> {
        self.register_in_frame(tab_id, revision, bridge_id, None::<String>, rng)
    }

    /// Mints a fresh opaque [`ElementId`] for `bridge_id` scoped to
    /// `(tab_id, revision)` and an optional internal `frame_id`.
    pub fn register_in_frame(
        &mut self,
        tab_id: TabId,
        revision: DocumentRevision,
        bridge_id: impl Into<String>,
        frame_id: Option<impl Into<String>>,
        rng: &mut dyn RandomSource,
    ) -> Result<ElementId, BrowserError> {
        let tab = self
            .tabs
            .entry(tab_id)
            .or_insert_with(|| TabRegistry::new(revision));

        if revision < tab.current_revision {
            return Err(BrowserError::InvalidArgument {
                message: format!(
                    "cannot register element for superseded revision {} (current {})",
                    revision.value(),
                    tab.current_revision.value()
                ),
            });
        }
        if revision > tab.current_revision {
            tab.invalidate_active(revision);
        }

        let mut element_id = ElementId::generate(rng);
        while tab.active.contains_key(&element_id) || tab.stale_set.contains(&element_id) {
            element_id = ElementId::generate(rng);
        }
        tab.active.insert(
            element_id,
            RegisteredElement {
                bridge_id: bridge_id.into(),
                frame_id: frame_id.map(Into::into),
            },
        );
        Ok(element_id)
    }

    /// Claims a previously active [`ElementId`] for `(tab_id, bridge_id)`
    /// captured at the start of the current snapshot, if one exists.
    pub fn take_preserved_id(&mut self, tab_id: TabId, bridge_id: &str) -> Option<ElementId> {
        self.tabs
            .get_mut(&tab_id)
            .and_then(|tab| tab.preserved_candidates.remove(bridge_id))
    }

    /// Marks any unclaimed preserved candidates from the current snapshot as stale.
    pub fn finish_snapshot(&mut self, tab_id: TabId) {
        if let Some(tab) = self.tabs.get_mut(&tab_id) {
            tab.flush_unclaimed_preserved();
        }
    }

    /// Re-activates a previously issued `element_id` for `(tab_id, revision)`
    /// with its latest `bridge_id` and `frame_id` so unchanged elements remain
    /// valid across incremental diff snapshots.
    pub fn reregister_preserved(
        &mut self,
        tab_id: TabId,
        revision: DocumentRevision,
        element_id: ElementId,
        bridge_id: impl Into<String>,
        frame_id: Option<impl Into<String>>,
    ) -> Result<(), BrowserError> {
        let tab = self
            .tabs
            .entry(tab_id)
            .or_insert_with(|| TabRegistry::new(revision));
        if revision != tab.current_revision {
            return Err(BrowserError::InvalidArgument {
                message: format!(
                    "cannot preserve element for revision {} (current {})",
                    revision.value(),
                    tab.current_revision.value()
                ),
            });
        }
        tab.preserved_ids.remove(&element_id);
        tab.stale_set.remove(&element_id);
        tab.active.insert(
            element_id,
            RegisteredElement {
                bridge_id: bridge_id.into(),
                frame_id: frame_id.map(Into::into),
            },
        );
        Ok(())
    }

    fn resolve_entry(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        expected_revision: DocumentRevision,
    ) -> Result<&RegisteredElement, BrowserError> {
        let Some(tab) = self.tabs.get(&tab_id) else {
            return Err(BrowserError::ElementNotFound { tab_id, element_id });
        };

        if tab.current_revision != expected_revision {
            return Err(BrowserError::StaleElement { tab_id, element_id });
        }

        if let Some(entry) = tab.active.get(&element_id) {
            return Ok(entry);
        }

        if tab.stale_set.contains(&element_id) || tab.preserved_ids.contains(&element_id) {
            return Err(BrowserError::StaleElement { tab_id, element_id });
        }

        Err(BrowserError::ElementNotFound { tab_id, element_id })
    }

    /// Resolves `element_id` for `(tab_id, expected_revision)` back to its
    /// bridge-local identifier.
    pub fn resolve(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        expected_revision: DocumentRevision,
    ) -> Result<&str, BrowserError> {
        self.resolve_entry(tab_id, element_id, expected_revision)
            .map(|entry| entry.bridge_id.as_str())
    }

    /// Resolves the optional internal frame identifier associated with
    /// `element_id` for `(tab_id, expected_revision)`.
    pub fn resolve_frame(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        expected_revision: DocumentRevision,
    ) -> Result<Option<&str>, BrowserError> {
        self.resolve_entry(tab_id, element_id, expected_revision)
            .map(|entry| entry.frame_id.as_deref())
    }

    /// Removes all active and stale state for `tab_id` (e.g. on tab close).
    pub fn remove_tab(&mut self, tab_id: TabId) {
        self.tabs.remove(&tab_id);
    }

    /// Returns the current [`DocumentRevision`] tracked for `tab_id`, if any.
    pub fn current_revision(&self, tab_id: TabId) -> Option<DocumentRevision> {
        self.tabs.get(&tab_id).map(|tab| tab.current_revision)
    }

    /// Returns the number of active elements currently registered for `tab_id`.
    pub fn active_count(&self, tab_id: TabId) -> usize {
        self.tabs.get(&tab_id).map_or(0, |tab| tab.active.len())
    }
}
