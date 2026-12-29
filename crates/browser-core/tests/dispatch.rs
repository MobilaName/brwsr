//! Integration tests for `BrowserHandle` and `EngineActor` command dispatch.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use browser_core::{BrowserHandle, EngineActor, EngineCommand, EventBus};
use browser_domain::{BrowserError, EngineCapabilities, ScreenshotLimits, SnapshotOutcome, TabId};
use browser_engine::{
    BrowserEngine, EngineInfo, MockEngine, NavigationOutcome, ScreenshotData, ScreenshotFormat,
    ScreenshotOptions, SelectRequest, TabState,
};
use page_bridge::{
    ActionOutcome, BridgeRequest, BridgeResponse, BridgeWaitCondition, RawBridgeElement,
    RawReadResult, RawSnapshot, ReadRequest, ScrollDirection, ScrollRequest, SnapshotRequest,
    TypeRequest, WaitRequest,
};

type CommandLog = Arc<Mutex<Vec<(String, Option<TabId>)>>>;

struct SpyMockEngine {
    inner: MockEngine,
    log: CommandLog,
    navigate_gate: Option<Arc<(Mutex<bool>, Condvar)>>,
    navigate_started: Option<Arc<(Mutex<bool>, Condvar)>>,
    default_snapshot: Option<RawSnapshot>,
}

impl SpyMockEngine {
    fn new(log: CommandLog) -> Self {
        Self {
            inner: MockEngine::new(),
            log,
            navigate_gate: None,
            navigate_started: None,
            default_snapshot: None,
        }
    }

    fn record(&self, op: &str, tab_id: Option<TabId>) {
        self.log.lock().unwrap().push((op.to_owned(), tab_id));
    }
}

impl BrowserEngine for SpyMockEngine {
    fn capabilities(&self) -> EngineCapabilities {
        self.record("capabilities", None);
        self.inner.capabilities()
    }

    fn engine_info(&self) -> EngineInfo {
        self.record("engine_info", None);
        self.inner.engine_info()
    }

    fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
        let state = self.inner.create_tab(initial_url)?;
        if let Some(snap) = &self.default_snapshot {
            let _ = self.inner.set_tab_snapshot(state.tab_id, snap.clone());
        }
        self.record("create_tab", Some(state.tab_id));
        Ok(state)
    }

    fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
        self.record("close_tab", Some(tab_id));
        self.inner.close_tab(tab_id)
    }

    fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
        self.record("focus_tab", Some(tab_id));
        self.inner.focus_tab(tab_id)
    }

    fn list_tabs(&self) -> Result<Vec<TabState>, BrowserError> {
        self.record("list_tabs", None);
        self.inner.list_tabs()
    }

    fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<NavigationOutcome, BrowserError> {
        self.record("navigate", Some(tab_id));
        if let Some(started) = &self.navigate_started {
            let (lock, cv) = &**started;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        if let Some(gate) = &self.navigate_gate {
            let (lock, cv) = &**gate;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = cv.wait(open).unwrap();
            }
        }
        self.inner.navigate(tab_id, url)
    }

    fn reload(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.record("reload", Some(tab_id));
        self.inner.reload(tab_id)
    }

    fn go_back(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.record("go_back", Some(tab_id));
        self.inner.go_back(tab_id)
    }

    fn go_forward(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.record("go_forward", Some(tab_id));
        self.inner.go_forward(tab_id)
    }

    fn tab_state(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
        self.record("tab_state", Some(tab_id));
        self.inner.tab_state(tab_id)
    }

    fn eval_bridge(
        &mut self,
        tab_id: TabId,
        request: &BridgeRequest,
    ) -> Result<BridgeResponse, BrowserError> {
        self.record("eval_bridge", Some(tab_id));
        self.inner.eval_bridge(tab_id, request)
    }

    fn capture_snapshot(
        &mut self,
        tab_id: TabId,
        options: &SnapshotRequest,
    ) -> Result<RawSnapshot, BrowserError> {
        self.record("capture_snapshot", Some(tab_id));
        self.inner.capture_snapshot(tab_id, options)
    }

    fn read_page(
        &mut self,
        tab_id: TabId,
        options: &ReadRequest,
    ) -> Result<RawReadResult, BrowserError> {
        self.record("read_page", Some(tab_id));
        self.inner.read_page(tab_id, options)
    }

    fn click(&mut self, tab_id: TabId, element_id: &str) -> Result<ActionOutcome, BrowserError> {
        self.record("click", Some(tab_id));
        self.inner.click(tab_id, element_id)
    }

    fn hover(&mut self, tab_id: TabId, element_id: &str) -> Result<ActionOutcome, BrowserError> {
        self.record("hover", Some(tab_id));
        self.inner.hover(tab_id, element_id)
    }

    fn drag(
        &mut self,
        tab_id: TabId,
        request: &page_bridge::DragRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.record("drag", Some(tab_id));
        self.inner.drag(tab_id, request)
    }

    fn type_text(
        &mut self,
        tab_id: TabId,
        request: &TypeRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.record("type_text", Some(tab_id));
        self.inner.type_text(tab_id, request)
    }

    fn press_key(
        &mut self,
        tab_id: TabId,
        request: &page_bridge::PressKeyRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.record("press_key", Some(tab_id));
        self.inner.press_key(tab_id, request)
    }

    fn scroll(
        &mut self,
        tab_id: TabId,
        request: &ScrollRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.record("scroll", Some(tab_id));
        self.inner.scroll(tab_id, request)
    }

    fn select(
        &mut self,
        tab_id: TabId,
        request: &SelectRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.record("select", Some(tab_id));
        self.inner.select(tab_id, request)
    }

    fn wait(
        &mut self,
        tab_id: TabId,
        request: &WaitRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.record("wait", Some(tab_id));
        self.inner.wait(tab_id, request)
    }

    fn capture_screenshot(
        &mut self,
        tab_id: TabId,
        options: &ScreenshotOptions,
    ) -> Result<ScreenshotData, BrowserError> {
        self.record("capture_screenshot", Some(tab_id));
        self.inner.capture_screenshot(tab_id, options)
    }

    fn resize_window(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<browser_engine::WindowSize, BrowserError> {
        self.record("resize_window", None);
        self.inner.resize_window(width, height)
    }

    fn respond_dialog(
        &mut self,
        tab_id: TabId,
        response: &browser_domain::DialogResponse,
    ) -> Result<(), BrowserError> {
        self.record("respond_dialog", Some(tab_id));
        self.inner.respond_dialog(tab_id, response)
    }
}

#[tokio::test]
async fn browser_handle_dispatches_tab_lifecycle_and_navigation_to_engine_actor() {
    let (handle, actor_thread) =
        EngineActor::spawn_thread(16, MockEngine::new).expect("valid actor");

    let tab = handle
        .create_tab(Some("https://example.com"))
        .await
        .expect("create tab");
    assert_eq!(tab.url, "https://example.com");

    let nav = handle
        .navigate(tab.tab_id, "https://example.com/next")
        .await
        .expect("navigate");
    assert!(nav.navigated);
    assert_eq!(nav.url, "https://example.com/next");

    let listed = handle.list_tabs().await.expect("list tabs");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].url, "https://example.com/next");

    handle.close_tab(tab.tab_id).await.expect("close tab");
    let err = handle
        .tab_state(tab.tab_id)
        .await
        .expect_err("closed tab should not exist");
    assert_eq!(err.error_code(), "TAB_NOT_FOUND");

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test]
async fn engine_actor_never_receives_commands_after_tab_close() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let log_for_actor = Arc::clone(&log);
    let (handle, actor_thread) =
        EngineActor::spawn_thread(16, move || SpyMockEngine::new(log_for_actor))
            .expect("valid actor");

    let tab = handle
        .create_tab(Some("https://example.com"))
        .await
        .expect("create tab");
    handle.close_tab(tab.tab_id).await.expect("close tab");

    let count_at_close = log.lock().unwrap().len();

    assert_eq!(
        handle
            .navigate(tab.tab_id, "https://example.com/after-close")
            .await
            .expect_err("navigate after close")
            .error_code(),
        "TAB_NOT_FOUND"
    );
    assert_eq!(
        handle
            .reload(tab.tab_id)
            .await
            .expect_err("reload after close")
            .error_code(),
        "TAB_NOT_FOUND"
    );
    assert_eq!(
        handle
            .go_back(tab.tab_id)
            .await
            .expect_err("go_back after close")
            .error_code(),
        "TAB_NOT_FOUND"
    );
    assert_eq!(
        handle
            .go_forward(tab.tab_id)
            .await
            .expect_err("go_forward after close")
            .error_code(),
        "TAB_NOT_FOUND"
    );
    assert_eq!(
        handle
            .switch_tab(tab.tab_id)
            .await
            .expect_err("switch_tab after close")
            .error_code(),
        "TAB_NOT_FOUND"
    );
    assert_eq!(
        handle
            .capture_snapshot(
                tab.tab_id,
                None,
                None,
                &SnapshotRequest {
                    include_non_interactive: false,
                    max_elements: 100,
                    max_text_len: 200,
                    max_depth: 10,
                    root_element_id: None,
                    viewport_only: false,
                    focus: None,
                },
            )
            .await
            .expect_err("snapshot after close")
            .error_code(),
        "TAB_NOT_FOUND"
    );
    assert_eq!(
        handle
            .scroll(
                tab.tab_id,
                ScrollRequest {
                    direction: ScrollDirection::Down,
                    amount: 100,
                }
            )
            .await
            .expect_err("scroll after close")
            .error_code(),
        "TAB_NOT_FOUND"
    );
    assert_eq!(
        handle
            .capture_screenshot(tab.tab_id, None, None, ScreenshotOptions::default())
            .await
            .expect_err("screenshot after close")
            .error_code(),
        "TAB_NOT_FOUND"
    );

    assert_eq!(
        log.lock().unwrap().len(),
        count_at_close,
        "engine actor must not receive any command after close_tab"
    );

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_command_on_closing_tab_never_reaches_engine_actor() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let navigate_gate = Arc::new((Mutex::new(false), Condvar::new()));
    let navigate_started = Arc::new((Mutex::new(false), Condvar::new()));

    let log_for_actor = Arc::clone(&log);
    let gate_for_actor = Arc::clone(&navigate_gate);
    let started_for_actor = Arc::clone(&navigate_started);

    let (handle, actor_thread) = EngineActor::spawn_thread(16, move || {
        let mut spy = SpyMockEngine::new(log_for_actor);
        spy.navigate_gate = Some(gate_for_actor);
        spy.navigate_started = Some(started_for_actor);
        spy
    })
    .expect("valid actor");

    let tab = handle
        .create_tab(Some("https://example.com"))
        .await
        .expect("create tab");

    let h_nav = handle.clone();
    let nav_task =
        tokio::spawn(async move { h_nav.navigate(tab.tab_id, "https://example.com/slow").await });

    // Wait until the engine actor has actually started executing `navigate`.
    {
        let (lock, cv) = &*navigate_started;
        let mut started = lock.lock().unwrap();
        while !*started {
            started = cv.wait(started).unwrap();
        }
    }

    // Queue a reload behind the in-flight navigate, then close the tab.
    let h_reload = handle.clone();
    let reload_task = tokio::spawn(async move { h_reload.reload(tab.tab_id).await });
    tokio::task::yield_now().await;

    let h_close = handle.clone();
    let close_task = tokio::spawn(async move { h_close.close_tab(tab.tab_id).await });
    tokio::task::yield_now().await;

    // Release the in-flight navigate.
    {
        let (lock, cv) = &*navigate_gate;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }

    // In-flight navigation may complete or observe TabNotFound if close_tab removed
    // the tab from the registry while navigation was in flight.
    let _ = nav_task.await.expect("nav join");
    close_task
        .await
        .expect("close join")
        .expect("close succeeds");
    let reload_err = reload_task
        .await
        .expect("reload join")
        .expect_err("queued reload must fail after close");
    assert_eq!(reload_err.error_code(), "TAB_NOT_FOUND");

    let recorded = log.lock().unwrap().clone();
    let close_pos = recorded
        .iter()
        .position(|(op, id)| op == "close_tab" && *id == Some(tab.tab_id))
        .expect("close_tab was recorded");
    assert!(
        !recorded[close_pos + 1..]
            .iter()
            .any(|(_, id)| *id == Some(tab.tab_id)),
        "no command for closed tab may follow close_tab: {recorded:?}"
    );
    assert!(
        !recorded.iter().any(|(op, _)| op == "reload"),
        "queued reload must not reach engine actor: {recorded:?}"
    );

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_and_wait_timeout_returns_timeout_error() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let navigate_gate = Arc::new((Mutex::new(false), Condvar::new()));
    let log_for_actor = Arc::clone(&log);
    let gate_for_actor = Arc::clone(&navigate_gate);

    let (handle, actor_thread) = EngineActor::spawn_thread_with_config(
        16,
        8,
        Duration::from_millis(25),
        EventBus::default(),
        move || {
            let mut spy = SpyMockEngine::new(log_for_actor);
            spy.navigate_gate = Some(gate_for_actor);
            spy
        },
    )
    .expect("valid actor");

    let tab = handle
        .create_tab(Some("https://example.com"))
        .await
        .expect("create tab");

    let err = handle
        .navigate(tab.tab_id, "https://example.com/slow")
        .await
        .expect_err("slow command must time out");
    assert_eq!(err.error_code(), "TIMEOUT");
    assert!(
        matches!(
            err,
            BrowserError::Timeout {
                ref operation,
                timeout_ms: 25
            } if operation == "navigate"
        ),
        "unexpected timeout error: {err:?}"
    );

    // Release the gate so the actor thread can exit cleanly.
    {
        let (lock, cv) = &*navigate_gate;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test]
async fn bounded_channel_overflow_returns_resource_limit() {
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let handle = BrowserHandle::new(tx, 8, Duration::from_millis(50), EventBus::default())
        .expect("valid handle");

    // Fill the single-slot bounded channel without draining `_rx`.
    let h1 = handle.clone();
    let first = tokio::spawn(async move {
        h1.send_and_wait("engine_info", EngineCommand::EngineInfo)
            .await
    });
    tokio::task::yield_now().await;

    let overflow_err = handle
        .send_and_wait("list_tabs", EngineCommand::ListTabs)
        .await
        .expect_err("second send on full channel must return RESOURCE_LIMIT");
    assert_eq!(overflow_err.error_code(), "RESOURCE_LIMIT");

    let first_err = first.await.expect("first join").expect_err("times out");
    assert_eq!(first_err.error_code(), "TIMEOUT");
}

#[test]
fn invalid_actor_and_handle_bounds_return_invalid_argument() {
    let zero_chan = EngineActor::new(MockEngine::new(), 0);
    assert!(matches!(
        zero_chan,
        Err(BrowserError::InvalidArgument { .. })
    ));

    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let zero_queue = BrowserHandle::new(tx.clone(), 0, Duration::from_secs(1), EventBus::default());
    assert!(matches!(
        zero_queue,
        Err(BrowserError::InvalidArgument { .. })
    ));

    let zero_timeout = BrowserHandle::new(tx, 4, Duration::ZERO, EventBus::default());
    assert!(matches!(
        zero_timeout,
        Err(BrowserError::InvalidArgument { .. })
    ));
}

#[tokio::test]
async fn snapshot_interactions_and_stale_element_rejection_work_over_dispatch() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let log_for_actor = Arc::clone(&log);

    let (handle, actor_thread) = EngineActor::spawn_thread(16, move || {
        let mut spy = SpyMockEngine::new(log_for_actor);
        spy.default_snapshot = Some(RawSnapshot {
            url: "https://example.com".to_owned(),
            title: "Example".to_owned(),
            elements: vec![RawBridgeElement {
                bridge_id: "b1".to_owned(),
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
        });
        spy
    })
    .expect("valid actor");

    let tab = handle
        .create_tab(Some("https://example.com"))
        .await
        .expect("create tab");

    let snapshot = handle
        .capture_snapshot(
            tab.tab_id,
            None,
            None,
            &SnapshotRequest {
                include_non_interactive: false,
                max_elements: 50,
                max_text_len: 100,
                max_depth: 8,
                root_element_id: None,
                viewport_only: false,
                focus: None,
            },
        )
        .await
        .expect("snapshot");
    let element_id = snapshot.elements[0].element_id;

    let click_outcome = handle
        .click(tab.tab_id, element_id, snapshot.document_revision)
        .await
        .expect("click");
    assert!(click_outcome.performed);

    let hover_outcome = handle
        .hover(tab.tab_id, element_id, snapshot.document_revision)
        .await
        .expect("hover");
    assert!(hover_outcome.performed);

    let stale_hover_err = handle
        .hover(tab.tab_id, element_id, snapshot.document_revision.next())
        .await
        .expect_err("hover with stale revision should fail");
    assert_eq!(stale_hover_err.error_code(), "STALE_ELEMENT");

    let select_outcome = handle
        .select(
            tab.tab_id,
            element_id,
            snapshot.document_revision,
            SelectRequest {
                element_id: String::new(),
                value: Some("opt_1".to_owned()),
                label: None,
                index: None,
            },
        )
        .await
        .expect("select");
    assert!(select_outcome.performed);

    let invalid_select = handle
        .select(
            tab.tab_id,
            element_id,
            snapshot.document_revision,
            SelectRequest {
                element_id: String::new(),
                value: Some("opt_1".to_owned()),
                label: Some("Option 1".to_owned()),
                index: None,
            },
        )
        .await
        .expect_err("mutually exclusive select criteria");
    assert_eq!(invalid_select.error_code(), "INVALID_ARGUMENT");

    let wait_outcome = handle
        .wait(
            tab.tab_id,
            WaitRequest {
                condition: BridgeWaitCondition::DomReady,
                timeout_ms: 100,
            },
        )
        .await
        .expect("wait");
    assert!(wait_outcome.performed);

    let wait_enabled = handle
        .wait_element_enabled(tab.tab_id, element_id, 100)
        .await
        .expect("wait_element_enabled");
    assert!(wait_enabled.performed);

    let shot = handle
        .capture_screenshot(
            tab.tab_id,
            None,
            None,
            ScreenshotOptions {
                format: ScreenshotFormat::Png,
                limits: ScreenshotLimits::default(),
                ..Default::default()
            },
        )
        .await
        .expect("screenshot");
    assert!(!shot.bytes.is_empty());

    let annotated_shot = handle
        .capture_screenshot(
            tab.tab_id,
            None,
            None,
            ScreenshotOptions {
                format: ScreenshotFormat::Png,
                limits: ScreenshotLimits::default(),
                annotate: true,
                ..Default::default()
            },
        )
        .await
        .expect("annotated screenshot");
    assert_eq!(
        annotated_shot.document_revision,
        Some(snapshot.document_revision)
    );
    assert_eq!(annotated_shot.annotations.len(), 1);
    assert_eq!(
        annotated_shot.annotations[0].element_id,
        element_id.to_string()
    );

    // Navigating invalidates the previous snapshot's element ID before reaching the engine.
    handle
        .navigate(tab.tab_id, "https://example.com/other")
        .await
        .expect("navigate");
    let clicks_before = log
        .lock()
        .unwrap()
        .iter()
        .filter(|(op, _)| op == "click")
        .count();
    let stale_err = handle
        .click(tab.tab_id, element_id, snapshot.document_revision)
        .await
        .expect_err("stale element must be rejected");
    assert_eq!(stale_err.error_code(), "STALE_ELEMENT");
    let clicks_after = log
        .lock()
        .unwrap()
        .iter()
        .filter(|(op, _)| op == "click")
        .count();
    assert_eq!(clicks_before, clicks_after);

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test]
async fn browser_handle_syncs_engine_initiated_navigation_for_list_state_and_history() {
    struct LinkClickEngine {
        inner: MockEngine,
    }

    impl BrowserEngine for LinkClickEngine {
        fn capabilities(&self) -> EngineCapabilities {
            self.inner.capabilities()
        }
        fn engine_info(&self) -> EngineInfo {
            self.inner.engine_info()
        }
        fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
            let state = self.inner.create_tab(initial_url)?;
            let _ = self.inner.set_tab_snapshot(
                state.tab_id,
                RawSnapshot {
                    url: state.url.clone(),
                    title: state.title.clone(),
                    elements: vec![RawBridgeElement {
                        bridge_id: "b1".to_owned(),
                        role: "link".to_owned(),
                        name: Some("Next".to_owned()),
                        text: Some("Next".to_owned()),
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
            );
            Ok(state)
        }
        fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
            self.inner.close_tab(tab_id)
        }
        fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
            self.inner.focus_tab(tab_id)
        }
        fn list_tabs(&self) -> Result<Vec<TabState>, BrowserError> {
            self.inner.list_tabs()
        }
        fn navigate(
            &mut self,
            tab_id: TabId,
            url: &str,
        ) -> Result<NavigationOutcome, BrowserError> {
            self.inner.navigate(tab_id, url)
        }
        fn reload(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
            self.inner.reload(tab_id)
        }
        fn go_back(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
            self.inner.go_back(tab_id)
        }
        fn go_forward(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
            self.inner.go_forward(tab_id)
        }
        fn tab_state(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
            self.inner.tab_state(tab_id)
        }
        fn eval_bridge(
            &mut self,
            tab_id: TabId,
            request: &BridgeRequest,
        ) -> Result<BridgeResponse, BrowserError> {
            self.inner.eval_bridge(tab_id, request)
        }
        fn capture_snapshot(
            &mut self,
            tab_id: TabId,
            options: &SnapshotRequest,
        ) -> Result<RawSnapshot, BrowserError> {
            self.inner.capture_snapshot(tab_id, options)
        }

        fn read_page(
            &mut self,
            tab_id: TabId,
            options: &ReadRequest,
        ) -> Result<RawReadResult, BrowserError> {
            self.inner.read_page(tab_id, options)
        }
        fn click(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            let mut outcome = self.inner.click(tab_id, element_id)?;
            self.inner.navigate(tab_id, "https://example.com/clicked")?;
            outcome.navigation_observed = true;
            Ok(outcome)
        }
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.drag(tab_id, request)
        }
        fn type_text(
            &mut self,
            tab_id: TabId,
            request: &TypeRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.type_text(tab_id, request)
        }
        fn press_key(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::PressKeyRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.press_key(tab_id, request)
        }
        fn scroll(
            &mut self,
            tab_id: TabId,
            request: &ScrollRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.scroll(tab_id, request)
        }
        fn select(
            &mut self,
            tab_id: TabId,
            request: &SelectRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.select(tab_id, request)
        }
        fn wait(
            &mut self,
            tab_id: TabId,
            request: &WaitRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.wait(tab_id, request)
        }
        fn capture_screenshot(
            &mut self,
            tab_id: TabId,
            options: &ScreenshotOptions,
        ) -> Result<ScreenshotData, BrowserError> {
            self.inner.capture_screenshot(tab_id, options)
        }
        fn resize_window(
            &mut self,
            width: u32,
            height: u32,
        ) -> Result<browser_engine::WindowSize, BrowserError> {
            self.inner.resize_window(width, height)
        }
        fn respond_dialog(
            &mut self,
            tab_id: TabId,
            response: &browser_domain::DialogResponse,
        ) -> Result<(), BrowserError> {
            self.inner.respond_dialog(tab_id, response)
        }
    }

    let (handle, actor_thread) = EngineActor::spawn_thread(16, || LinkClickEngine {
        inner: MockEngine::new(),
    })
    .expect("valid actor");

    let tab = handle
        .create_tab(Some("https://example.com/start"))
        .await
        .expect("create tab");
    let snap = handle
        .capture_snapshot(
            tab.tab_id,
            None,
            None,
            &SnapshotRequest {
                include_non_interactive: false,
                max_elements: 50,
                max_text_len: 100,
                max_depth: 8,
                root_element_id: None,
                viewport_only: false,
                focus: None,
            },
        )
        .await
        .expect("snapshot");
    let element_id = snap.elements[0].element_id;

    handle
        .click(tab.tab_id, element_id, snap.document_revision)
        .await
        .expect("click");

    let state = handle.tab_state(tab.tab_id).await.expect("tab_state");
    assert_eq!(state.url, "https://example.com/clicked");
    assert!(state.can_go_back);

    let tabs = handle.list_tabs().await.expect("list_tabs");
    assert_eq!(tabs[0].url, "https://example.com/clicked");
    assert!(tabs[0].can_go_back);

    let back = handle.go_back(tab.tab_id).await.expect("go_back");
    assert!(back.navigated);
    assert_eq!(back.url, "https://example.com/start");

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test]
async fn press_key_validates_revision_with_and_without_element_id() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let log_for_actor = Arc::clone(&log);

    let (handle, actor_thread) = EngineActor::spawn_thread(16, move || {
        let mut spy = SpyMockEngine::new(log_for_actor);
        spy.default_snapshot = Some(RawSnapshot {
            url: "https://example.com".to_owned(),
            title: "Example".to_owned(),
            elements: vec![RawBridgeElement {
                bridge_id: "b1".to_owned(),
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
        });
        spy
    })
    .expect("valid actor");
    let tab = handle
        .create_tab(Some("https://example.com"))
        .await
        .expect("create tab");
    let snap = handle
        .capture_snapshot(
            tab.tab_id,
            None,
            None,
            &SnapshotRequest {
                include_non_interactive: false,
                max_elements: 50,
                max_text_len: 100,
                max_depth: 8,
                root_element_id: None,
                viewport_only: false,
                focus: None,
            },
        )
        .await
        .expect("snapshot");
    let el = snap.elements[0].element_id;

    let ok_focused = handle
        .press_key(
            tab.tab_id,
            None,
            snap.document_revision,
            page_bridge::PressKeyRequest {
                key: "Escape".to_owned(),
                modifiers: vec![],
                element_id: None,
            },
        )
        .await
        .expect("press_key without element_id should succeed");
    assert!(ok_focused.performed);

    let ok_targeted = handle
        .press_key(
            tab.tab_id,
            Some(el),
            snap.document_revision,
            page_bridge::PressKeyRequest {
                key: "Enter".to_owned(),
                modifiers: vec![page_bridge::KeyModifier::Meta],
                element_id: None,
            },
        )
        .await
        .expect("press_key with element_id should succeed");
    assert!(ok_targeted.performed);

    let stale_rev = snap.document_revision.next();
    let stale_no_el = handle
        .press_key(
            tab.tab_id,
            None,
            stale_rev,
            page_bridge::PressKeyRequest {
                key: "Escape".to_owned(),
                modifiers: vec![],
                element_id: None,
            },
        )
        .await;
    assert!(matches!(
        stale_no_el,
        Err(BrowserError::StaleElement { .. })
    ));

    let stale_with_el = handle
        .press_key(
            tab.tab_id,
            Some(el),
            stale_rev,
            page_bridge::PressKeyRequest {
                key: "Enter".to_owned(),
                modifiers: vec![],
                element_id: None,
            },
        )
        .await;
    assert!(matches!(
        stale_with_el,
        Err(BrowserError::StaleElement { .. })
    ));

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test]
async fn drag_validates_target_delta_and_revisions() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let log_for_actor = Arc::clone(&log);

    let (handle, actor_thread) = EngineActor::spawn_thread(16, move || {
        let mut spy = SpyMockEngine::new(log_for_actor);
        spy.default_snapshot = Some(RawSnapshot {
            url: "https://example.com".to_owned(),
            title: "Example".to_owned(),
            elements: vec![
                RawBridgeElement {
                    bridge_id: "b_src".to_owned(),
                    role: "listitem".to_owned(),
                    name: Some("Item 1".to_owned()),
                    text: None,
                    visible: true,
                    enabled: true,
                    checked: None,
                    selected: None,
                    sensitive: false,
                    input_type: None,
                    value: None,
                    frame_id: None,
                },
                RawBridgeElement {
                    bridge_id: "b_dst".to_owned(),
                    role: "region".to_owned(),
                    name: Some("Drop Zone".to_owned()),
                    text: None,
                    visible: true,
                    enabled: true,
                    checked: None,
                    selected: None,
                    sensitive: false,
                    input_type: None,
                    value: None,
                    frame_id: None,
                },
            ],
            truncated: false,
            warnings: vec![],
        });
        spy
    })
    .expect("valid actor");
    let tab = handle
        .create_tab(Some("https://example.com"))
        .await
        .expect("create tab");
    let snap = handle
        .capture_snapshot(
            tab.tab_id,
            None,
            None,
            &SnapshotRequest {
                include_non_interactive: false,
                max_elements: 50,
                max_text_len: 100,
                max_depth: 8,
                root_element_id: None,
                viewport_only: false,
                focus: None,
            },
        )
        .await
        .expect("snapshot");
    let el_src = snap.elements[0].element_id;
    let el_dst = snap.elements[1].element_id;

    let ok_target = handle
        .drag(
            tab.tab_id,
            el_src,
            Some(el_dst),
            snap.document_revision,
            page_bridge::DragRequest {
                source_element_id: String::new(),
                target_element_id: None,
                delta_x: None,
                delta_y: None,
            },
        )
        .await
        .expect("drag with target_element_id should succeed");
    assert!(ok_target.performed);

    let ok_delta = handle
        .drag(
            tab.tab_id,
            el_src,
            None,
            snap.document_revision,
            page_bridge::DragRequest {
                source_element_id: String::new(),
                target_element_id: None,
                delta_x: Some(100),
                delta_y: Some(-50),
            },
        )
        .await
        .expect("drag with delta_x/delta_y should succeed");
    assert!(ok_delta.performed);

    let invalid_both = handle
        .drag(
            tab.tab_id,
            el_src,
            Some(el_dst),
            snap.document_revision,
            page_bridge::DragRequest {
                source_element_id: String::new(),
                target_element_id: None,
                delta_x: Some(10),
                delta_y: None,
            },
        )
        .await
        .expect_err("both target and delta should fail");
    assert_eq!(invalid_both.error_code(), "INVALID_ARGUMENT");

    let stale = handle
        .drag(
            tab.tab_id,
            el_src,
            None,
            snap.document_revision.next(),
            page_bridge::DragRequest {
                source_element_id: String::new(),
                target_element_id: None,
                delta_x: Some(10),
                delta_y: None,
            },
        )
        .await;
    assert!(matches!(stale, Err(BrowserError::StaleElement { .. })));

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test]
async fn browser_handle_surfaces_pending_dialog_in_events_tabs_and_snapshot_and_resolves() {
    use browser_core::BrowserEvent;
    use browser_domain::{DialogAction, DialogInfo, DialogKind, DialogResponse};
    use page_bridge::RawBridgeElement;

    struct DialogTriggerEngine {
        inner: MockEngine,
    }
    impl BrowserEngine for DialogTriggerEngine {
        fn capabilities(&self) -> browser_domain::EngineCapabilities {
            self.inner.capabilities()
        }
        fn engine_info(&self) -> browser_engine::EngineInfo {
            self.inner.engine_info()
        }
        fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
            let state = self.inner.create_tab(initial_url)?;
            self.inner.set_tab_snapshot(
                state.tab_id,
                RawSnapshot {
                    url: state.url.clone(),
                    title: "Dialog Test".to_owned(),
                    elements: vec![RawBridgeElement {
                        bridge_id: "b_btn".to_owned(),
                        role: "button".to_owned(),
                        name: Some("Open".to_owned()),
                        text: Some("Open".to_owned()),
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
            )?;
            Ok(state)
        }
        fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
            self.inner.close_tab(tab_id)
        }
        fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
            self.inner.focus_tab(tab_id)
        }
        fn list_tabs(&self) -> Result<Vec<TabState>, BrowserError> {
            self.inner.list_tabs()
        }
        fn navigate(
            &mut self,
            tab_id: TabId,
            url: &str,
        ) -> Result<NavigationOutcome, BrowserError> {
            self.inner.navigate(tab_id, url)
        }
        fn reload(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
            self.inner.reload(tab_id)
        }
        fn go_back(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
            self.inner.go_back(tab_id)
        }
        fn go_forward(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
            self.inner.go_forward(tab_id)
        }
        fn tab_state(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
            self.inner.tab_state(tab_id)
        }
        fn eval_bridge(
            &mut self,
            tab_id: TabId,
            request: &BridgeRequest,
        ) -> Result<BridgeResponse, BrowserError> {
            self.inner.eval_bridge(tab_id, request)
        }
        fn capture_snapshot(
            &mut self,
            tab_id: TabId,
            options: &SnapshotRequest,
        ) -> Result<RawSnapshot, BrowserError> {
            self.inner.capture_snapshot(tab_id, options)
        }

        fn read_page(
            &mut self,
            tab_id: TabId,
            options: &ReadRequest,
        ) -> Result<RawReadResult, BrowserError> {
            self.inner.read_page(tab_id, options)
        }
        fn click(
            &mut self,
            tab_id: TabId,
            _element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.open_dialog(
                tab_id,
                DialogInfo::new(DialogKind::Confirm, "Proceed?", None),
            )?;
            Ok(ActionOutcome {
                performed: true,
                navigation_observed: false,
                dom_changed: false,
                effect: None,
            })
        }
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.drag(tab_id, request)
        }
        fn type_text(
            &mut self,
            tab_id: TabId,
            request: &TypeRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.type_text(tab_id, request)
        }
        fn press_key(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::PressKeyRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.press_key(tab_id, request)
        }
        fn scroll(
            &mut self,
            tab_id: TabId,
            request: &ScrollRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.scroll(tab_id, request)
        }
        fn select(
            &mut self,
            tab_id: TabId,
            request: &SelectRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.select(tab_id, request)
        }
        fn wait(
            &mut self,
            tab_id: TabId,
            request: &WaitRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.wait(tab_id, request)
        }
        fn capture_screenshot(
            &mut self,
            tab_id: TabId,
            options: &ScreenshotOptions,
        ) -> Result<ScreenshotData, BrowserError> {
            self.inner.capture_screenshot(tab_id, options)
        }
        fn resize_window(
            &mut self,
            width: u32,
            height: u32,
        ) -> Result<browser_engine::WindowSize, BrowserError> {
            self.inner.resize_window(width, height)
        }
        fn respond_dialog(
            &mut self,
            tab_id: TabId,
            response: &DialogResponse,
        ) -> Result<(), BrowserError> {
            self.inner.respond_dialog(tab_id, response)
        }
    }

    let (handle, actor_thread) = EngineActor::spawn_thread(16, || DialogTriggerEngine {
        inner: MockEngine::new(),
    })
    .expect("valid actor");
    let mut events = handle.event_bus().subscribe();
    let tab = handle
        .create_tab(Some("https://dialog.test"))
        .await
        .unwrap();
    let _ = events.recv().await.unwrap(); // TabCreated

    // Respond when no dialog is active -> INVALID_ARGUMENT.
    let err = handle
        .respond_dialog(
            tab.tab_id,
            DialogResponse {
                action: DialogAction::Dismiss,
                prompt_text: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.error_code(), "INVALID_ARGUMENT");

    // Snapshot and click the button to open a confirm dialog.
    let snap = handle
        .capture_snapshot(
            tab.tab_id,
            None,
            None,
            &SnapshotRequest {
                include_non_interactive: false,
                max_elements: 100,
                max_text_len: 200,
                max_depth: 16,
                root_element_id: None,
                viewport_only: false,
                focus: None,
            },
        )
        .await
        .unwrap();
    let el_id = snap.elements[0].element_id;
    handle
        .click(tab.tab_id, el_id, snap.document_revision)
        .await
        .unwrap();

    // list_tabs surfaces pending_dialog and emits BrowserEvent::DialogOpened.
    let tabs = handle.list_tabs().await.unwrap();
    assert_eq!(tabs.len(), 1);
    let pending = tabs[0].pending_dialog.as_ref().expect("pending_dialog");
    assert_eq!(pending.kind, DialogKind::Confirm);
    assert_eq!(pending.message, "Proceed?");

    let ev = events.recv().await.unwrap();
    assert!(matches!(
        ev,
        BrowserEvent::DialogOpened {
            tab_id,
            dialog: DialogInfo {
                kind: DialogKind::Confirm,
                ..
            },
        } if tab_id == tab.tab_id
    ));

    // capture_snapshot surfaces pending dialog in warnings.
    let snap_with_dialog = handle
        .capture_snapshot(
            tab.tab_id,
            None,
            None,
            &SnapshotRequest {
                include_non_interactive: false,
                max_elements: 100,
                max_text_len: 200,
                max_depth: 16,
                root_element_id: None,
                viewport_only: false,
                focus: None,
            },
        )
        .await
        .unwrap();
    assert!(snap_with_dialog
        .warnings
        .iter()
        .any(|w| w.contains("pending_dialog") && w.contains("Proceed?")));

    // Resolving the dialog clears pending_dialog.
    handle
        .respond_dialog(
            tab.tab_id,
            DialogResponse {
                action: DialogAction::Accept,
                prompt_text: None,
            },
        )
        .await
        .unwrap();
    let tabs_after = handle.list_tabs().await.unwrap();
    assert!(tabs_after[0].pending_dialog.is_none());

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test]
async fn read_page_resolves_root_element_id_rejects_stale_and_bounds_max_chars() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let (handle, actor_thread) = EngineActor::spawn_thread(16, move || {
        let mut spy = SpyMockEngine::new(log);
        spy.default_snapshot = Some(RawSnapshot {
            url: "https://example.test".to_owned(),
            title: "Article".to_owned(),
            elements: vec![RawBridgeElement {
                bridge_id: "b_main".to_owned(),
                role: "main".to_owned(),
                name: Some("Main".to_owned()),
                text: None,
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
        });
        spy
    })
    .expect("valid actor");
    let tab = handle
        .create_tab(Some("https://example.test"))
        .await
        .unwrap();
    let snap = handle
        .capture_snapshot(
            tab.tab_id,
            None,
            None,
            &SnapshotRequest {
                include_non_interactive: true,
                max_elements: 50,
                max_text_len: 100,
                max_depth: 8,
                root_element_id: None,
                viewport_only: false,
                focus: None,
            },
        )
        .await
        .unwrap();
    let root_el = snap.elements[0].element_id;

    // Missing expected_revision with root_element_id is rejected.
    let err = handle
        .read_page(
            tab.tab_id,
            Some(root_el),
            None,
            &ReadRequest {
                max_chars: 1024,
                include_links: true,
                root_element_id: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.error_code(), "INVALID_ARGUMENT");

    // Valid root_element_id + expected_revision succeeds.
    let read = handle
        .read_page(
            tab.tab_id,
            Some(root_el),
            Some(snap.document_revision),
            &ReadRequest {
                max_chars: 1024,
                include_links: true,
                root_element_id: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(read.tab_id, tab.tab_id);
    assert!(!read.truncated);

    // Navigating bumps revision and makes root_el stale.
    handle
        .navigate(tab.tab_id, "https://example.test/next")
        .await
        .unwrap();
    let stale_err = handle
        .read_page(
            tab.tab_id,
            Some(root_el),
            Some(snap.document_revision),
            &ReadRequest {
                max_chars: 1024,
                include_links: true,
                root_element_id: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(stale_err.error_code(), "STALE_ELEMENT");

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test]
async fn capture_snapshot_resolves_root_element_id_rejects_stale_and_forwards_viewport_only() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let (handle, actor_thread) = EngineActor::spawn_thread(16, move || {
        let mut spy = SpyMockEngine::new(log);
        spy.default_snapshot = Some(RawSnapshot {
            url: "https://example.test".to_owned(),
            title: "Scoped".to_owned(),
            elements: vec![RawBridgeElement {
                bridge_id: "b_modal".to_owned(),
                role: "dialog".to_owned(),
                name: Some("Modal".to_owned()),
                text: None,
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
        });
        spy
    })
    .expect("valid actor");
    let tab = handle
        .create_tab(Some("https://example.test"))
        .await
        .unwrap();
    let base_req = SnapshotRequest {
        include_non_interactive: true,
        max_elements: 50,
        max_text_len: 100,
        max_depth: 8,
        root_element_id: None,
        viewport_only: false,
        focus: None,
    };
    let snap = handle
        .capture_snapshot(tab.tab_id, None, None, &base_req)
        .await
        .unwrap();
    let root_el = snap.elements[0].element_id;

    // Missing expected_revision with root_element_id is rejected.
    let err = handle
        .capture_snapshot(tab.tab_id, Some(root_el), None, &base_req)
        .await
        .unwrap_err();
    assert_eq!(err.error_code(), "INVALID_ARGUMENT");

    // Valid root_element_id + expected_revision + viewport_only succeeds.
    let scoped_req = SnapshotRequest {
        viewport_only: true,
        ..base_req.clone()
    };
    let scoped_snap = handle
        .capture_snapshot(
            tab.tab_id,
            Some(root_el),
            Some(snap.document_revision),
            &scoped_req,
        )
        .await
        .unwrap();
    assert_eq!(scoped_snap.tab_id, tab.tab_id);

    // Navigating bumps revision and makes root_el stale.
    handle
        .navigate(tab.tab_id, "https://example.test/next")
        .await
        .unwrap();
    let stale_err = handle
        .capture_snapshot(
            tab.tab_id,
            Some(root_el),
            Some(snap.document_revision),
            &scoped_req,
        )
        .await
        .unwrap_err();
    assert_eq!(stale_err.error_code(), "STALE_ELEMENT");

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test]
async fn capture_snapshot_since_returns_diff_and_clears_cache_on_navigation() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let (handle, actor_thread) = EngineActor::spawn_thread(16, move || {
        let mut spy = SpyMockEngine::new(log);
        spy.default_snapshot = Some(RawSnapshot {
            url: "https://example.test/spa".to_owned(),
            title: "SPA".to_owned(),
            elements: vec![RawBridgeElement {
                bridge_id: "b_btn".to_owned(),
                role: "button".to_owned(),
                name: Some("Save".to_owned()),
                text: None,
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
        });
        spy
    })
    .expect("valid actor");
    let tab = handle
        .create_tab(Some("https://example.test/spa"))
        .await
        .unwrap();
    let req = SnapshotRequest {
        include_non_interactive: false,
        max_elements: 50,
        max_text_len: 100,
        max_depth: 8,
        root_element_id: None,
        viewport_only: false,
        focus: None,
    };

    // 1. Initial full snapshot populates cache.
    let first = handle
        .capture_snapshot_since(tab.tab_id, None, None, None, &req)
        .await
        .unwrap();
    let (rev1, save_btn_id) = match first {
        SnapshotOutcome::Full(s) => {
            assert!(s.diff_fallback.is_none());
            (s.document_revision, s.elements[0].element_id)
        }
        SnapshotOutcome::Diff(_) => {
            unreachable!("expected full snapshot when since_revision is None")
        }
    };

    // 2. Subsequent snapshot with since_revision = rev1 returns diff.
    let second = handle
        .capture_snapshot_since(tab.tab_id, None, None, Some(rev1), &req)
        .await
        .unwrap();
    let diff = match second {
        SnapshotOutcome::Diff(diff) => Some(diff),
        SnapshotOutcome::Full(_) => None,
    }
    .expect("expected diff when since_revision is cached");
    assert!(diff.diff_mode);
    assert_eq!(diff.base_revision, rev1);
    assert_eq!(diff.document_revision, rev1);
    assert!(diff.added.is_empty());
    assert!(diff.changed.is_empty());
    assert!(diff.removed.is_empty());

    // Unchanged element's baseline element_id must remain active and resolvable after diff!
    handle
        .resolve_element(tab.tab_id, save_btn_id, rev1)
        .await
        .expect("unchanged element_id from baseline must remain resolvable after diff");

    // 3. Navigation clears per-tab snapshot cache -> fallback to full snapshot.
    handle
        .navigate(tab.tab_id, "https://example.test/other")
        .await
        .unwrap();
    let after_nav = handle
        .capture_snapshot_since(tab.tab_id, None, None, Some(rev1), &req)
        .await
        .unwrap();
    let s = match after_nav {
        SnapshotOutcome::Full(s) => Some(s),
        SnapshotOutcome::Diff(_) => None,
    }
    .expect("expected full fallback after navigation");
    assert_eq!(s.diff_fallback.as_deref(), Some("revision_unavailable"));

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test]
async fn capture_snapshot_since_isolates_scoped_and_filtered_snapshots_from_full_cache() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let (handle, actor_thread) = EngineActor::spawn_thread(16, move || {
        let mut spy = SpyMockEngine::new(log);
        spy.default_snapshot = Some(RawSnapshot {
            url: "https://example.test/spa".to_owned(),
            title: "SPA".to_owned(),
            elements: vec![RawBridgeElement {
                bridge_id: "b_btn".to_owned(),
                role: "button".to_owned(),
                name: Some("Save".to_owned()),
                text: None,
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
        });
        spy
    })
    .expect("valid actor");
    let tab = handle
        .create_tab(Some("https://example.test/spa"))
        .await
        .unwrap();
    let full_req = SnapshotRequest {
        include_non_interactive: false,
        max_elements: 50,
        max_text_len: 100,
        max_depth: 8,
        root_element_id: None,
        viewport_only: false,
        focus: None,
    };

    // 1. Baseline full snapshot populates cache.
    let first = handle
        .capture_snapshot_since(tab.tab_id, None, None, None, &full_req)
        .await
        .unwrap();
    let rev1 = match first {
        SnapshotOutcome::Full(s) => Some(s.document_revision),
        SnapshotOutcome::Diff(_) => None,
    }
    .expect("expected full snapshot");

    // 2. viewport_only snapshot with since_revision falls back to Full and does not overwrite cache.
    let viewport_req = SnapshotRequest {
        viewport_only: true,
        ..full_req.clone()
    };
    let viewport_res = handle
        .capture_snapshot_since(tab.tab_id, None, None, Some(rev1), &viewport_req)
        .await
        .unwrap();
    let vp_snap = match viewport_res {
        SnapshotOutcome::Full(s) => Some(s),
        SnapshotOutcome::Diff(_) => None,
    }
    .expect("viewport_only snapshot must not diff against full cache");
    assert_eq!(
        vp_snap.diff_fallback.as_deref(),
        Some("revision_unavailable")
    );

    // 3. Different include_non_interactive also falls back to Full.
    let non_interactive_req = SnapshotRequest {
        include_non_interactive: true,
        ..full_req.clone()
    };
    let ni_res = handle
        .capture_snapshot_since(tab.tab_id, None, None, Some(rev1), &non_interactive_req)
        .await
        .unwrap();
    let ni_snap = match ni_res {
        SnapshotOutcome::Full(s) => Some(s),
        SnapshotOutcome::Diff(_) => None,
    }
    .expect("mismatched include_non_interactive must not diff against cache");
    assert_eq!(
        ni_snap.diff_fallback.as_deref(),
        Some("revision_unavailable")
    );

    // 4. Subsequent compatible full snapshot still hits the original full-page baseline.
    let full_again = handle
        .capture_snapshot_since(tab.tab_id, None, None, Some(rev1), &full_req)
        .await
        .unwrap();
    assert!(matches!(full_again, SnapshotOutcome::Diff(_)));

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test]
async fn ensure_tab_revision_validates_current_revision_and_rejects_stale_or_missing() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let log_for_actor = Arc::clone(&log);
    let (handle, actor_thread) =
        EngineActor::spawn_thread(16, move || SpyMockEngine::new(log_for_actor))
            .expect("valid actor");

    let tab = handle
        .create_tab(Some("https://example.com"))
        .await
        .expect("create tab");

    handle
        .ensure_tab_revision(tab.tab_id, tab.revision)
        .await
        .expect("matching revision should succeed");

    let stale_err = handle
        .ensure_tab_revision(tab.tab_id, tab.revision.next())
        .await
        .expect_err("mismatched revision should fail");
    assert_eq!(stale_err.error_code(), "STALE_ELEMENT");

    let missing_tab = TabId::generate(&mut browser_domain::DeterministicRandom::new(99));
    let not_found_err = handle
        .ensure_tab_revision(missing_tab, tab.revision)
        .await
        .expect_err("unknown tab should fail");
    assert_eq!(not_found_err.error_code(), "TAB_NOT_FOUND");

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test]
async fn action_outcome_forwards_effect_through_browser_handle() {
    use page_bridge::{ActionEffect, AriaChange};

    struct EffectEngine {
        inner: MockEngine,
    }

    impl BrowserEngine for EffectEngine {
        fn engine_info(&self) -> browser_engine::EngineInfo {
            self.inner.engine_info()
        }
        fn capabilities(&self) -> EngineCapabilities {
            self.inner.capabilities()
        }
        fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
            self.inner.create_tab(initial_url)
        }
        fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
            self.inner.focus_tab(tab_id)
        }
        fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
            self.inner.close_tab(tab_id)
        }
        fn list_tabs(&self) -> Result<Vec<TabState>, BrowserError> {
            self.inner.list_tabs()
        }
        fn navigate(
            &mut self,
            tab_id: TabId,
            url: &str,
        ) -> Result<NavigationOutcome, BrowserError> {
            self.inner.navigate(tab_id, url)
        }
        fn go_back(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
            self.inner.go_back(tab_id)
        }
        fn go_forward(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
            self.inner.go_forward(tab_id)
        }
        fn reload(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
            self.inner.reload(tab_id)
        }
        fn tab_state(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
            self.inner.tab_state(tab_id)
        }
        fn eval_bridge(
            &mut self,
            tab_id: TabId,
            request: &BridgeRequest,
        ) -> Result<BridgeResponse, BrowserError> {
            self.inner.eval_bridge(tab_id, request)
        }
        fn capture_snapshot(
            &mut self,
            tab_id: TabId,
            _options: &SnapshotRequest,
        ) -> Result<RawSnapshot, BrowserError> {
            let _ = self.inner.tab_state(tab_id)?;
            Ok(RawSnapshot {
                url: "https://example.com".to_owned(),
                title: "Example".to_owned(),
                elements: vec![RawBridgeElement {
                    bridge_id: "b_17".to_owned(),
                    role: "gridcell".to_owned(),
                    name: Some("January 17, 2026".to_owned()),
                    text: Some("17".to_owned()),
                    visible: true,
                    enabled: true,
                    checked: None,
                    selected: Some(false),
                    sensitive: false,
                    input_type: None,
                    value: None,
                    frame_id: None,
                }],
                truncated: false,
                warnings: vec![],
            })
        }
        fn read_page(
            &mut self,
            tab_id: TabId,
            options: &page_bridge::ReadRequest,
        ) -> Result<page_bridge::RawReadResult, BrowserError> {
            self.inner.read_page(tab_id, options)
        }
        fn click(
            &mut self,
            tab_id: TabId,
            _element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            let _ = self.inner.tab_state(tab_id)?;
            Ok(ActionOutcome {
                performed: true,
                navigation_observed: false,
                dom_changed: true,
                effect: Some(ActionEffect {
                    target_state_changed: true,
                    aria_changes: vec![AriaChange {
                        target: Some("gridcell: January 17, 2026".to_owned()),
                        attribute: "aria-selected".to_owned(),
                        before: Some("false".to_owned()),
                        after: Some("true".to_owned()),
                    }],
                    value_after: None,
                    focus_changed: true,
                    new_popups: vec![],
                }),
            })
        }
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.drag(tab_id, request)
        }
        fn type_text(
            &mut self,
            tab_id: TabId,
            request: &TypeRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.type_text(tab_id, request)
        }
        fn press_key(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::PressKeyRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.press_key(tab_id, request)
        }
        fn scroll(
            &mut self,
            tab_id: TabId,
            request: &ScrollRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.scroll(tab_id, request)
        }
        fn select(
            &mut self,
            tab_id: TabId,
            request: &SelectRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.select(tab_id, request)
        }
        fn wait(
            &mut self,
            tab_id: TabId,
            request: &WaitRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.wait(tab_id, request)
        }
        fn capture_screenshot(
            &mut self,
            tab_id: TabId,
            options: &ScreenshotOptions,
        ) -> Result<ScreenshotData, BrowserError> {
            self.inner.capture_screenshot(tab_id, options)
        }
        fn resize_window(
            &mut self,
            width: u32,
            height: u32,
        ) -> Result<browser_engine::WindowSize, BrowserError> {
            self.inner.resize_window(width, height)
        }
        fn upload_files(
            &mut self,
            tab_id: TabId,
            element_id: &str,
            paths: &[String],
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.upload_files(tab_id, element_id, paths)
        }
        fn respond_dialog(
            &mut self,
            tab_id: TabId,
            response: &browser_domain::DialogResponse,
        ) -> Result<(), BrowserError> {
            self.inner.respond_dialog(tab_id, response)
        }
    }

    let (handle, actor_thread) = EngineActor::spawn_thread(32, move || EffectEngine {
        inner: MockEngine::new(),
    })
    .unwrap();
    let tab = handle
        .create_tab(Some("https://example.com"))
        .await
        .unwrap();
    let tab_id = tab.tab_id;
    let snap = handle
        .capture_snapshot(
            tab_id,
            None,
            None,
            &SnapshotRequest {
                include_non_interactive: false,
                max_elements: 100,
                max_text_len: 512,
                max_depth: 16,
                root_element_id: None,
                viewport_only: false,
                focus: None,
            },
        )
        .await
        .unwrap();
    let el_id = snap.elements[0].element_id;

    let outcome = handle
        .click(tab_id, el_id, snap.document_revision)
        .await
        .unwrap();
    assert!(outcome.dom_changed);
    let effect = outcome.effect.expect("effect must be forwarded");
    assert!(effect.target_state_changed);
    assert!(effect.focus_changed);
    assert_eq!(effect.aria_changes.len(), 1);
    assert_eq!(effect.aria_changes[0].attribute, "aria-selected");

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}

#[tokio::test]
async fn capture_snapshot_allows_dom_ready_fallback_with_loading_warning() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    struct LoadingStateEngine {
        inner: MockEngine,
        loading: Arc<AtomicBool>,
        dom_ready: Arc<AtomicBool>,
    }

    impl BrowserEngine for LoadingStateEngine {
        fn engine_info(&self) -> browser_engine::EngineInfo {
            self.inner.engine_info()
        }
        fn capabilities(&self) -> browser_domain::EngineCapabilities {
            self.inner.capabilities()
        }
        fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
            self.inner.create_tab(initial_url)
        }
        fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
            self.inner.close_tab(tab_id)
        }
        fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
            self.inner.focus_tab(tab_id)
        }
        fn list_tabs(&self) -> Result<Vec<TabState>, BrowserError> {
            let mut tabs = self.inner.list_tabs()?;
            for tab in &mut tabs {
                tab.loading = self.loading.load(Ordering::Relaxed);
                tab.dom_ready = self.dom_ready.load(Ordering::Relaxed);
            }
            Ok(tabs)
        }
        fn tab_state(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
            let mut state = self.inner.tab_state(tab_id)?;
            state.loading = self.loading.load(Ordering::Relaxed);
            state.dom_ready = self.dom_ready.load(Ordering::Relaxed);
            Ok(state)
        }
        fn navigate(
            &mut self,
            tab_id: TabId,
            url: &str,
        ) -> Result<browser_engine::NavigationOutcome, BrowserError> {
            self.inner.navigate(tab_id, url)
        }
        fn reload(
            &mut self,
            tab_id: TabId,
        ) -> Result<browser_engine::NavigationOutcome, BrowserError> {
            self.inner.reload(tab_id)
        }
        fn go_back(
            &mut self,
            tab_id: TabId,
        ) -> Result<browser_engine::NavigationOutcome, BrowserError> {
            self.inner.go_back(tab_id)
        }
        fn go_forward(
            &mut self,
            tab_id: TabId,
        ) -> Result<browser_engine::NavigationOutcome, BrowserError> {
            self.inner.go_forward(tab_id)
        }
        fn eval_bridge(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::BridgeRequest,
        ) -> Result<page_bridge::BridgeResponse, BrowserError> {
            self.inner.eval_bridge(tab_id, request)
        }
        fn capture_snapshot(
            &mut self,
            tab_id: TabId,
            options: &SnapshotRequest,
        ) -> Result<RawSnapshot, BrowserError> {
            self.inner.capture_snapshot(tab_id, options)
        }
        fn read_page(
            &mut self,
            tab_id: TabId,
            options: &page_bridge::ReadRequest,
        ) -> Result<page_bridge::RawReadResult, BrowserError> {
            self.inner.read_page(tab_id, options)
        }
        fn click(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.click(tab_id, element_id)
        }
        fn hover(
            &mut self,
            tab_id: TabId,
            element_id: &str,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.hover(tab_id, element_id)
        }
        fn drag(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::DragRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.drag(tab_id, request)
        }
        fn type_text(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::TypeRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.type_text(tab_id, request)
        }
        fn press_key(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::PressKeyRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.press_key(tab_id, request)
        }
        fn scroll(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::ScrollRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.scroll(tab_id, request)
        }
        fn select(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::SelectRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.select(tab_id, request)
        }
        fn wait(
            &mut self,
            tab_id: TabId,
            request: &page_bridge::WaitRequest,
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.wait(tab_id, request)
        }
        fn capture_screenshot(
            &mut self,
            tab_id: TabId,
            options: &browser_engine::ScreenshotOptions,
        ) -> Result<browser_engine::ScreenshotData, BrowserError> {
            self.inner.capture_screenshot(tab_id, options)
        }
        fn resize_window(
            &mut self,
            width: u32,
            height: u32,
        ) -> Result<browser_engine::WindowSize, BrowserError> {
            self.inner.resize_window(width, height)
        }
        fn respond_dialog(
            &mut self,
            tab_id: TabId,
            response: &browser_domain::DialogResponse,
        ) -> Result<(), BrowserError> {
            self.inner.respond_dialog(tab_id, response)
        }
        fn list_downloads(&self) -> Result<Vec<browser_domain::DownloadInfo>, BrowserError> {
            self.inner.list_downloads()
        }
        fn cancel_download(
            &mut self,
            download_id: browser_domain::DownloadId,
        ) -> Result<browser_domain::DownloadInfo, BrowserError> {
            self.inner.cancel_download(download_id)
        }
        fn upload_files(
            &mut self,
            tab_id: TabId,
            element_id: &str,
            paths: &[String],
        ) -> Result<ActionOutcome, BrowserError> {
            self.inner.upload_files(tab_id, element_id, paths)
        }
    }

    let loading = Arc::new(AtomicBool::new(false));
    let dom_ready = Arc::new(AtomicBool::new(true));
    let loading_clone = Arc::clone(&loading);
    let dom_ready_clone = Arc::clone(&dom_ready);

    let (handle, actor_thread) = EngineActor::spawn_thread(32, move || LoadingStateEngine {
        inner: MockEngine::new(),
        loading: loading_clone,
        dom_ready: dom_ready_clone,
    })
    .expect("valid actor");
    let tab = handle
        .create_tab(Some("https://example.com"))
        .await
        .expect("create tab");
    let tab_id = tab.tab_id;

    let req = SnapshotRequest {
        include_non_interactive: false,
        max_elements: 100,
        max_text_len: 512,
        max_depth: 16,
        root_element_id: None,
        viewport_only: false,
        focus: None,
    };

    // 1. loading:true, dom_ready:false -> NAVIGATION_IN_PROGRESS.
    loading.store(true, Ordering::Relaxed);
    dom_ready.store(false, Ordering::Relaxed);
    let err = handle
        .capture_snapshot(tab_id, None, None, &req)
        .await
        .expect_err("snapshot before dom_ready must fail");
    assert!(matches!(err, BrowserError::NavigationInProgress { .. }));

    // 2. loading:true, dom_ready:true -> snapshot succeeds with warnings:["loading"].
    dom_ready.store(true, Ordering::Relaxed);
    let snap = handle
        .capture_snapshot(tab_id, None, None, &req)
        .await
        .expect("snapshot after dom_ready must succeed");
    assert!(
        snap.warnings.iter().any(|w| w == "loading"),
        "expected 'loading' warning, got {:?}",
        snap.warnings
    );

    drop(handle);
    actor_thread.join().expect("actor thread joins cleanly");
}
