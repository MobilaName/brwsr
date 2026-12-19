#![allow(clippy::unwrap_used, clippy::expect_used)]

use browser_domain::{BrowserError, DeterministicRandom, DocumentRevision, ElementId, TabId};
use snapshot::ElementRegistry;

fn tab(n: u8) -> TabId {
    TabId::parse(&format!("tab_{n:016x}")).expect("valid tab id")
}

#[test]
fn register_and_resolve_succeeds_for_matching_tab_and_revision() {
    let mut registry = ElementRegistry::new();
    let mut rng = DeterministicRandom::new(1);
    let tab_1 = tab(1);
    let rev_1 = DocumentRevision::first();

    let el_id = registry
        .register(tab_1, rev_1, "bridge_1", &mut rng)
        .expect("register element");

    assert_eq!(registry.current_revision(tab_1), Some(rev_1));
    assert_eq!(registry.active_count(tab_1), 1);
    assert_eq!(
        registry.resolve(tab_1, el_id, rev_1).expect("resolve"),
        "bridge_1"
    );
}

#[test]
fn resolve_rejects_wrong_tab_and_unknown_element_as_not_found() {
    let mut registry = ElementRegistry::new();
    let mut rng = DeterministicRandom::new(2);
    let tab_1 = tab(1);
    let tab_2 = tab(2);
    let rev_1 = DocumentRevision::first();

    let el_id = registry
        .register(tab_1, rev_1, "bridge_1", &mut rng)
        .expect("register element");
    let unknown = ElementId::generate(&mut rng);

    assert!(matches!(
        registry.resolve(tab_2, el_id, rev_1),
        Err(BrowserError::ElementNotFound { tab_id, element_id }) if tab_id == tab_2 && element_id == el_id
    ));
    assert!(matches!(
        registry.resolve(tab_1, unknown, rev_1),
        Err(BrowserError::ElementNotFound { tab_id, element_id }) if tab_id == tab_1 && element_id == unknown
    ));
}

#[test]
fn revision_bump_invalidates_prior_elements_as_stale() {
    let mut registry = ElementRegistry::new();
    let mut rng = DeterministicRandom::new(3);
    let tab_1 = tab(1);
    let rev_1 = DocumentRevision::first();
    let rev_2 = rev_1.next();

    let el_1 = registry
        .register(tab_1, rev_1, "bridge_1", &mut rng)
        .expect("register rev 1");

    registry.invalidate_tab(tab_1, rev_2);

    assert_eq!(registry.current_revision(tab_1), Some(rev_2));
    assert_eq!(registry.active_count(tab_1), 0);

    // Both old and new revision lookups for el_1 must fail with StaleElement.
    assert!(matches!(
        registry.resolve(tab_1, el_1, rev_1),
        Err(BrowserError::StaleElement { tab_id, element_id }) if tab_id == tab_1 && element_id == el_1
    ));
    assert!(matches!(
        registry.resolve(tab_1, el_1, rev_2),
        Err(BrowserError::StaleElement { tab_id, element_id }) if tab_id == tab_1 && element_id == el_1
    ));

    // New elements registered at rev_2 resolve cleanly, while el_1 stays stale.
    let el_2 = registry
        .register(tab_1, rev_2, "bridge_2", &mut rng)
        .expect("register rev 2");
    assert_eq!(
        registry.resolve(tab_1, el_2, rev_2).expect("resolve el_2"),
        "bridge_2"
    );
    assert!(matches!(
        registry.resolve(tab_1, el_1, rev_2),
        Err(BrowserError::StaleElement { .. })
    ));
}

#[test]
fn remove_tab_clears_active_and_stale_entries() {
    let mut registry = ElementRegistry::new();
    let mut rng = DeterministicRandom::new(4);
    let tab_1 = tab(1);
    let rev_1 = DocumentRevision::first();

    let el_1 = registry
        .register(tab_1, rev_1, "bridge_1", &mut rng)
        .expect("register");

    registry.remove_tab(tab_1);
    assert_eq!(registry.current_revision(tab_1), None);
    assert_eq!(registry.active_count(tab_1), 0);
    assert!(matches!(
        registry.resolve(tab_1, el_1, rev_1),
        Err(BrowserError::ElementNotFound { .. })
    ));
}
