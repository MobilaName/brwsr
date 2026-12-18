//! Document revisions and the tab-scoped element handles bound to them.

use crate::ids::{ElementId, TabId};

/// Monotonic revision of a tab's document.
///
/// The first document a tab shows is revision `1`; every navigation or
/// document replacement (see ARCHITECTURE.md revision lifecycle) advances
/// it. Element IDs minted for an older revision must be treated as stale,
/// so callers compare a handle's revision against the tab's current one.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct DocumentRevision(u64);

impl DocumentRevision {
    /// The first revision of any tab's document.
    pub const FIRST: DocumentRevision = DocumentRevision(1);

    /// The initial (first) revision.
    pub fn first() -> Self {
        Self::FIRST
    }

    /// The revision that follows this one.
    pub fn next(self) -> Self {
        // u64 overflow is unreachable in practice: one increment per
        // navigation, far beyond any realistic navigation count. Even at
        // wraparound the type stays total (wraps) instead of panicking.
        DocumentRevision(self.0.wrapping_add(1))
    }

    /// The raw revision number, as sent in `document_revision` responses.
    pub fn value(self) -> u64 {
        self.0
    }
}

impl From<DocumentRevision> for u64 {
    fn from(revision: DocumentRevision) -> u64 {
        revision.value()
    }
}

/// An [`ElementId`] bound to the tab and document revision it belongs to.
///
/// This is the unit the snapshot registry hands out and later validates:
/// an interaction quoting this handle is stale once the tab's current
/// revision differs from `revision`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ElementHandle {
    /// Tab the element was discovered in.
    pub tab_id: TabId,
    /// Opaque element ID, scoped to this revision of this tab.
    pub element_id: ElementId,
    /// Document revision the element ID is valid for.
    pub revision: DocumentRevision,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_revision_is_one() {
        assert_eq!(DocumentRevision::first().value(), 1);
        assert_eq!(DocumentRevision::FIRST.value(), 1);
    }

    #[test]
    fn next_increments_by_one_from_first() {
        let first = DocumentRevision::first();
        let second = first.next();
        assert_eq!(second.value(), 2);
        assert_eq!(second.next().value(), 3);
    }

    #[test]
    fn revisions_are_ordered() {
        let first = DocumentRevision::first();
        assert!(first < first.next());
        assert!(first.next().next() > first.next());
    }

    #[test]
    fn element_handle_binds_tab_element_and_revision() {
        let tab_id = TabId::parse("tab_0123456789abcdef").expect("valid tab");
        let element_id = ElementId::parse("el_ffffffffffffffff").expect("valid element");
        let revision = DocumentRevision::first().next();

        let handle = ElementHandle {
            tab_id,
            element_id,
            revision,
        };

        assert_eq!(handle.tab_id, tab_id);
        assert_eq!(handle.element_id, element_id);
        assert_eq!(handle.revision, revision);
    }

    #[test]
    fn u64_conversion_exposes_the_raw_number() {
        assert_eq!(u64::from(DocumentRevision::first()), 1);
        assert_eq!(u64::from(DocumentRevision::first().next()), 2);
    }
}
