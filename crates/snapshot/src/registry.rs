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
struct TabRegistry {
    current_revision: DocumentRevision,
    active: HashMap<ElementId, String>,
    stale_set: HashSet<ElementId>,
    stale_order: VecDeque<ElementId>,
}

impl TabRegistry {
    fn new(revision: DocumentRevision) -> Self {
        Self {
            current_revision: revision,
            active: HashMap::new(),
            stale_set: HashSet::new(),
            stale_order: VecDeque::new(),
        }
    }

    fn invalidate_active(&mut self, next_revision: DocumentRevision) {
        self.current_revision = next_revision;
        for (id, _) in self.active.drain() {
            if self.stale_set.insert(id) {
                self.stale_order.push_back(id);
                if self.stale_order.len() > MAX_STALE_IDS_PER_TAB {
                    if let Some(evicted) = self.stale_order.pop_front() {
                        self.stale_set.remove(&evicted);
                    }
                }
            }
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
                tab.invalidate_active(revision);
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
        tab.active.insert(element_id, bridge_id.into());
        Ok(element_id)
    }

    /// Resolves `element_id` for `(tab_id, expected_revision)` back to its
    /// bridge-local identifier.
    pub fn resolve(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        expected_revision: DocumentRevision,
    ) -> Result<&str, BrowserError> {
        let Some(tab) = self.tabs.get(&tab_id) else {
            return Err(BrowserError::ElementNotFound { tab_id, element_id });
        };

        if tab.current_revision != expected_revision {
            return Err(BrowserError::StaleElement { tab_id, element_id });
        }

        if let Some(bridge_id) = tab.active.get(&element_id) {
            return Ok(bridge_id.as_str());
        }

        if tab.stale_set.contains(&element_id) {
            return Err(BrowserError::StaleElement { tab_id, element_id });
        }

        Err(BrowserError::ElementNotFound { tab_id, element_id })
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
