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
        focus: None,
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
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(matches!(err, BrowserError::ResourceLimit { .. }));
    assert_eq!(err.error_code(), "RESOURCE_LIMIT");

    // Annotate mode returns metadata for visible targets and sets document_revision.
    let annotated = engine
        .capture_screenshot(
            tab.tab_id,
            &ScreenshotOptions {
                annotate: true,
                annotate_targets: vec![browser_engine::ScreenshotAnnotationTarget {
                    element_id: "el_0123456789abcdef".to_owned(),
                    bridge_id: "b1".to_owned(),
                    role: "button".to_owned(),
                    name: Some("Go".to_owned()),
                }],
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(annotated.document_revision, Some(DocumentRevision::FIRST));
    assert_eq!(annotated.annotations.len(), 1);
    assert_eq!(annotated.annotations[0].element_id, "el_0123456789abcdef");
    assert_eq!(annotated.annotations[0].role, "button");
}

#[test]
fn annotate_rgba_draws_dpr_scaled_non_overlapping_badges() {
    use browser_engine::annotate::{annotate_rgba, AnnotationInput};
    use page_bridge::ElementRect;

    // 400x300 CSS viewport at 2x DPR -> 800x600 physical pixels.
    let img_w = 800u32;
    let img_h = 600u32;
    let mut rgba = vec![255u8; (img_w * img_h * 4) as usize];

    let inputs = vec![
        AnnotationInput {
            element_id: "el_0000000000000001".to_owned(),
            role: "button".to_owned(),
            name: Some("First".to_owned()),
            rect: ElementRect {
                x: 40.0,
                y: 40.0,
                width: 100.0,
                height: 30.0,
            },
        },
        AnnotationInput {
            element_id: "el_0000000000000002".to_owned(),
            role: "button".to_owned(),
            name: Some("Second".to_owned()),
            rect: ElementRect {
                x: 40.0,
                y: 42.0,
                width: 100.0,
                height: 30.0,
            },
        },
        AnnotationInput {
            element_id: "el_0000000000000003".to_owned(),
            role: "link".to_owned(),
            name: None,
            rect: ElementRect {
                x: 500.0,
                y: 10.0,
                width: 50.0,
                height: 20.0,
            },
        },
    ];

    let annotations = annotate_rgba(&mut rgba, img_w, img_h, 400.0, 300.0, &inputs).unwrap();
    // Third element is outside 400x300 viewport -> skipped.
    assert_eq!(annotations.len(), 2);
    assert_eq!(annotations[0].element_id, "el_0000000000000001");
    assert_eq!(annotations[1].element_id, "el_0000000000000002");

    // Badges must be within image bounds and non-overlapping.
    let b0 = &annotations[0];
    let b1 = &annotations[1];
    assert!(b0.badge_width > 0 && b0.badge_height > 0);
    assert!(b0.badge_x + b0.badge_width <= img_w);
    assert!(b0.badge_y + b0.badge_height <= img_h);
    assert!(b1.badge_x + b1.badge_width <= img_w);
    assert!(b1.badge_y + b1.badge_height <= img_h);

    let overlap_x =
        b0.badge_x < b1.badge_x + b1.badge_width && b1.badge_x < b0.badge_x + b0.badge_width;
    let overlap_y =
        b0.badge_y < b1.badge_y + b1.badge_height && b1.badge_y < b0.badge_y + b0.badge_height;
    assert!(
        !(overlap_x && overlap_y),
        "badges overlapped: {b0:?} vs {b1:?}"
    );

    // Verify badge border and background pixels were actually drawn.
    let border_idx = (b0.badge_y as usize * img_w as usize + b0.badge_x as usize) * 4;
    assert_eq!(&rgba[border_idx..border_idx + 4], &[255, 214, 0, 255]);
    let bg_idx = ((b0.badge_y + 2) as usize * img_w as usize + (b0.badge_x + 2) as usize) * 4;
    assert_eq!(&rgba[bg_idx..bg_idx + 4], &[17, 17, 17, 255]);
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

#[test]
fn screenshot_options_validation_enforces_mutual_exclusion_and_revision() {
    use browser_engine::ScreenshotOptions;

    // Default is valid.
    ScreenshotOptions::default().validate().unwrap();

    // full_page alone is valid.
    ScreenshotOptions {
        full_page: true,
        ..Default::default()
    }
    .validate()
    .unwrap();

    // element_id + expected_revision is valid.
    ScreenshotOptions {
        element_id: Some("b_1".to_owned()),
        expected_revision: Some(DocumentRevision::first()),
        ..Default::default()
    }
    .validate()
    .unwrap();

    // element_id + full_page: true -> INVALID_ARGUMENT.
    let err = ScreenshotOptions {
        element_id: Some("b_1".to_owned()),
        expected_revision: Some(DocumentRevision::first()),
        full_page: true,
        ..Default::default()
    }
    .validate()
    .unwrap_err();
    assert_eq!(err.error_code(), "INVALID_ARGUMENT");

    // element_id without expected_revision -> INVALID_ARGUMENT.
    let err = ScreenshotOptions {
        element_id: Some("b_1".to_owned()),
        expected_revision: None,
        ..Default::default()
    }
    .validate()
    .unwrap_err();
    assert_eq!(err.error_code(), "INVALID_ARGUMENT");

    // empty element_id -> INVALID_ARGUMENT.
    let err = ScreenshotOptions {
        element_id: Some("   ".to_owned()),
        expected_revision: Some(DocumentRevision::first()),
        ..Default::default()
    }
    .validate()
    .unwrap_err();
    assert_eq!(err.error_code(), "INVALID_ARGUMENT");

    // annotate alone is valid.
    ScreenshotOptions {
        annotate: true,
        ..Default::default()
    }
    .validate()
    .unwrap();

    // annotate + element_id -> INVALID_ARGUMENT.
    let err = ScreenshotOptions {
        annotate: true,
        element_id: Some("b_1".to_owned()),
        expected_revision: Some(DocumentRevision::first()),
        ..Default::default()
    }
    .validate()
    .unwrap_err();
    assert_eq!(err.error_code(), "INVALID_ARGUMENT");

    // annotate + full_page -> INVALID_ARGUMENT.
    let err = ScreenshotOptions {
        annotate: true,
        full_page: true,
        ..Default::default()
    }
    .validate()
    .unwrap_err();
    assert_eq!(err.error_code(), "INVALID_ARGUMENT");
}

#[test]
fn image_ops_clamp_crop_stitch_and_plan_full_page() {
    use browser_engine::image_ops::{
        clamp_element_rect_to_pixels, compute_full_page_plan, crop_rgba, stitch_rgba_vertical,
        PixelRect,
    };
    use page_bridge::{ElementRect, ScreenshotMetrics};

    // 1. Clamp & scale element rect (2x DPR: 100x50 CSS -> 200x100 px)
    let clamped = clamp_element_rect_to_pixels(
        ElementRect {
            x: -10.0,
            y: 10.0,
            width: 60.0,
            height: 50.0,
        },
        100.0,
        50.0,
        200,
        100,
    )
    .unwrap();
    assert_eq!(
        clamped,
        PixelRect {
            x: 0,
            y: 20,
            width: 100,
            height: 80,
        }
    );

    // Zero area after clamping -> INVALID_ARGUMENT
    let err = clamp_element_rect_to_pixels(
        ElementRect {
            x: 120.0,
            y: 10.0,
            width: 30.0,
            height: 20.0,
        },
        100.0,
        50.0,
        200,
        100,
    )
    .unwrap_err();
    assert_eq!(err.error_code(), "INVALID_ARGUMENT");

    // 2. Crop 4x4 RGBA image to 2x2 at (1, 1)
    let mut src = vec![0u8; 4 * 4 * 4];
    for y in 0..4u32 {
        for x in 0..4u32 {
            let idx = ((y * 4 + x) * 4) as usize;
            src[idx] = x as u8;
            src[idx + 1] = y as u8;
            src[idx + 2] = 0xAA;
            src[idx + 3] = 0xFF;
        }
    }
    let cropped = crop_rgba(
        &src,
        4,
        4,
        PixelRect {
            x: 1,
            y: 1,
            width: 2,
            height: 2,
        },
    )
    .unwrap();
    assert_eq!(cropped.len(), 2 * 2 * 4);
    // Top-left of crop is (1, 1)
    assert_eq!(&cropped[0..4], &[1, 1, 0xAA, 0xFF]);
    // Bottom-right of crop is (2, 2)
    assert_eq!(&cropped[12..16], &[2, 2, 0xAA, 0xFF]);

    // 3. Stitch two 2x2 slices vertically into 2x3 (overlapping/truncated bottom)
    let slice1 = vec![1u8; 2 * 2 * 4];
    let slice2 = vec![2u8; 2 * 2 * 4];
    let stitched = stitch_rgba_vertical(&[(slice1, 2, 2, 0), (slice2, 2, 2, 1)], 2, 3).unwrap();
    assert_eq!(stitched.len(), 2 * 3 * 4);
    assert_eq!(stitched[0], 1);
    assert_eq!(stitched[2 * 4], 2);

    // 4. Full-page plan: normal & truncated & resource limit
    let metrics = ScreenshotMetrics {
        viewport_width: 100.0,
        viewport_height: 100.0,
        scroll_width: 100.0,
        scroll_height: 250.0,
        scroll_x: 0.0,
        scroll_y: 0.0,
        device_pixel_ratio: 1.0,
        element_rect: None,
        annotate_rects: Vec::new(),
    };
    let limits = ScreenshotLimits::new(1024 * 1024, 500).unwrap();
    let plan = compute_full_page_plan(&metrics, 100, 100, &limits).unwrap();
    assert!(!plan.truncated);
    assert!(plan.warnings.is_empty());
    assert_eq!(plan.target_pixel_height, 250);
    assert_eq!(plan.scroll_offsets_css, vec![0.0, 100.0, 150.0]);

    // Truncated at max_dimension = 200
    let tight_limits = ScreenshotLimits::new(1024 * 1024, 200).unwrap();
    let trunc_plan = compute_full_page_plan(&metrics, 100, 100, &tight_limits).unwrap();
    assert!(trunc_plan.truncated);
    assert!(!trunc_plan.warnings.is_empty());
    assert_eq!(trunc_plan.target_pixel_height, 200);
    assert_eq!(trunc_plan.scroll_offsets_css, vec![0.0, 100.0]);

    // Single viewport exceeds max_dimension -> RESOURCE_LIMIT
    let tiny_limits = ScreenshotLimits::new(1024 * 1024, 50).unwrap();
    let err = compute_full_page_plan(&metrics, 100, 100, &tiny_limits).unwrap_err();
    assert_eq!(err.error_code(), "RESOURCE_LIMIT");
}

#[test]
fn mock_engine_downloads_lifecycle_and_policy_and_capability_gating() {
    use browser_domain::{DownloadId, DownloadPolicy, DownloadState};

    // 1. Without Capability::Downloads -> UNSUPPORTED_CAPABILITY
    let mut no_dl = MockEngine::with_capabilities(EngineCapabilities::declare([Capability::Tabs]));
    assert_eq!(
        no_dl.list_downloads().unwrap_err().error_code(),
        "UNSUPPORTED_CAPABILITY"
    );
    let mut rng = DeterministicRandom::new(77);
    let fake_id = DownloadId::generate(&mut rng);
    assert_eq!(
        no_dl.cancel_download(fake_id).unwrap_err().error_code(),
        "UNSUPPORTED_CAPABILITY"
    );

    // 2. With DownloadPolicy::Deny -> PERMISSION_DENIED
    let mut denied = MockEngine::new().with_download_policy(DownloadPolicy::Deny);
    assert_eq!(
        denied.list_downloads().unwrap_err().error_code(),
        "PERMISSION_DENIED"
    );
    assert_eq!(
        denied.cancel_download(fake_id).unwrap_err().error_code(),
        "PERMISSION_DENIED"
    );

    // 3. Full lifecycle: start -> complete, start -> cancel (idempotent), unknown -> INVALID_ARGUMENT
    let mut engine = MockEngine::new().with_seed(99);
    assert!(engine.capabilities().has(Capability::Downloads));
    assert!(engine.list_downloads().unwrap().is_empty());

    let tab = engine.create_tab(Some("https://example.com")).unwrap();
    let dl1 = engine
        .start_download(
            Some(tab.tab_id),
            "../../etc/report.pdf",
            Some("application/pdf"),
            128,
        )
        .unwrap();
    assert_eq!(dl1.filename, "report.pdf");
    assert_eq!(dl1.state, DownloadState::InProgress);
    assert!(dl1.path.is_none());

    let completed = engine
        .complete_download(dl1.download_id, 4096, "/tmp/downloads/report.pdf")
        .unwrap();
    assert_eq!(completed.state, DownloadState::Completed);
    assert_eq!(completed.bytes_received, 4096);
    assert_eq!(completed.path.as_deref(), Some("/tmp/downloads/report.pdf"));

    // Cancelling a completed download is rejected.
    assert_eq!(
        engine
            .cancel_download(dl1.download_id)
            .unwrap_err()
            .error_code(),
        "INVALID_ARGUMENT"
    );

    // Cancelling an active download succeeds and is idempotent.
    let dl2 = engine
        .start_download(
            Some(tab.tab_id),
            "archive.zip",
            Some("application/zip"),
            512,
        )
        .unwrap();
    let cancelled = engine.cancel_download(dl2.download_id).unwrap();
    assert_eq!(cancelled.state, DownloadState::Cancelled);
    assert!(cancelled.path.is_none());
    let cancelled_again = engine.cancel_download(dl2.download_id).unwrap();
    assert_eq!(cancelled_again.state, DownloadState::Cancelled);

    assert_eq!(engine.list_downloads().unwrap().len(), 2);
}
