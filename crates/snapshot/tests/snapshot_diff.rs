#![allow(clippy::unwrap_used, clippy::expect_used)]

use browser_domain::{DocumentRevision, ElementId, Snapshot, SnapshotElement, TabId};
use snapshot::{diff_snapshots, SnapshotCache};

fn tab(n: u8) -> TabId {
    TabId::parse(&format!("tab_{:016x}", n)).expect("valid tab")
}

fn el(n: u8) -> ElementId {
    ElementId::parse(&format!("el_{:016x}", n)).expect("valid element")
}

fn elem(id: u8, role: &str, name: Option<&str>, value: Option<&str>) -> SnapshotElement {
    let mut item = SnapshotElement::new(el(id), role);
    item.name = name.map(str::to_owned);
    item.value = value.map(str::to_owned);
    item
}

#[test]
fn diff_snapshots_reports_added_changed_and_removed_elements() {
    let tab_id = tab(1);
    let rev_1 = DocumentRevision::first();
    let rev_2 = rev_1.next();

    let base = Snapshot {
        tab_id,
        url: "https://example.com/app".to_owned(),
        title: Some("App".to_owned()),
        document_revision: rev_1,
        elements: vec![
            elem(1, "button", Some("Save"), None),
            elem(2, "textbox", Some("Email"), Some("old@example.com")),
            elem(3, "link", Some("Legacy"), None),
        ],
        truncated: false,
        warnings: Vec::new(),
        diff_fallback: None,
    };

    let current = Snapshot {
        tab_id,
        url: "https://example.com/app".to_owned(),
        title: Some("App".to_owned()),
        document_revision: rev_2,
        elements: vec![
            // Re-minted element_id, identical semantic attributes -> unchanged
            elem(10, "button", Some("Save"), None),
            // Same role + name, updated value -> changed
            elem(11, "textbox", Some("Email"), Some("new@example.com")),
            // Brand new element -> added
            elem(12, "button", Some("Cancel"), None),
        ],
        truncated: false,
        warnings: Vec::new(),
        diff_fallback: None,
    };

    let diff = diff_snapshots(&base, &current);
    assert!(diff.diff_mode);
    assert_eq!(diff.base_revision, rev_1);
    assert_eq!(diff.document_revision, rev_2);
    assert_eq!(diff.added, vec![elem(12, "button", Some("Cancel"), None)]);
    assert_eq!(
        diff.changed,
        vec![elem(11, "textbox", Some("Email"), Some("new@example.com"))]
    );
    assert_eq!(diff.removed, vec![el(3)]);
}

fn empty_snap(tab_id: TabId, rev: DocumentRevision) -> Snapshot {
    Snapshot {
        tab_id,
        url: "https://example.com/app".to_owned(),
        title: None,
        document_revision: rev,
        elements: Vec::new(),
        truncated: false,
        warnings: Vec::new(),
        diff_fallback: None,
    }
}

#[test]
fn snapshot_cache_evicts_lru_beyond_capacity_and_clears_on_tab_clear() {
    let mut cache = SnapshotCache::new(3);
    let tab1 = tab(1);
    let tab2 = tab(2);
    let r1 = DocumentRevision::first();
    let r2 = r1.next();
    let r3 = r2.next();
    let r4 = r3.next();

    cache.insert(empty_snap(tab1, r1));
    cache.insert(empty_snap(tab1, r2));
    cache.insert(empty_snap(tab1, r3));
    assert_eq!(cache.len_for_tab(tab1), 3);

    // Touch r1 so r2 becomes the least-recently-used entry.
    assert!(cache.get(tab1, r1).is_some());

    // Inserting r4 evicts r2, keeping r1, r3, r4.
    cache.insert(empty_snap(tab1, r4));
    assert_eq!(cache.len_for_tab(tab1), 3);
    assert!(cache.get(tab1, r2).is_none());
    assert!(cache.get(tab1, r1).is_some());
    assert!(cache.get(tab1, r3).is_some());
    assert!(cache.get(tab1, r4).is_some());

    // Other tabs are isolated and unaffected by clear_tab(tab1).
    cache.insert(empty_snap(tab2, r1));
    cache.clear_tab(tab1);
    assert_eq!(cache.len_for_tab(tab1), 0);
    assert!(cache.get(tab1, r1).is_none());
    assert_eq!(cache.len_for_tab(tab2), 1);
}

#[test]
fn snapshot_cache_replaces_existing_revision_in_place_without_growing() {
    let mut cache = SnapshotCache::new(3);
    let tab1 = tab(1);
    let r1 = DocumentRevision::first();

    let mut s1 = empty_snap(tab1, r1);
    s1.elements.push(elem(1, "button", Some("First"), None));
    cache.insert(s1);

    let mut s1_updated = empty_snap(tab1, r1);
    s1_updated
        .elements
        .push(elem(2, "button", Some("Second"), None));
    cache.insert(s1_updated);

    assert_eq!(cache.len_for_tab(tab1), 1);
    let cached = cache.get(tab1, r1).expect("cached r1");
    assert_eq!(cached.elements[0].name.as_deref(), Some("Second"));
}
