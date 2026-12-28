#![allow(clippy::unwrap_used, clippy::expect_used)]

use browser_domain::{
    BrowserError, Capability, DeterministicRandom, DialogAction, DialogInfo, DialogKind,
    DialogPolicy, DialogResponse, DocumentRevision, EngineCapabilities, ScreenshotLimits, TabId,
};
use browser_engine::{
    BrowserEngine, MockEngine, ScreenshotFormat, ScreenshotOptions, SelectRequest,
};
use page_bridge::{
    BridgeOp, BridgeRequest, BridgeWaitCondition, RawBridgeElement, RawSnapshot, ScrollDirection,
    ScrollRequest, SnapshotRequest, TypeRequest, WaitRequest,
};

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
    }
}

#[test]
fn mock_engine_reports_info_and_default_capabilities() {
    let engine = MockEngine::new();
    let info = engine.engine_info();
    assert!(!info.name.is_empty());
    assert!(!info.version.is_empty());

    let caps = engine.capabilities();
    assert!(caps.has(Capability::Tabs));
    assert!(caps.has(Capability::Navigation));
    assert!(caps.has(Capability::State));
    assert!(caps.has(Capability::BridgeScript));
    assert!(caps.has(Capability::Snapshot));
    assert!(caps.has(Capability::Input));
    assert!(caps.has(Capability::Screenshot));
}

#[test]
fn mock_engine_satisfies_full_trait_contract() {
    let mut engine = MockEngine::new().with_seed(42);
    browser_engine::contract::assert_browser_engine_contract(&mut engine);
}

#[test]
fn mock_engine_returns_configured_snapshot_and_enforces_screenshot_limits() {
    let mut engine = MockEngine::new();
    let tab = engine.create_tab(Some("https://custom.test")).unwrap();
    engine
        .set_tab_snapshot(
            tab.tab_id,
            RawSnapshot {
                url: "https://custom.test".to_owned(),
                title: "Custom Title".to_owned(),
                elements: vec![RawBridgeElement {
                    bridge_id: "b1".to_owned(),
                    role: "button".to_owned(),
                    name: Some("Go".to_owned()),
                    text: Some("Go".to_owned()),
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
        .unwrap();

    let snap = engine
        .capture_snapshot(tab.tab_id, &default_snapshot_request())
        .unwrap();
    assert_eq!(snap.title, "Custom Title");
    assert_eq!(snap.elements.len(), 1);
    assert_eq!(snap.elements[0].bridge_id, "b1");

    let tiny = ScreenshotLimits::new(2, 100).unwrap();
    let err = engine
        .capture_screenshot(
            tab.tab_id,
            &ScreenshotOptions {
                format: ScreenshotFormat::Png,
                limits: tiny,
            },
        )
        .unwrap_err();
    assert!(matches!(err, BrowserError::ResourceLimit { .. }));
    assert_eq!(err.error_code(), "RESOURCE_LIMIT");
}

#[test]
fn every_capability_gated_op_returns_unsupported_capability() {
    let tab = missing_tab_id();
    let mut empty = MockEngine::with_capabilities(EngineCapabilities::default());

    let cases: Vec<(BrowserError, Capability)> = vec![
        (empty.create_tab(None).unwrap_err(), Capability::Tabs),
        (empty.close_tab(tab).unwrap_err(), Capability::Tabs),
        (empty.focus_tab(tab).unwrap_err(), Capability::Tabs),
        (empty.list_tabs().unwrap_err(), Capability::Tabs),
        (
            empty.navigate(tab, "https://a.test").unwrap_err(),
            Capability::Navigation,
        ),
        (empty.reload(tab).unwrap_err(), Capability::Navigation),
        (empty.go_back(tab).unwrap_err(), Capability::Navigation),
        (empty.go_forward(tab).unwrap_err(), Capability::Navigation),
        (empty.tab_state(tab).unwrap_err(), Capability::State),
        (
            empty
                .eval_bridge(
                    tab,
                    &BridgeRequest {
                        request_id: "r1".to_owned(),
                        revision: DocumentRevision::FIRST,
                        op: BridgeOp::Snapshot(default_snapshot_request()),
                    },
                )
                .unwrap_err(),
            Capability::BridgeScript,
        ),
        (
            empty
                .capture_snapshot(tab, &default_snapshot_request())
                .unwrap_err(),
            Capability::Snapshot,
        ),
        (empty.click(tab, "b1").unwrap_err(), Capability::Input),
        (
            empty
                .type_text(
                    tab,
                    &TypeRequest {
                        element_id: "b1".to_owned(),
                        text: "hi".to_owned(),
                        clear_first: false,
                    },
                )
                .unwrap_err(),
            Capability::Input,
        ),
        (
            empty
                .scroll(
                    tab,
                    &ScrollRequest {
                        direction: ScrollDirection::Down,
                        amount: 100,
                    },
                )
                .unwrap_err(),
            Capability::Input,
        ),
        (
            empty
                .select(
                    tab,
                    &SelectRequest {
                        element_id: "b1".to_owned(),
                        value: Some("x".to_owned()),
                        label: None,
                        index: None,
                    },
                )
                .unwrap_err(),
            Capability::Input,
        ),
        (
            empty
                .wait(
                    tab,
                    &WaitRequest {
                        condition: BridgeWaitCondition::DomReady,
                        timeout_ms: 100,
                    },
                )
                .unwrap_err(),
            Capability::Input,
        ),
        (
            empty
                .capture_screenshot(tab, &ScreenshotOptions::default())
                .unwrap_err(),
            Capability::Screenshot,
        ),
        (
            empty
                .respond_dialog(
                    tab,
                    &DialogResponse {
                        action: DialogAction::Dismiss,
                        prompt_text: None,
                    },
                )
                .unwrap_err(),
            Capability::Dialogs,
        ),
    ];

    for (err, expected_cap) in cases {
        assert_eq!(
            err,
            BrowserError::UnsupportedCapability {
                capability: expected_cap
            }
        );
        assert_eq!(err.error_code(), "UNSUPPORTED_CAPABILITY");
    }
}

#[test]
fn mock_engine_handles_dialog_flows_and_auto_dismiss_policy() {
    let mut engine = MockEngine::new();
    let tab = engine.create_tab(Some("https://dialog.test")).unwrap();

    // Prompt dialog surfaces in tab_state and snapshot warnings, then clears on respond.
    engine
        .open_dialog(
            tab.tab_id,
            DialogInfo::new(DialogKind::Prompt, "Enter code", Some("1234".to_owned())),
        )
        .unwrap();

    let state = engine.tab_state(tab.tab_id).unwrap();
    let pending = state.pending_dialog.expect("pending dialog");
    assert_eq!(pending.kind, DialogKind::Prompt);
    assert_eq!(pending.message, "Enter code");
    assert_eq!(pending.default_value.as_deref(), Some("1234"));

    let snap = engine
        .capture_snapshot(tab.tab_id, &default_snapshot_request())
        .unwrap();
    assert!(snap
        .warnings
        .iter()
        .any(|w| w.contains("pending_dialog") && w.contains("Enter code")));

    engine
        .respond_dialog(
            tab.tab_id,
            &DialogResponse {
                action: DialogAction::Accept,
                prompt_text: Some("secret-answer".to_owned()),
            },
        )
        .unwrap();

    assert!(engine
        .tab_state(tab.tab_id)
        .unwrap()
        .pending_dialog
        .is_none());
    let last = engine
        .last_dialog_response(tab.tab_id)
        .unwrap()
        .expect("recorded response");
    assert_eq!(last.action, DialogAction::Accept);
    assert_eq!(last.prompt_text.as_deref(), Some("secret-answer"));

    // AutoDismiss policy resolves immediately without leaving pending_dialog set.
    engine.set_dialog_policy(DialogPolicy::AutoDismiss);
    engine
        .open_dialog(
            tab.tab_id,
            DialogInfo::new(DialogKind::BeforeUnload, "Leave page?", None),
        )
        .unwrap();
    assert!(engine
        .tab_state(tab.tab_id)
        .unwrap()
        .pending_dialog
        .is_none());
    let auto = engine
        .last_dialog_response(tab.tab_id)
        .unwrap()
        .expect("auto-dismiss recorded");
    assert_eq!(auto.action, DialogAction::Dismiss);
}

#[test]
fn mock_engine_evaluates_extended_wait_conditions_and_timeouts() {
    let mut engine = MockEngine::new();
    let tab = engine
        .create_tab(Some("https://app.example.test/dashboard"))
        .unwrap();
    engine
        .set_tab_snapshot(
            tab.tab_id,
            RawSnapshot {
                url: "https://app.example.test/dashboard".to_owned(),
                title: "Dashboard".to_owned(),
                elements: vec![
                    RawBridgeElement {
                        bridge_id: "b_ready".to_owned(),
                        role: "button".to_owned(),
                        name: Some("Continue".to_owned()),
                        text: Some("Continue".to_owned()),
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
                        bridge_id: "b_disabled".to_owned(),
                        role: "button".to_owned(),
                        name: Some("Disabled".to_owned()),
                        text: Some("Loading...".to_owned()),
                        visible: true,
                        enabled: false,
                        checked: None,
                        selected: None,
                        sensitive: false,
                        input_type: None,
                        value: None,
                        frame_id: None,
                    },
                ],
                truncated: false,
                warnings: Vec::new(),
            },
        )
        .unwrap();

    // Success cases
    for condition in [
        BridgeWaitCondition::TextPresent {
            text: "Continue".to_owned(),
        },
        BridgeWaitCondition::TextGone {
            text: "NotOnPage".to_owned(),
        },
        BridgeWaitCondition::UrlMatches {
            pattern: "/dashboard".to_owned(),
        },
        BridgeWaitCondition::ElementEnabled {
            element_id: "b_ready".to_owned(),
        },
        BridgeWaitCondition::NetworkIdle { idle_ms: 500 },
    ] {
        let out = engine
            .wait(
                tab.tab_id,
                &WaitRequest {
                    condition,
                    timeout_ms: 250,
                },
            )
            .unwrap();
        assert!(out.performed);
    }

    // Timeout cases
    for condition in [
        BridgeWaitCondition::TextPresent {
            text: "Missing".to_owned(),
        },
        BridgeWaitCondition::TextGone {
            text: "Loading...".to_owned(),
        },
        BridgeWaitCondition::UrlMatches {
            pattern: "/login".to_owned(),
        },
        BridgeWaitCondition::ElementEnabled {
            element_id: "b_disabled".to_owned(),
        },
    ] {
        let err = engine
            .wait(
                tab.tab_id,
                &WaitRequest {
                    condition,
                    timeout_ms: 250,
                },
            )
            .unwrap_err();
        assert_eq!(err.error_code(), "TIMEOUT");
    }
}
