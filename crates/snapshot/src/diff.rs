//! Incremental snapshot diffing and bounded per-tab snapshot caching.

use std::collections::{HashMap, VecDeque};

use browser_domain::{DocumentRevision, ElementId, Snapshot, SnapshotDiff, SnapshotElement, TabId};

/// Default maximum number of sanitized snapshots cached per tab.
pub const DEFAULT_SNAPSHOT_CACHE_CAPACITY: usize = 3;

#[derive(Debug)]
struct CachedSnapshot {
    snapshot: Snapshot,
    include_non_interactive: bool,
}

/// Bounded per-tab LRU cache of sanitized [`Snapshot`]s keyed by
/// `(TabId, DocumentRevision, include_non_interactive)`.
#[derive(Debug)]
pub struct SnapshotCache {
    per_tab_capacity: usize,
    tabs: HashMap<TabId, VecDeque<CachedSnapshot>>,
}

impl Default for SnapshotCache {
    fn default() -> Self {
        Self::new(DEFAULT_SNAPSHOT_CACHE_CAPACITY)
    }
}

impl SnapshotCache {
    /// Creates a cache retaining up to `per_tab_capacity` snapshots per tab
    /// (clamped to at least 1).
    pub fn new(per_tab_capacity: usize) -> Self {
        Self {
            per_tab_capacity: per_tab_capacity.max(1),
            tabs: HashMap::new(),
        }
    }

    /// Inserts or updates a sanitized snapshot for `(snapshot.tab_id, snapshot.document_revision)`.
    pub fn insert(&mut self, snapshot: Snapshot) {
        self.insert_with_mode(snapshot, false);
    }

    /// Inserts or updates a sanitized snapshot keyed by `(tab_id, document_revision, include_non_interactive)`.
    pub fn insert_with_mode(&mut self, snapshot: Snapshot, include_non_interactive: bool) {
        let queue = self.tabs.entry(snapshot.tab_id).or_default();
        if let Some(pos) = queue.iter().position(|entry| {
            entry.snapshot.document_revision == snapshot.document_revision
                && entry.include_non_interactive == include_non_interactive
        }) {
            queue.remove(pos);
        } else if queue.len() >= self.per_tab_capacity {
            queue.pop_front();
        }
        queue.push_back(CachedSnapshot {
            snapshot,
            include_non_interactive,
        });
    }

    /// Looks up a cached snapshot for `(tab_id, revision)`, promoting it as
    /// most-recently-used on hit.
    pub fn get(&mut self, tab_id: TabId, revision: DocumentRevision) -> Option<&Snapshot> {
        self.get_with_mode(tab_id, revision, false)
    }

    /// Looks up a cached snapshot matching `(tab_id, revision, include_non_interactive)`,
    /// promoting it as most-recently-used on hit.
    pub fn get_with_mode(
        &mut self,
        tab_id: TabId,
        revision: DocumentRevision,
        include_non_interactive: bool,
    ) -> Option<&Snapshot> {
        let queue = self.tabs.get_mut(&tab_id)?;
        let pos = queue.iter().position(|entry| {
            entry.snapshot.document_revision == revision
                && entry.include_non_interactive == include_non_interactive
        })?;
        let entry = queue.remove(pos)?;
        queue.push_back(entry);
        queue.back().map(|c| &c.snapshot)
    }

    /// Removes all cached snapshots for `tab_id` (e.g. on navigation or tab close).
    pub fn clear_tab(&mut self, tab_id: TabId) {
        self.tabs.remove(&tab_id);
    }

    /// Returns the number of cached snapshots currently retained for `tab_id`.
    pub fn len_for_tab(&self, tab_id: TabId) -> usize {
        self.tabs.get(&tab_id).map_or(0, VecDeque::len)
    }
}

/// Computes an incremental [`SnapshotDiff`] from `base` to `current`.
///
/// Elements are matched in two passes so re-minted [`ElementId`]s on
/// unchanged elements do not cause false positives:
/// 1. Exact semantic equality (all fields except `element_id`) marks unchanged elements.
/// 2. Remaining elements with matching identity (`element_id`, `(role, name)`,
///    or `(role, text)` for unnamed elements) are reported in `changed`.
/// 3. Remaining `current` elements are `added`; remaining `base` IDs are `removed`.
pub fn diff_snapshots(base: &Snapshot, current: &Snapshot) -> SnapshotDiff {
    let mut base_matched = vec![false; base.elements.len()];
    let mut curr_matched = vec![false; current.elements.len()];

    // Pass 1: exact semantic match (unchanged).
    for (ci, curr_el) in current.elements.iter().enumerate() {
        if let Some(bi) = find_unmatched(&base.elements, &base_matched, |b| semantic_eq(b, curr_el))
        {
            base_matched[bi] = true;
            curr_matched[ci] = true;
        }
    }

    // Pass 2: identity match (changed attributes/state).
    let mut changed = Vec::new();
    for (ci, curr_el) in current.elements.iter().enumerate() {
        if curr_matched[ci] {
            continue;
        }
        if let Some(bi) =
            find_unmatched(&base.elements, &base_matched, |b| same_identity(b, curr_el))
        {
            base_matched[bi] = true;
            curr_matched[ci] = true;
            changed.push(curr_el.clone());
        }
    }

    let added = current
        .elements
        .iter()
        .enumerate()
        .filter(|(ci, _)| !curr_matched[*ci])
        .map(|(_, el)| el.clone())
        .collect();

    let removed: Vec<ElementId> = base
        .elements
        .iter()
        .enumerate()
        .filter(|(bi, _)| !base_matched[*bi])
        .map(|(_, el)| el.element_id)
        .collect();

    SnapshotDiff {
        tab_id: current.tab_id,
        url: current.url.clone(),
        title: current.title.clone(),
        diff_mode: true,
        base_revision: base.document_revision,
        document_revision: current.document_revision,
        added,
        changed,
        removed,
        truncated: current.truncated,
        warnings: current.warnings.clone(),
    }
}

fn find_unmatched<F>(elements: &[SnapshotElement], matched: &[bool], mut pred: F) -> Option<usize>
where
    F: FnMut(&SnapshotElement) -> bool,
{
    elements
        .iter()
        .enumerate()
        .position(|(i, el)| !matched[i] && pred(el))
}

pub(crate) fn semantic_eq(a: &SnapshotElement, b: &SnapshotElement) -> bool {
    a.role == b.role
        && a.name == b.name
        && a.text == b.text
        && a.visible == b.visible
        && a.enabled == b.enabled
        && a.checked == b.checked
        && a.selected == b.selected
        && a.sensitive == b.sensitive
        && a.value == b.value
}

fn same_identity(a: &SnapshotElement, b: &SnapshotElement) -> bool {
    if a.element_id == b.element_id {
        return true;
    }
    if a.role != b.role {
        return false;
    }
    match (&a.name, &b.name) {
        (Some(an), Some(bn)) => an == bn,
        (None, None) => a.text.is_some() && a.text == b.text,
        _ => false,
    }
}
