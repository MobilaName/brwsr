//! Reusable [`BrowserEngine`] contract test suite.
//!
//! Used by both `MockEngine` tests and native engine adapters (such as
//! `browser-engine-wry`) to verify uniform trait semantics across backends.

use browser_domain::{
    BrowserError, Capability, DeterministicRandom, DialogAction, DialogResponse, DocumentRevision,
    ScreenshotLimits, TabId,
};
use page_bridge::{
    BridgeOp, BridgeRequest, BridgeResult, BridgeWaitCondition, ClickRequest, DragRequest,
    KeyModifier, PressKeyRequest, ScrollDirection, ScrollRequest, SelectRequest, SnapshotRequest,
    TypeRequest, WaitRequest,
};

use crate::engine::BrowserEngine;
use crate::types::{ScreenshotFormat, ScreenshotOptions};

fn missing_tab_id() -> TabId {
    let mut rng = DeterministicRandom::new(999_999);
    TabId::generate(&mut rng)
}

fn default_snapshot_request() -> SnapshotRequest {
    SnapshotRequest {
        include_non_interactive: false,
        max_elements: 100,
        max_text_len: 200,
        max_depth: 16,
        root_element_id: None,
        viewport_only: false,
        focus: None,
    }
}

/// Runs the full [`BrowserEngine`] contract suite against `engine`.
///
/// Operations whose [`Capability`] is not declared by `engine.capabilities()`
/// are verified to return [`BrowserError::UnsupportedCapability`].
pub fn assert_browser_engine_contract<E: BrowserEngine>(engine: &mut E) {
    let info = engine.engine_info();
    assert!(!info.name.is_empty(), "engine_info.name must be non-empty");
    assert!(
        !info.version.is_empty(),
        "engine_info.version must be non-empty"
    );

    let caps = engine.capabilities();
    if caps.has(Capability::Tabs) && caps.has(Capability::State) {
        assert_tab_lifecycle_contract(engine);
    }
    if caps.has(Capability::Navigation) && caps.has(Capability::State) {
        assert_navigation_contract(engine);
    }
    assert_bridge_and_snapshot_contract(engine);
    assert_interactions_contract(engine);
    assert_screenshot_contract(engine);
    assert_dialog_contract(engine);
}

/// Verifies tab creation, listing, focus switching, closing, and URL validation.
pub fn assert_tab_lifecycle_contract<E: BrowserEngine>(engine: &mut E) {
    let Ok(t1) = engine.create_tab(None) else {
        unreachable!("create_tab(None) should succeed");
    };
    assert_eq!(t1.url, "about:blank");
    assert_eq!(t1.revision, DocumentRevision::FIRST);
    assert!(t1.active);
    assert!(!t1.can_go_back);
    assert!(!t1.can_go_forward);

    let Ok(t2) = engine.create_tab(Some("https://example.com")) else {
        unreachable!("create_tab(url) should succeed");
    };
    assert_ne!(t1.tab_id, t2.tab_id);
    assert_eq!(t2.url, "https://example.com");
    assert!(t2.active);

    let Ok(tabs) = engine.list_tabs() else {
        unreachable!("list_tabs should succeed");
    };
    assert_eq!(tabs.len(), 2);
    assert!(!tabs[0].active);
    assert!(tabs[1].active);

    let bad_url = engine.create_tab(Some("file:///etc/passwd"));
    assert!(matches!(bad_url, Err(BrowserError::InvalidArgument { .. })));

    assert!(engine.focus_tab(t1.tab_id).is_ok());
    let Ok(state1) = engine.tab_state(t1.tab_id) else {
        unreachable!("tab_state(t1) should succeed");
    };
    let Ok(state2) = engine.tab_state(t2.tab_id) else {
        unreachable!("tab_state(t2) should succeed");
    };
    assert!(state1.active);
    assert!(!state2.active);

    let unknown = missing_tab_id();
    assert_eq!(
        engine.focus_tab(unknown),
        Err(BrowserError::TabNotFound { tab_id: unknown })
    );

    assert!(engine.close_tab(t1.tab_id).is_ok());
    assert_eq!(
        engine.tab_state(t1.tab_id),
        Err(BrowserError::TabNotFound { tab_id: t1.tab_id })
    );
    assert_eq!(
        engine.close_tab(t1.tab_id),
        Err(BrowserError::TabNotFound { tab_id: t1.tab_id })
    );

    let Ok(remaining) = engine.list_tabs() else {
        unreachable!("list_tabs after close should succeed");
    };
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].tab_id, t2.tab_id);
    assert!(remaining[0].active);

    assert!(engine.close_tab(t2.tab_id).is_ok());
}

/// Verifies navigation, URL policy rejection, back/forward history, and reload.
pub fn assert_navigation_contract<E: BrowserEngine>(engine: &mut E) {
    let Ok(tab) = engine.create_tab(Some("https://start.test")) else {
        unreachable!("create_tab should succeed");
    };
    let rev0 = tab.revision;

    let Ok(nav1) = engine.navigate(tab.tab_id, "https://a.test") else {
        unreachable!("navigate a.test should succeed");
    };
    assert!(nav1.navigated);
    assert_eq!(nav1.url, "https://a.test");
    assert_eq!(nav1.revision, rev0.next());

    let Ok(nav2) = engine.navigate(tab.tab_id, "https://b.test") else {
        unreachable!("navigate b.test should succeed");
    };
    assert!(nav2.navigated);
    assert_eq!(nav2.revision, nav1.revision.next());

    let bad_nav = engine.navigate(tab.tab_id, "javascript:alert(1)");
    assert!(matches!(bad_nav, Err(BrowserError::InvalidArgument { .. })));
    let Ok(state) = engine.tab_state(tab.tab_id) else {
        unreachable!("tab_state should succeed");
    };
    assert_eq!(state.url, "https://b.test");

    assert_history_back_forward_contract(engine, tab.tab_id, nav2.revision);
    assert_navigation_missing_tab_contract(engine);
    assert!(engine.close_tab(tab.tab_id).is_ok());
}

fn assert_history_back_forward_contract<E: BrowserEngine>(
    engine: &mut E,
    tab_id: TabId,
    rev2: DocumentRevision,
) {
    let Ok(back1) = engine.go_back(tab_id) else {
        unreachable!("go_back 1 should succeed");
    };
    assert!(back1.navigated);
    assert_eq!(back1.url, "https://a.test");
    assert_eq!(back1.revision, rev2.next());
    let Ok(s) = engine.tab_state(tab_id) else {
        unreachable!("tab_state should succeed");
    };
    assert!(s.can_go_back);
    assert!(s.can_go_forward);

    let Ok(back2) = engine.go_back(tab_id) else {
        unreachable!("go_back 2 should succeed");
    };
    assert!(back2.navigated);
    assert_eq!(back2.url, "https://start.test");
    let Ok(s2) = engine.tab_state(tab_id) else {
        unreachable!("tab_state should succeed");
    };
    assert!(!s2.can_go_back);

    let Ok(back_noop) = engine.go_back(tab_id) else {
        unreachable!("go_back noop should succeed");
    };
    assert!(!back_noop.navigated);
    assert_eq!(back_noop.revision, back2.revision);

    let Ok(fwd1) = engine.go_forward(tab_id) else {
        unreachable!("go_forward should succeed");
    };
    assert!(fwd1.navigated);
    assert_eq!(fwd1.url, "https://a.test");
    assert_eq!(fwd1.revision, back2.revision.next());

    let Ok(nav3) = engine.navigate(tab_id, "https://c.test") else {
        unreachable!("navigate c.test should succeed");
    };
    let Ok(s3) = engine.tab_state(tab_id) else {
        unreachable!("tab_state should succeed");
    };
    assert!(!s3.can_go_forward);
    let Ok(fwd_noop) = engine.go_forward(tab_id) else {
        unreachable!("go_forward noop should succeed");
    };
    assert!(!fwd_noop.navigated);
    assert_eq!(fwd_noop.revision, nav3.revision);

    let Ok(reloaded) = engine.reload(tab_id) else {
        unreachable!("reload should succeed");
    };
    assert!(reloaded.navigated);
    assert_eq!(reloaded.url, "https://c.test");
    assert_eq!(reloaded.revision, nav3.revision.next());
}

fn assert_navigation_missing_tab_contract<E: BrowserEngine>(engine: &mut E) {
    let unknown = missing_tab_id();
    assert_eq!(
        engine.navigate(unknown, "https://a.test"),
        Err(BrowserError::TabNotFound { tab_id: unknown })
    );
    assert_eq!(
        engine.reload(unknown),
        Err(BrowserError::TabNotFound { tab_id: unknown })
    );
    assert_eq!(
        engine.go_back(unknown),
        Err(BrowserError::TabNotFound { tab_id: unknown })
    );
    assert_eq!(
        engine.go_forward(unknown),
        Err(BrowserError::TabNotFound { tab_id: unknown })
    );
}

fn assert_bridge_and_snapshot_contract<E: BrowserEngine>(engine: &mut E) {
    let Ok(tab) = engine.create_tab(Some("https://snap.test")) else {
        unreachable!("create_tab should succeed");
    };
    let caps = engine.capabilities();

    if caps.has(Capability::Snapshot) {
        let Ok(snap) = engine.capture_snapshot(tab.tab_id, &default_snapshot_request()) else {
            unreachable!("capture_snapshot should succeed");
        };
        assert_eq!(snap.url, "https://snap.test");
        let unknown = missing_tab_id();
        assert_eq!(
            engine.capture_snapshot(unknown, &default_snapshot_request()),
            Err(BrowserError::TabNotFound { tab_id: unknown })
        );
    } else {
        assert_eq!(
            engine.capture_snapshot(tab.tab_id, &default_snapshot_request()),
            Err(BrowserError::UnsupportedCapability {
                capability: Capability::Snapshot
            })
        );
    }

    let req = BridgeRequest {
        request_id: "req-1".to_owned(),
        revision: tab.revision,
        op: BridgeOp::Snapshot(default_snapshot_request()),
    };
    if caps.has(Capability::BridgeScript) {
        let Ok(resp) = engine.eval_bridge(tab.tab_id, &req) else {
            unreachable!("eval_bridge snapshot should succeed");
        };
        assert_eq!(resp.request_id, "req-1");
        assert_eq!(resp.revision, tab.revision);
        assert!(matches!(resp.result, BridgeResult::Snapshot(_)));

        let click_req = BridgeRequest {
            request_id: "req-2".to_owned(),
            revision: tab.revision,
            op: BridgeOp::Click(ClickRequest {
                element_id: "b1".to_owned(),
            }),
        };
        let Ok(click_resp) = engine.eval_bridge(tab.tab_id, &click_req) else {
            unreachable!("eval_bridge click should succeed");
        };
        assert_eq!(click_resp.request_id, "req-2");
        assert!(matches!(click_resp.result, BridgeResult::Action(_)));

        let unknown = missing_tab_id();
        assert_eq!(
            engine.eval_bridge(unknown, &req),
            Err(BrowserError::TabNotFound { tab_id: unknown })
        );
    } else {
        assert_eq!(
            engine.eval_bridge(tab.tab_id, &req),
            Err(BrowserError::UnsupportedCapability {
                capability: Capability::BridgeScript
            })
        );
    }

    assert!(engine.close_tab(tab.tab_id).is_ok());
}

pub fn assert_interactions_contract<E: BrowserEngine>(engine: &mut E) {
    let Ok(tab) = engine.create_tab(Some("https://form.test")) else {
        unreachable!("create_tab should succeed");
    };
    let type_req = TypeRequest {
        element_id: "b2".to_owned(),
        text: "secret".to_owned(),
        clear_first: true,
    };
    let press_key_req = PressKeyRequest {
        key: "Enter".to_owned(),
        modifiers: vec![KeyModifier::Meta],
        element_id: Some("b2".to_owned()),
    };
    let scroll_req = ScrollRequest {
        direction: ScrollDirection::Down,
        amount: 400,
    };
    let select_req = SelectRequest {
        element_id: "b3".to_owned(),
        value: Some("opt_a".to_owned()),
        label: None,
        index: None,
    };
    let drag_req = DragRequest {
        source_element_id: "b1".to_owned(),
        target_element_id: Some("b2".to_owned()),
        delta_x: None,
        delta_y: None,
    };
    let wait_req = WaitRequest {
        condition: BridgeWaitCondition::DomReady,
        timeout_ms: 500,
    };

    if engine.capabilities().has(Capability::Input) {
        assert!(engine.click(tab.tab_id, "b1").is_ok_and(|r| r.performed));
        assert!(engine.hover(tab.tab_id, "b1").is_ok_and(|r| r.performed));
        assert!(engine
            .drag(tab.tab_id, &drag_req)
            .is_ok_and(|r| r.performed));
        assert!(engine
            .type_text(tab.tab_id, &type_req)
            .is_ok_and(|r| r.performed));
        assert!(engine
            .press_key(tab.tab_id, &press_key_req)
            .is_ok_and(|r| r.performed));
        assert!(engine
            .scroll(tab.tab_id, &scroll_req)
            .is_ok_and(|r| r.performed));
        assert!(engine
            .select(tab.tab_id, &select_req)
            .is_ok_and(|r| r.performed));
        assert!(engine
            .wait(tab.tab_id, &wait_req)
            .is_ok_and(|r| r.performed));

        let unknown = missing_tab_id();
        assert_eq!(
            engine.click(unknown, "b1"),
            Err(BrowserError::TabNotFound { tab_id: unknown })
        );
        assert_eq!(
            engine.hover(unknown, "b1"),
            Err(BrowserError::TabNotFound { tab_id: unknown })
        );
        assert_eq!(
            engine.drag(unknown, &drag_req),
            Err(BrowserError::TabNotFound { tab_id: unknown })
        );
    } else {
        let unsupported = Err(BrowserError::UnsupportedCapability {
            capability: Capability::Input,
        });
        assert_eq!(engine.click(tab.tab_id, "b1"), unsupported);
        assert_eq!(engine.hover(tab.tab_id, "b1"), unsupported);
        assert_eq!(engine.drag(tab.tab_id, &drag_req), unsupported);
        assert_eq!(engine.type_text(tab.tab_id, &type_req), unsupported);
        assert_eq!(engine.press_key(tab.tab_id, &press_key_req), unsupported);
        assert_eq!(engine.scroll(tab.tab_id, &scroll_req), unsupported);
        assert_eq!(engine.select(tab.tab_id, &select_req), unsupported);
        assert_eq!(engine.wait(tab.tab_id, &wait_req), unsupported);
    }

    assert!(engine.close_tab(tab.tab_id).is_ok());
}

pub fn assert_screenshot_contract<E: BrowserEngine>(engine: &mut E) {
    let Ok(tab) = engine.create_tab(None) else {
        unreachable!("create_tab should succeed");
    };

    if engine.capabilities().has(Capability::Screenshot) {
        let Ok(png) = engine.capture_screenshot(tab.tab_id, &ScreenshotOptions::default()) else {
            unreachable!("PNG screenshot should succeed");
        };
        assert_eq!(png.format, ScreenshotFormat::Png);
        assert!(png.bytes.starts_with(b"\x89PNG"));
        assert!(png.width > 0 && png.height > 0);

        let Ok(jpeg) = engine.capture_screenshot(
            tab.tab_id,
            &ScreenshotOptions {
                format: ScreenshotFormat::Jpeg,
                limits: ScreenshotLimits::default(),
                ..Default::default()
            },
        ) else {
            unreachable!("JPEG screenshot should succeed");
        };
        assert_eq!(jpeg.format, ScreenshotFormat::Jpeg);
        assert!(jpeg.bytes.starts_with(&[0xFF, 0xD8]));
        assert!(jpeg.width > 0 && jpeg.height > 0);

        let Ok(tiny) = ScreenshotLimits::new(2, 100) else {
            unreachable!("ScreenshotLimits::new(2, 100) should succeed");
        };
        let err = engine.capture_screenshot(
            tab.tab_id,
            &ScreenshotOptions {
                format: ScreenshotFormat::Png,
                limits: tiny,
                ..Default::default()
            },
        );
        assert!(matches!(err, Err(BrowserError::ResourceLimit { .. })));

        let unknown = missing_tab_id();
        assert_eq!(
            engine.capture_screenshot(unknown, &ScreenshotOptions::default()),
            Err(BrowserError::TabNotFound { tab_id: unknown })
        );
    } else {
        assert_eq!(
            engine.capture_screenshot(tab.tab_id, &ScreenshotOptions::default()),
            Err(BrowserError::UnsupportedCapability {
                capability: Capability::Screenshot
            })
        );
    }

    assert!(engine.close_tab(tab.tab_id).is_ok());
}

/// Verifies `respond_dialog` capability gating and missing-tab / no-dialog errors.
pub fn assert_dialog_contract<E: BrowserEngine>(engine: &mut E) {
    let Ok(tab) = engine.create_tab(None) else {
        unreachable!("create_tab should succeed");
    };
    let dismiss = DialogResponse {
        action: DialogAction::Dismiss,
        prompt_text: None,
    };

    if engine.capabilities().has(Capability::Dialogs) {
        let unknown = missing_tab_id();
        assert_eq!(
            engine.respond_dialog(unknown, &dismiss),
            Err(BrowserError::TabNotFound { tab_id: unknown })
        );
        let no_dialog = engine.respond_dialog(tab.tab_id, &dismiss);
        assert!(matches!(
            no_dialog,
            Err(BrowserError::InvalidArgument { .. })
        ));
    } else {
        assert_eq!(
            engine.respond_dialog(tab.tab_id, &dismiss),
            Err(BrowserError::UnsupportedCapability {
                capability: Capability::Dialogs
            })
        );
    }

    assert!(engine.close_tab(tab.tab_id).is_ok());
}
