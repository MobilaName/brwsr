#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::rc::Rc;
use std::sync::Arc;

use browser_core::TabManager;
use browser_domain::{BrowserError, DocumentRevision};
use browser_engine::MockEngine;
use tokio::sync::{Mutex, Notify};

#[tokio::test]
async fn create_tab_registers_tab_and_sets_it_active() {
    let engine = MockEngine::new().with_seed(1);
    let manager = TabManager::new(engine);

    assert_eq!(manager.active_tab().await, None);
    assert!(manager.list_tabs().await.unwrap().is_empty());

    let first = manager
        .create_tab(Some("https://example.com"))
        .await
        .unwrap();
    assert_eq!(first.url, "https://example.com");
    assert!(first.active);
    assert_eq!(manager.active_tab().await, Some(first.tab_id));

    let fetched = manager.tab_state(first.tab_id).await.unwrap();
    assert_eq!(fetched, first);

    let second = manager.create_tab(None).await.unwrap();
    assert_eq!(second.url, "about:blank");
    assert!(second.active);
    assert_eq!(manager.active_tab().await, Some(second.tab_id));

    let tabs = manager.list_tabs().await.unwrap();
    assert_eq!(tabs.len(), 2);
    assert!(!tabs[0].active);
    assert!(tabs[1].active);
}

#[tokio::test]
async fn close_tab_clears_references_and_subsequent_ops_return_tab_not_found() {
    let engine = MockEngine::new().with_seed(2);
    let manager = TabManager::new(engine);

    let first = manager
        .create_tab(Some("https://one.example"))
        .await
        .unwrap();
    let second = manager
        .create_tab(Some("https://two.example"))
        .await
        .unwrap();
    assert_eq!(manager.active_tab().await, Some(second.tab_id));

    // Close active (second) tab: active falls back to first, no dangling reference.
    manager.close_tab(second.tab_id).await.unwrap();
    assert_eq!(manager.active_tab().await, Some(first.tab_id));
    let remaining = manager.list_tabs().await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].tab_id, first.tab_id);
    assert!(remaining[0].active);

    // Every op on closed tab returns TAB_NOT_FOUND.
    for err in [
        manager.tab_state(second.tab_id).await.unwrap_err(),
        manager.close_tab(second.tab_id).await.unwrap_err(),
        manager.switch_tab(second.tab_id).await.unwrap_err(),
        manager.reload(second.tab_id).await.unwrap_err(),
    ] {
        assert_eq!(
            err,
            BrowserError::TabNotFound {
                tab_id: second.tab_id
            }
        );
        assert_eq!(err.error_code(), "TAB_NOT_FOUND");
    }

    // Close last remaining tab.
    manager.close_tab(first.tab_id).await.unwrap();
    assert_eq!(manager.active_tab().await, None);
    assert!(manager.list_tabs().await.unwrap().is_empty());

    // Closing a non-active tab preserves the current active tab.
    let a = manager.create_tab(None).await.unwrap();
    let b = manager.create_tab(None).await.unwrap();
    assert_eq!(manager.active_tab().await, Some(b.tab_id));
    manager.close_tab(a.tab_id).await.unwrap();
    assert_eq!(manager.active_tab().await, Some(b.tab_id));
}

#[tokio::test]
async fn switch_tab_and_reload_update_state_and_revision() {
    let engine = MockEngine::new().with_seed(3);
    let manager = TabManager::new(engine);

    let first = manager
        .create_tab(Some("https://one.example"))
        .await
        .unwrap();
    let second = manager
        .create_tab(Some("https://two.example"))
        .await
        .unwrap();
    assert_eq!(manager.active_tab().await, Some(second.tab_id));

    let switched = manager.switch_tab(first.tab_id).await.unwrap();
    assert!(switched.active);
    assert_eq!(manager.active_tab().await, Some(first.tab_id));

    let tabs = manager.list_tabs().await.unwrap();
    assert!(tabs[0].active);
    assert!(!tabs[1].active);

    let outcome = manager.reload(first.tab_id).await.unwrap();
    assert!(outcome.navigated);
    assert_eq!(outcome.revision, DocumentRevision::FIRST.next());
    assert_eq!(
        manager.tab_state(first.tab_id).await.unwrap().revision,
        outcome.revision
    );
}

#[tokio::test]
async fn concurrent_commands_on_same_tab_serialize_deterministically() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let manager = Rc::new(TabManager::new(MockEngine::new().with_seed(4)));
            let tab = manager
                .create_tab(Some("https://serial.example"))
                .await
                .unwrap();

            let log = Arc::new(Mutex::new(Vec::<&'static str>::new()));
            let first_entered = Arc::new(Notify::new());
            let allow_first_finish = Arc::new(Notify::new());

            let m1 = Rc::clone(&manager);
            let l1 = Arc::clone(&log);
            let fe = Arc::clone(&first_entered);
            let aff = Arc::clone(&allow_first_finish);
            let t1 = tokio::task::spawn_local(async move {
                m1.run_on_tab(tab.tab_id, move || async move {
                    l1.lock().await.push("cmd1:start");
                    fe.notify_one();
                    aff.notified().await;
                    l1.lock().await.push("cmd1:end");
                    Ok(())
                })
                .await
            });

            // Wait until cmd1 is actively holding the tab's serialized queue.
            first_entered.notified().await;

            let m2 = Rc::clone(&manager);
            let l2 = Arc::clone(&log);
            let t2 = tokio::task::spawn_local(async move {
                m2.run_on_tab(tab.tab_id, move || async move {
                    l2.lock().await.push("cmd2:start");
                    l2.lock().await.push("cmd2:end");
                    Ok(())
                })
                .await
            });

            // Give t2 a chance to enqueue and attempt to enter; it must wait for cmd1.
            tokio::task::yield_now().await;
            assert_eq!(*log.lock().await, vec!["cmd1:start"]);

            allow_first_finish.notify_one();
            t1.await.unwrap().unwrap();
            t2.await.unwrap().unwrap();

            assert_eq!(
                *log.lock().await,
                vec!["cmd1:start", "cmd1:end", "cmd2:start", "cmd2:end"]
            );
        })
        .await;
}

#[tokio::test]
async fn tab_queue_overflow_returns_resource_limit() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let manager = Rc::new(
                TabManager::with_queue_capacity(MockEngine::new().with_seed(5), 1).unwrap(),
            );
            let tab = manager.create_tab(None).await.unwrap();

            let entered = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());

            let m1 = Rc::clone(&manager);
            let e1 = Arc::clone(&entered);
            let r1 = Arc::clone(&release);
            let t1 = tokio::task::spawn_local(async move {
                m1.run_on_tab(tab.tab_id, move || async move {
                    e1.notify_one();
                    r1.notified().await;
                    Ok(())
                })
                .await
            });

            entered.notified().await;

            let err = manager.reload(tab.tab_id).await.unwrap_err();
            assert_eq!(err.error_code(), "RESOURCE_LIMIT");

            release.notify_one();
            t1.await.unwrap().unwrap();
        })
        .await;
}

#[tokio::test]
async fn queued_command_when_tab_closes_returns_tab_not_found() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let manager = Rc::new(TabManager::new(MockEngine::new().with_seed(6)));
            let tab = manager.create_tab(None).await.unwrap();

            let entered = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());

            let m1 = Rc::clone(&manager);
            let e1 = Arc::clone(&entered);
            let r1 = Arc::clone(&release);
            let t1 = tokio::task::spawn_local(async move {
                m1.run_on_tab(tab.tab_id, move || async move {
                    e1.notify_one();
                    r1.notified().await;
                    Ok(())
                })
                .await
            });

            entered.notified().await;

            let m2 = Rc::clone(&manager);
            let t2 = tokio::task::spawn_local(async move { m2.reload(tab.tab_id).await });
            tokio::task::yield_now().await;

            manager.close_tab(tab.tab_id).await.unwrap();
            release.notify_one();

            t1.await.unwrap().unwrap();
            let err = t2.await.unwrap().unwrap_err();
            assert_eq!(err, BrowserError::TabNotFound { tab_id: tab.tab_id });
            assert_eq!(err.error_code(), "TAB_NOT_FOUND");
        })
        .await;
}

#[test]
fn with_queue_capacity_zero_returns_invalid_argument() {
    let err = match TabManager::with_queue_capacity(MockEngine::new(), 0) {
        Ok(_) => panic!("expected InvalidArgument"),
        Err(err) => err,
    };
    assert_eq!(err.error_code(), "INVALID_ARGUMENT");
}
