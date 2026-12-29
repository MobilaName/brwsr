#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use browser_core::{BrowserEvent, EventBus, TabManager};
use browser_domain::{BrowserError, DocumentRevision, TabId};
use browser_engine::MockEngine;

#[test]
fn event_bus_rejects_zero_capacity() {
    let err = EventBus::new(0).unwrap_err();
    assert_eq!(err.error_code(), "INVALID_ARGUMENT");
}

#[test]
fn event_bus_delivers_in_order_and_returns_resource_limit_on_overflow() {
    let bus = EventBus::new(2).unwrap();
    let mut rx = bus.subscribe();

    let tab_id = TabId::parse("tab_0123456789abcdef").unwrap();
    let ev1 = BrowserEvent::TabCreated {
        tab_id,
        url: "https://one.example".to_owned(),
        revision: DocumentRevision::FIRST,
    };
    let ev2 = BrowserEvent::NavigationStarted {
        tab_id,
        url: "https://two.example".to_owned(),
        revision: DocumentRevision::FIRST.next(),
    };
    let ev3 = BrowserEvent::NavigationCompleted {
        tab_id,
        url: "https://two.example".to_owned(),
        title: "Two".to_owned(),
        revision: DocumentRevision::FIRST.next(),
    };

    bus.emit(ev1.clone()).unwrap();
    bus.emit(ev2.clone()).unwrap();

    let err = bus.emit(ev3.clone()).unwrap_err();
    assert_eq!(
        err,
        BrowserError::ResourceLimit {
            limit: "event_bus".to_owned()
        }
    );
    assert_eq!(err.error_code(), "RESOURCE_LIMIT");

    // Existing buffered events remain intact and in order; draining frees capacity.
    assert_eq!(rx.try_recv().unwrap(), ev1);
    assert_eq!(rx.try_recv().unwrap(), ev2);
    assert!(rx.try_recv().is_err());

    bus.emit(ev3.clone()).unwrap();
    assert_eq!(rx.try_recv().unwrap(), ev3);
}

#[test]
fn event_bus_prunes_dropped_subscribers() {
    let bus = EventBus::new(1).unwrap();
    let rx = bus.subscribe();
    drop(rx);

    let tab_id = TabId::parse("tab_0123456789abcdef").unwrap();
    // Should not fail with ResourceLimit or channel closed after subscriber is dropped.
    for _ in 0..5 {
        bus.emit(BrowserEvent::TabClosed { tab_id }).unwrap();
    }
}

#[tokio::test]
async fn navigation_lifecycle_emits_tab_and_navigation_events_with_revision_bump_on_start() {
    let bus = EventBus::new(32).unwrap();
    let mut rx = bus.subscribe();
    let manager = TabManager::with_event_bus(MockEngine::new().with_seed(10), bus);

    let tab = manager
        .create_tab(Some("https://start.example"))
        .await
        .unwrap();
    assert_eq!(tab.revision, DocumentRevision::FIRST);

    assert_eq!(
        rx.try_recv().unwrap(),
        BrowserEvent::TabCreated {
            tab_id: tab.tab_id,
            url: "https://start.example".to_owned(),
            revision: DocumentRevision::FIRST,
        }
    );

    let outcome = manager
        .navigate(tab.tab_id, "https://next.example")
        .await
        .unwrap();
    let rev2 = DocumentRevision::FIRST.next();
    assert!(outcome.navigated);
    assert_eq!(outcome.revision, rev2);
    assert_eq!(outcome.url, "https://next.example");

    assert_eq!(
        rx.try_recv().unwrap(),
        BrowserEvent::NavigationStarted {
            tab_id: tab.tab_id,
            url: "https://next.example".to_owned(),
            revision: rev2,
        }
    );
    assert_eq!(
        rx.try_recv().unwrap(),
        BrowserEvent::NavigationCompleted {
            tab_id: tab.tab_id,
            url: "https://next.example".to_owned(),
            title: "https://next.example".to_owned(),
            revision: rev2,
        }
    );

    // Back -> rev3, Forward -> rev4, Reload -> rev5.
    let back = manager.go_back(tab.tab_id).await.unwrap();
    assert!(back.navigated);
    assert_eq!(back.url, "https://start.example");
    assert_eq!(back.revision.value(), 3);

    let fwd = manager.go_forward(tab.tab_id).await.unwrap();
    assert!(fwd.navigated);
    assert_eq!(fwd.url, "https://next.example");
    assert_eq!(fwd.revision.value(), 4);

    let reloaded = manager.reload(tab.tab_id).await.unwrap();
    assert!(reloaded.navigated);
    assert_eq!(reloaded.revision.value(), 5);

    // Going forward past end is a no-op: no revision bump, no NavigationStarted.
    while rx.try_recv().is_ok() {}
    let noop = manager.go_forward(tab.tab_id).await.unwrap();
    assert!(!noop.navigated);
    assert_eq!(noop.revision.value(), 5);
    assert!(rx.try_recv().is_err());

    // Focus and close events.
    manager.switch_tab(tab.tab_id).await.unwrap();
    assert_eq!(
        rx.try_recv().unwrap(),
        BrowserEvent::TabFocused { tab_id: tab.tab_id }
    );

    manager.close_tab(tab.tab_id).await.unwrap();
    assert_eq!(
        rx.try_recv().unwrap(),
        BrowserEvent::TabClosed { tab_id: tab.tab_id }
    );
}

#[tokio::test]
async fn tab_manager_surfaces_event_bus_overflow_as_resource_limit() {
    let bus = EventBus::new(1).unwrap();
    let _rx = bus.subscribe();
    let manager = TabManager::with_event_bus(MockEngine::new().with_seed(11), bus);

    // TabCreated fills the 1-slot bus.
    let tab = manager
        .create_tab(Some("https://one.example"))
        .await
        .unwrap();

    // Next operation emits NavigationStarted onto the full bus -> RESOURCE_LIMIT.
    let err = manager
        .navigate(tab.tab_id, "https://two.example")
        .await
        .unwrap_err();
    assert_eq!(err.error_code(), "RESOURCE_LIMIT");
}

#[tokio::test]
async fn navigating_invalidates_prior_element_ids_with_stale_element() {
    use browser_domain::ElementId;
    use page_bridge::{RawBridgeElement, RawSnapshot, SnapshotRequest};

    let manager = TabManager::new(MockEngine::new().with_seed(13));
    let tab = manager
        .create_tab(Some("https://page1.example"))
        .await
        .unwrap();
    manager
        .configure_engine(|eng| {
            eng.set_tab_snapshot(
                tab.tab_id,
                RawSnapshot {
                    url: "https://page1.example".to_owned(),
                    title: "Page 1".to_owned(),
                    elements: vec![RawBridgeElement {
                        bridge_id: "b_submit".to_owned(),
                        role: "button".to_owned(),
                        name: Some("Submit".to_owned()),
                        text: Some("Submit".to_owned()),
                        visible: true,
                        enabled: true,
                        checked: None,
                        selected: None,
                        sensitive: false,
                        input_type: None,
                        value: None,
                        frame_id: None,
                    }],
                    truncated: false,
                    warnings: Vec::new(),
                },
            )
        })
        .await
        .unwrap();

    let req = SnapshotRequest {
        include_non_interactive: false,
        max_elements: 100,
        max_text_len: 200,
        max_depth: 16,
        root_element_id: None,
        viewport_only: false,
        focus: None,
    };
    let snap = manager.capture_snapshot(tab.tab_id, &req).await.unwrap();
    assert_eq!(snap.document_revision, DocumentRevision::FIRST);
    assert_eq!(snap.elements.len(), 1);
    let el_id = snap.elements[0].element_id;

    // Valid at current revision.
    let bridge_id = manager
        .resolve_element(tab.tab_id, el_id, snap.document_revision)
        .await
        .unwrap();
    assert_eq!(bridge_id, "b_submit");

    // Unknown element at current revision -> ELEMENT_NOT_FOUND.
    let unknown = ElementId::parse("el_0000000000000001").unwrap();
    let err = manager
        .resolve_element(tab.tab_id, unknown, snap.document_revision)
        .await
        .unwrap_err();
    assert_eq!(err.error_code(), "ELEMENT_NOT_FOUND");

    // Navigate -> invalidates prior element IDs.
    let nav = manager
        .navigate(tab.tab_id, "https://page2.example")
        .await
        .unwrap();
    assert_eq!(nav.revision, DocumentRevision::FIRST.next());

    // Both old revision and new revision reject the old element ID with STALE_ELEMENT.
    for rev in [snap.document_revision, nav.revision] {
        let err = manager
            .resolve_element(tab.tab_id, el_id, rev)
            .await
            .unwrap_err();
        assert_eq!(
            err,
            BrowserError::StaleElement {
                tab_id: tab.tab_id,
                element_id: el_id,
            }
        );
        assert_eq!(err.error_code(), "STALE_ELEMENT");
    }

    // Closing tab -> TAB_NOT_FOUND.
    manager.close_tab(tab.tab_id).await.unwrap();
    let err = manager
        .resolve_element(tab.tab_id, el_id, nav.revision)
        .await
        .unwrap_err();
    assert_eq!(err.error_code(), "TAB_NOT_FOUND");
}

#[tokio::test]
async fn failed_navigation_emits_navigation_failed_and_clears_loading() {
    let bus = EventBus::new(16).unwrap();
    let mut rx = bus.subscribe();
    let manager = TabManager::with_event_bus(MockEngine::new().with_seed(14), bus);

    let tab = manager
        .create_tab(Some("https://safe.example"))
        .await
        .unwrap();
    let _ = rx.try_recv().unwrap(); // TabCreated

    let err = manager
        .navigate(tab.tab_id, "file:///etc/passwd")
        .await
        .unwrap_err();
    assert_eq!(err.error_code(), "INVALID_ARGUMENT");

    let rev2 = DocumentRevision::FIRST.next();
    assert_eq!(
        rx.try_recv().unwrap(),
        BrowserEvent::NavigationStarted {
            tab_id: tab.tab_id,
            url: "file:///etc/passwd".to_owned(),
            revision: rev2,
        }
    );
    assert_eq!(
        rx.try_recv().unwrap(),
        BrowserEvent::NavigationFailed {
            tab_id: tab.tab_id,
            revision: rev2,
            error_code: "INVALID_ARGUMENT".to_owned(),
        }
    );

    let state = manager.tab_state(tab.tab_id).await.unwrap();
    assert!(!state.loading);
    assert_eq!(state.url, "https://safe.example");
}

#[tokio::test]
async fn queued_go_back_after_navigate_observes_updated_history_and_url() {
    use std::rc::Rc;
    use std::sync::Arc;
    use tokio::sync::Notify;

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let manager = Rc::new(TabManager::new(MockEngine::new().with_seed(15)));
            let tab = manager
                .create_tab(Some("https://one.example"))
                .await
                .unwrap();

            let gate_entered = Arc::new(Notify::new());
            let release_gate = Arc::new(Notify::new());

            let m_hold = Rc::clone(&manager);
            let ge = Arc::clone(&gate_entered);
            let rg = Arc::clone(&release_gate);
            let holder = tokio::task::spawn_local(async move {
                m_hold
                    .run_on_tab(tab.tab_id, move || async move {
                        ge.notify_one();
                        rg.notified().await;
                        Ok(())
                    })
                    .await
                    .unwrap();
            });

            gate_entered.notified().await;

            // Queue navigate followed by go_back while the tab queue is held.
            // At this moment `can_go_back` is still false; go_back must evaluate
            // state inside the serialized queue after navigate finishes.
            let m_nav = Rc::clone(&manager);
            let nav_task = tokio::task::spawn_local(async move {
                m_nav.navigate(tab.tab_id, "https://two.example").await
            });

            let m_back = Rc::clone(&manager);
            let back_task =
                tokio::task::spawn_local(async move { m_back.go_back(tab.tab_id).await });

            // Yield so both tasks reach the per-tab queue, then release the holder.
            tokio::task::yield_now().await;
            release_gate.notify_one();

            holder.await.unwrap();
            let nav_outcome = nav_task.await.unwrap().unwrap();
            assert!(nav_outcome.navigated);
            assert_eq!(nav_outcome.url, "https://two.example");

            let back_outcome = back_task.await.unwrap().unwrap();
            assert!(
                back_outcome.navigated,
                "queued go_back must observe navigate's history entry"
            );
            assert_eq!(back_outcome.url, "https://one.example");
        })
        .await;
}

#[tokio::test]
async fn navigation_outcome_revision_matches_tab_state_after_failed_navigation() {
    let bus = EventBus::new(16).unwrap();
    let mut rx = bus.subscribe();
    let manager = TabManager::with_event_bus(MockEngine::new().with_seed(16), bus);

    let tab = manager
        .create_tab(Some("https://safe.example"))
        .await
        .unwrap();
    let _ = rx.try_recv().unwrap(); // TabCreated

    assert!(manager
        .navigate(tab.tab_id, "file:///etc/passwd")
        .await
        .is_err());
    let _ = rx.try_recv().unwrap(); // NavigationStarted (rev 2)
    let _ = rx.try_recv().unwrap(); // NavigationFailed (rev 2)

    let outcome = manager
        .navigate(tab.tab_id, "https://next.example")
        .await
        .unwrap();
    let state = manager.tab_state(tab.tab_id).await.unwrap();

    assert_eq!(outcome.revision, state.revision);
    assert_eq!(outcome.revision.value(), 3);

    let _ = rx.try_recv().unwrap(); // NavigationStarted (rev 3)
    assert_eq!(
        rx.try_recv().unwrap(),
        BrowserEvent::NavigationCompleted {
            tab_id: tab.tab_id,
            url: "https://next.example".to_owned(),
            title: "https://next.example".to_owned(),
            revision: outcome.revision,
        }
    );
}

#[tokio::test]
async fn create_tab_rolls_back_when_event_bus_overflows() {
    let bus = EventBus::new(1).unwrap();
    let _rx = bus.subscribe();
    let manager = TabManager::with_event_bus(MockEngine::new().with_seed(17), bus);

    let first = manager
        .create_tab(Some("https://one.example"))
        .await
        .unwrap();

    let err = manager
        .create_tab(Some("https://two.example"))
        .await
        .unwrap_err();
    assert_eq!(err.error_code(), "RESOURCE_LIMIT");

    let tabs = manager.list_tabs().await.unwrap();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].tab_id, first.tab_id);
    assert_eq!(manager.active_tab().await, Some(first.tab_id));
}
