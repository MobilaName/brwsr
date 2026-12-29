use std::error::Error;

use browser_domain::DocumentRevision;
use page_bridge::{
    BridgeErrorCode, BridgeEventKind, BridgeMessage, BridgePayload, BridgeResult, BRIDGE_JS_V1,
    BRIDGE_PROTOCOL_VERSION,
};

#[test]
fn bridge_js_v1_asset_is_embedded_and_non_empty() {
    assert!(!BRIDGE_JS_V1.trim().is_empty());
    assert!(BRIDGE_JS_V1.contains("__agentBridge"));
    assert!(BRIDGE_JS_V1.contains(&format!("PROTOCOL_VERSION = {BRIDGE_PROTOCOL_VERSION}")));
}

#[test]
fn bridge_snapshot_fixture_with_sensitive_masking_conforms_to_t8_schema(
) -> Result<(), Box<dyn Error>> {
    let fixture = r#"{
        "version": 1,
        "payload": {
            "kind": "response",
            "request_id": "req_snap_1",
            "revision": 1,
            "result": {
                "status": "snapshot",
                "url": "https://checkout.example.test/pay",
                "title": "Checkout",
                "elements": [
                    {
                        "bridge_id": "b_1",
                        "role": "textbox",
                        "name": "Password",
                        "text": null,
                        "visible": true,
                        "enabled": true,
                        "checked": null,
                        "selected": null,
                        "sensitive": true,
                        "input_type": "password",
                        "value": null
                    },
                    {
                        "bridge_id": "b_2",
                        "role": "textbox",
                        "name": "Card Number",
                        "text": null,
                        "visible": true,
                        "enabled": true,
                        "checked": null,
                        "selected": null,
                        "sensitive": true,
                        "input_type": "text",
                        "value": null
                    },
                    {
                        "bridge_id": "b_3",
                        "role": "button",
                        "name": "Pay Now",
                        "text": "Pay Now",
                        "visible": true,
                        "enabled": true,
                        "checked": null,
                        "selected": null,
                        "sensitive": false,
                        "input_type": null,
                        "value": null
                    }
                ],
                "truncated": false,
                "warnings": []
            }
        }
    }"#;

    let msg = BridgeMessage::from_json(fixture)?;
    assert_eq!(msg.version, BRIDGE_PROTOCOL_VERSION);
    let BridgePayload::Response(resp) = msg.payload else {
        return Err("expected response payload".into());
    };
    assert_eq!(resp.revision, DocumentRevision::first());
    let BridgeResult::Snapshot(snap) = resp.result else {
        return Err("expected snapshot result".into());
    };
    assert_eq!(snap.elements.len(), 3);
    assert!(snap.elements[0].sensitive);
    assert_eq!(snap.elements[0].value, None);
    assert!(snap.elements[1].sensitive);
    assert_eq!(snap.elements[1].value, None);
    assert!(!snap.elements[2].sensitive);
    Ok(())
}

#[test]
fn bridge_events_and_errors_fixture_conform_to_t8_schema() -> Result<(), Box<dyn Error>> {
    let fixtures = [
        r#"{"version":1,"payload":{"kind":"event","revision":1,"event":{"event":"bridge_ready","url":"https://example.test/"}}}"#,
        r#"{"version":1,"payload":{"kind":"event","revision":1,"event":{"event":"dom_ready","url":"https://example.test/","title":"Example"}}}"#,
        r#"{"version":1,"payload":{"kind":"event","revision":1,"event":{"event":"navigation_started","url":"https://example.test/next"}}}"#,
        r#"{"version":1,"payload":{"kind":"event","revision":1,"event":{"event":"dom_mutated","significant":true}}}"#,
        r#"{"version":1,"payload":{"kind":"response","request_id":"r1","revision":1,"result":{"status":"error","code":"element_not_found","message":"element not in registry"}}}"#,
        r#"{"version":1,"payload":{"kind":"response","request_id":"r2","revision":2,"result":{"status":"error","code":"stale_revision","message":"document revision mismatch"}}}"#,
    ];

    for raw in fixtures {
        let msg = BridgeMessage::from_json(raw)?;
        match msg.payload {
            BridgePayload::Event(ev) => match ev.event {
                BridgeEventKind::BridgeReady { .. }
                | BridgeEventKind::DomReady { .. }
                | BridgeEventKind::LoadComplete { .. }
                | BridgeEventKind::NavigationStarted { .. }
                | BridgeEventKind::DomMutated { .. } => {}
            },
            BridgePayload::Response(resp) => {
                let BridgeResult::Error(err) = resp.result else {
                    return Err("expected error result".into());
                };
                assert!(matches!(
                    err.code,
                    BridgeErrorCode::ElementNotFound | BridgeErrorCode::StaleRevision
                ));
            }
            BridgePayload::Request(_) => return Err("unexpected request".into()),
        }
    }
    Ok(())
}

#[test]
fn bridge_js_v1_runtime_outputs_conform_to_t8_schema_and_enforce_bounds_and_masking(
) -> Result<(), Box<dyn Error>> {
    let harness = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/bridge_js_harness.mjs");
    let output = std::process::Command::new("node").arg(harness).output()?;

    assert!(
        output.status.success(),
        "bridge_js_harness.mjs failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout)?;
    let mut parsed_count = 0usize;
    for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
        assert!(
            !line.contains("hunter2-secret"),
            "password value leaked in bridge output: {line}"
        );
        assert!(
            !line.contains("4111222233334444"),
            "card number leaked in bridge output: {line}"
        );
        assert!(
            !line.contains("999-cvv"),
            "cvv leaked in bridge output: {line}"
        );
        assert!(
            !line.contains("underscore-secret-pw"),
            "underscore password leaked in bridge output: {line}"
        );
        assert!(
            !line.contains("underscore-secret-cvv"),
            "underscore cvv leaked in bridge output: {line}"
        );
        assert!(
            !line.contains("top-secret-pin-4321"),
            "data-sensitive textContent leaked in bridge output: {line}"
        );
        BridgeMessage::from_json(line)?;
        parsed_count += 1;
    }
    assert!(
        parsed_count >= 12,
        "expected at least 12 validated bridge messages from harness, got {parsed_count}"
    );
    Ok(())
}

#[test]
fn bridge_js_v1_read_extracts_markdown_tables_and_strips_boilerplate_and_secrets(
) -> Result<(), Box<dyn Error>> {
    let harness = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/bridge_js_read_harness.mjs"
    );
    let output = std::process::Command::new("node").arg(harness).output()?;

    assert!(
        output.status.success(),
        "bridge_js_read_harness.mjs failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout)?;
    let mut parsed_count = 0usize;
    for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
        assert!(!line.contains("hunter2-secret"));
        assert!(!line.contains("4111222233334444"));
        assert!(!line.contains("4111-nonform-card"));
        assert!(!line.contains("aria-pw-secret"));
        assert!(!line.contains("top-secret-pin-4321"));
        assert!(!line.contains("pre-script-leak"));
        assert!(!line.contains("pre-secret-pin"));
        assert!(!line.contains("inline-secret"));
        BridgeMessage::from_json(line)?;
        parsed_count += 1;
    }
    assert_eq!(parsed_count, 3);
    Ok(())
}

#[test]
fn bridge_js_v1_upload_validates_file_input_multiple_and_accept() -> Result<(), Box<dyn Error>> {
    let harness = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/bridge_js_upload_harness.mjs"
    );
    let output = std::process::Command::new("node").arg(harness).output()?;

    assert!(
        output.status.success(),
        "bridge_js_upload_harness.mjs failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout)?;
    let mut parsed_count = 0usize;
    for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
        BridgeMessage::from_json(line)?;
        parsed_count += 1;
    }
    assert_eq!(parsed_count, 7);
    Ok(())
}

#[test]
fn bridge_screenshot_metrics_round_trips_through_protocol() -> Result<(), Box<dyn Error>> {
    use page_bridge::{
        AnnotatedElementRect, BridgeOp, BridgeRequest, ElementRect, ScreenshotMetrics,
        ScreenshotMetricsRequest,
    };

    let req = BridgeMessage::request(BridgeRequest {
        request_id: "req_metrics_1".to_owned(),
        revision: DocumentRevision::first(),
        op: BridgeOp::ScreenshotMetrics(ScreenshotMetricsRequest {
            element_id: Some("b_42".to_owned()),
            annotate_element_ids: vec!["b_1".to_owned(), "b_2".to_owned()],
        }),
    });
    let req_json = req.to_json()?;
    let decoded_req = BridgeMessage::from_json(&req_json)?;
    assert_eq!(decoded_req, req);

    let resp_json = r#"{
        "version": 1,
        "payload": {
            "kind": "response",
            "request_id": "req_metrics_1",
            "revision": 1,
            "result": {
                "status": "screenshot_metrics",
                "viewport_width": 1280.0,
                "viewport_height": 720.0,
                "scroll_width": 1280.0,
                "scroll_height": 2400.0,
                "scroll_x": 0.0,
                "scroll_y": 150.0,
                "device_pixel_ratio": 2.0,
                "element_rect": {
                    "x": 100.5,
                    "y": 200.25,
                    "width": 320.0,
                    "height": 180.0
                },
                "annotate_rects": [
                    {
                        "element_id": "b_1",
                        "rect": { "x": 10.0, "y": 20.0, "width": 50.0, "height": 24.0 }
                    }
                ]
            }
        }
    }"#;
    let resp_msg = BridgeMessage::from_json(resp_json)?;
    let BridgePayload::Response(resp) = resp_msg.payload else {
        return Err("expected response payload".into());
    };
    assert_eq!(
        resp.result,
        BridgeResult::ScreenshotMetrics(ScreenshotMetrics {
            viewport_width: 1280.0,
            viewport_height: 720.0,
            scroll_width: 1280.0,
            scroll_height: 2400.0,
            scroll_x: 0.0,
            scroll_y: 150.0,
            device_pixel_ratio: 2.0,
            element_rect: Some(ElementRect {
                x: 100.5,
                y: 200.25,
                width: 320.0,
                height: 180.0,
            }),
            annotate_rects: vec![AnnotatedElementRect {
                element_id: "b_1".to_owned(),
                rect: ElementRect {
                    x: 10.0,
                    y: 20.0,
                    width: 50.0,
                    height: 24.0,
                },
            }],
        })
    );
    Ok(())
}

fn run_datepicker_repro(filter: &str) -> Result<(), Box<dyn Error>> {
    let harness = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/bridge_js_harness.mjs");
    let flag = format!("--repro={filter}");
    let output = std::process::Command::new("node")
        .args([harness, &flag])
        .output()?;

    assert!(
        output.status.success(),
        "datepicker repro ({filter}) failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn datepicker_repro_f1_deep_cells_visible_in_default_snapshot() -> Result<(), Box<dyn Error>> {
    run_datepicker_repro("f1")
}

#[test]
fn datepicker_repro_f2_stable_ids_and_revision_bump() -> Result<(), Box<dyn Error>> {
    run_datepicker_repro("f2")
}

#[test]
fn datepicker_repro_f3_click_reports_effect_and_dom_changed() -> Result<(), Box<dyn Error>> {
    run_datepicker_repro("f3")
}

#[test]
fn datepicker_repro_f4_no_duplicate_cell_and_gridcell() -> Result<(), Box<dyn Error>> {
    run_datepicker_repro("f4")
}

#[test]
fn datepicker_repro_f6_max_elements_and_button_names() -> Result<(), Box<dyn Error>> {
    run_datepicker_repro("f6")
}

#[test]
fn mutation_storm_is_rate_limited() -> Result<(), Box<dyn Error>> {
    run_datepicker_repro("f2_storm")
}
