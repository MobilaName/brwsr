use browser_domain::DocumentRevision;
use page_bridge::{
    ActionOutcome, BridgeError, BridgeErrorCode, BridgeEvent, BridgeEventKind, BridgeMessage,
    BridgeOp, BridgePayload, BridgeProtocolError, BridgeRequest, BridgeResponse, BridgeResult,
    BridgeWaitCondition, ClickRequest, DragRequest, HoverRequest, KeyModifier, PressKeyRequest,
    RawBridgeElement, RawReadResult, RawSnapshot, ReadRequest, ScrollDirection, ScrollRequest,
    SelectRequest, SnapshotRequest, TypeRequest, WaitRequest, BRIDGE_PROTOCOL_VERSION,
    DEFAULT_NETWORK_IDLE_MS, DEFAULT_READ_MAX_CHARS, MAX_DRAG_DELTA, MAX_NETWORK_IDLE_MS,
    MAX_READ_MAX_CHARS, MAX_WAIT_TEXT_LEN, MAX_WAIT_TIMEOUT_MS, MAX_WAIT_URL_PATTERN_LEN,
    MIN_NETWORK_IDLE_MS, MIN_READ_MAX_CHARS,
};

#[test]
fn snapshot_request_round_trips_with_protocol_version() -> Result<(), BridgeError> {
    let req = BridgeRequest {
        request_id: "req_1".to_string(),
        revision: DocumentRevision::first(),
        op: BridgeOp::Snapshot(SnapshotRequest {
            include_non_interactive: false,
            max_elements: 500,
            max_text_len: 512,
            max_depth: 16,
            root_element_id: None,
            viewport_only: false,
            focus: None,
        }),
    };
    let msg = BridgeMessage::request(req);
    assert_eq!(msg.version, BRIDGE_PROTOCOL_VERSION);

    let json = msg.to_json()?;
    let decoded = BridgeMessage::from_json(&json)?;
    assert_eq!(decoded, msg);
    Ok(())
}

#[test]
fn snapshot_request_supports_scoping_viewport_only_backwards_compat_and_validation(
) -> Result<(), BridgeError> {
    let scoped = SnapshotRequest {
        include_non_interactive: true,
        max_elements: 100,
        max_text_len: 200,
        max_depth: 12,
        root_element_id: Some("b_42".to_string()),
        viewport_only: true,
        focus: None,
    };
    scoped
        .validate()
        .map_err(|err| BridgeError::InvalidMessage(serde::de::Error::custom(err.to_string())))?;

    let msg = BridgeMessage::request(BridgeRequest {
        request_id: "req_scoped".to_string(),
        revision: DocumentRevision::first(),
        op: BridgeOp::Snapshot(scoped),
    });
    let json = msg.to_json()?;
    assert_eq!(BridgeMessage::from_json(&json)?, msg);

    // Legacy JSON without root_element_id or viewport_only deserializes cleanly.
    let legacy_json = r#"{"version":1,"payload":{"kind":"request","request_id":"req_legacy","revision":1,"op":{"op":"snapshot","include_non_interactive":false,"max_elements":500,"max_text_len":512,"max_depth":16}}}"#;
    let legacy = BridgeMessage::from_json(legacy_json)?;
    let BridgePayload::Request(BridgeRequest {
        op: BridgeOp::Snapshot(legacy_req),
        ..
    }) = legacy.payload
    else {
        return Err(BridgeError::InvalidMessage(serde::de::Error::custom(
            "expected snapshot request",
        )));
    };
    assert_eq!(legacy_req.root_element_id, None);
    assert!(!legacy_req.viewport_only);

    // Empty/whitespace root_element_id is rejected by validate().
    let empty_root = SnapshotRequest {
        include_non_interactive: false,
        max_elements: 10,
        max_text_len: 100,
        max_depth: 8,
        root_element_id: Some("   ".to_string()),
        viewport_only: false,
        focus: None,
    };
    assert!(matches!(
        empty_root.validate(),
        Err(ref err) if err.error_code() == "INVALID_ARGUMENT"
    ));
    Ok(())
}

#[test]
fn interaction_ops_round_trip_and_type_debug_redacts_text() -> Result<(), BridgeError> {
    let ops = vec![
        BridgeOp::Click(ClickRequest {
            element_id: "b_1".to_string(),
        }),
        BridgeOp::Hover(HoverRequest {
            element_id: "b_hover".to_string(),
        }),
        BridgeOp::Type(TypeRequest {
            element_id: "b_2".to_string(),
            text: "super-secret-password".to_string(),
            clear_first: true,
        }),
        BridgeOp::PressKey(PressKeyRequest {
            key: "SuperSecretKey".to_string(),
            modifiers: vec![KeyModifier::Meta, KeyModifier::Shift],
            element_id: Some("b_2".to_string()),
        }),
        BridgeOp::PressKey(PressKeyRequest {
            key: "Escape".to_string(),
            modifiers: Vec::new(),
            element_id: None,
        }),
        BridgeOp::Scroll(ScrollRequest {
            direction: ScrollDirection::Down,
            amount: 600,
        }),
        BridgeOp::Select(SelectRequest {
            element_id: "b_select".to_string(),
            value: Some("opt_a".to_string()),
            label: None,
            index: None,
        }),
        BridgeOp::Select(SelectRequest {
            element_id: "b_select".to_string(),
            value: None,
            label: Some("Option B".to_string()),
            index: None,
        }),
        BridgeOp::Select(SelectRequest {
            element_id: "b_select".to_string(),
            value: None,
            label: None,
            index: Some(2),
        }),
        BridgeOp::Wait(WaitRequest {
            condition: BridgeWaitCondition::ElementVisible {
                element_id: "b_3".to_string(),
            },
            timeout_ms: 5000,
        }),
        BridgeOp::Wait(WaitRequest {
            condition: BridgeWaitCondition::DomReady,
            timeout_ms: 3000,
        }),
        BridgeOp::Wait(WaitRequest {
            condition: BridgeWaitCondition::NavigationComplete,
            timeout_ms: 10000,
        }),
    ];

    for (idx, op) in ops.into_iter().enumerate() {
        let msg = BridgeMessage::request(BridgeRequest {
            request_id: format!("req_{idx}"),
            revision: DocumentRevision::first().next(),
            op,
        });
        let debug_str = format!("{msg:?}");
        assert!(
            !debug_str.contains("super-secret-password"),
            "Debug output must never contain typed text"
        );
        assert!(
            !debug_str.contains("SuperSecretKey"),
            "Debug output must never contain pressed key"
        );
        let json = msg.to_json()?;
        let decoded = BridgeMessage::from_json(&json)?;
        assert_eq!(decoded, msg);
    }
    Ok(())
}

#[test]
fn responses_and_events_round_trip() -> Result<(), BridgeError> {
    let snapshot_resp = BridgeMessage::response(BridgeResponse {
        request_id: "req_snap".to_string(),
        revision: DocumentRevision::first(),
        result: BridgeResult::Snapshot(RawSnapshot {
            url: "https://example.com".to_string(),
            title: "Example".to_string(),
            elements: vec![RawBridgeElement {
                bridge_id: "b_1".to_string(),
                role: "button".to_string(),
                name: Some("Continue".to_string()),
                text: Some("Continue".to_string()),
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
            warnings: vec![],
        }),
    });

    let action_resp = BridgeMessage::response(BridgeResponse {
        request_id: "req_click".to_string(),
        revision: DocumentRevision::first(),
        result: BridgeResult::Action(ActionOutcome {
            performed: true,
            navigation_observed: false,
            dom_changed: true,
            effect: None,
        }),
    });

    let error_resp = BridgeMessage::response(BridgeResponse {
        request_id: "req_err".to_string(),
        revision: DocumentRevision::first(),
        result: BridgeResult::Error(BridgeProtocolError {
            code: BridgeErrorCode::StaleRevision,
            message: "document revision changed".to_string(),
        }),
    });

    let events = vec![
        BridgeMessage::event(BridgeEvent {
            revision: DocumentRevision::first(),
            event: BridgeEventKind::BridgeReady {
                url: "https://example.com".to_string(),
            },
        }),
        BridgeMessage::event(BridgeEvent {
            revision: DocumentRevision::first(),
            event: BridgeEventKind::DomReady {
                url: "https://example.com".to_string(),
                title: "Example".to_string(),
            },
        }),
        BridgeMessage::event(BridgeEvent {
            revision: DocumentRevision::first().next(),
            event: BridgeEventKind::NavigationStarted {
                url: "https://example.com/next".to_string(),
            },
        }),
        BridgeMessage::event(BridgeEvent {
            revision: DocumentRevision::first().next(),
            event: BridgeEventKind::DomMutated { significant: true },
        }),
    ];

    for msg in [snapshot_resp, action_resp, error_resp]
        .into_iter()
        .chain(events)
    {
        let json = msg.to_json()?;
        let decoded = BridgeMessage::from_json(&json)?;
        assert_eq!(decoded, msg);
    }
    Ok(())
}

#[test]
fn raw_bridge_element_debug_redacts_value() {
    let elem = RawBridgeElement {
        bridge_id: "b_1".to_string(),
        role: "textbox".to_string(),
        name: Some("Secret".to_string()),
        text: None,
        visible: true,
        enabled: true,
        checked: None,
        selected: None,
        sensitive: true,
        input_type: Some("password".to_string()),
        value: Some("hunter2".to_string()),
        frame_id: None,
    };
    let debug_str = format!("{elem:?}");
    assert!(!debug_str.contains("hunter2"));
}

#[test]
fn raw_bridge_element_frame_id_round_trips_and_omits_when_none() -> Result<(), BridgeError> {
    let msg = BridgeMessage::response(BridgeResponse {
        request_id: "req_frame".to_string(),
        revision: DocumentRevision::first(),
        result: BridgeResult::Snapshot(RawSnapshot {
            url: "https://example.com".to_string(),
            title: "Example".to_string(),
            elements: vec![RawBridgeElement {
                bridge_id: "b_1".to_string(),
                role: "button".to_string(),
                name: Some("In Frame".to_string()),
                text: Some("In Frame".to_string()),
                visible: true,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: false,
                input_type: None,
                value: None,
                frame_id: Some("f_1".to_string()),
            }],
            truncated: false,
            warnings: vec![],
        }),
    });
    let json = msg.to_json()?;
    assert!(json.contains("\"frame_id\":\"f_1\""));
    let decoded = BridgeMessage::from_json(&json)?;
    assert_eq!(decoded, msg);
    Ok(())
}

#[test]
fn rejects_malformed_versions_unknown_fields_and_invalid_payloads() {
    let malformed_cases = [
        // Empty / non-JSON
        "",
        "not json",
        "{",
        // Missing version
        r#"{"payload":{"kind":"event","revision":1,"event":{"event":"dom_mutated","significant":false}}}"#,
        // Unsupported versions
        r#"{"version":0,"payload":{"kind":"event","revision":1,"event":{"event":"dom_mutated","significant":false}}}"#,
        r#"{"version":2,"payload":{"kind":"event","revision":1,"event":{"event":"dom_mutated","significant":false}}}"#,
        r#"{"version":"1","payload":{"kind":"event","revision":1,"event":{"event":"dom_mutated","significant":false}}}"#,
        // Unknown field on BridgeMessage
        r#"{"version":1,"extra":true,"payload":{"kind":"event","revision":1,"event":{"event":"dom_mutated","significant":false}}}"#,
        // Unknown field on BridgePayload / BridgeEvent
        r#"{"version":1,"payload":{"kind":"event","revision":1,"extra":1,"event":{"event":"dom_mutated","significant":false}}}"#,
        // Unknown field on BridgeEventKind
        r#"{"version":1,"payload":{"kind":"event","revision":1,"event":{"event":"dom_mutated","significant":false,"extra":"x"}}}"#,
        // Unknown field on BridgeRequest & ClickRequest
        r#"{"version":1,"payload":{"kind":"request","request_id":"r1","revision":1,"extra":1,"op":{"op":"click","element_id":"b_1"}}}"#,
        r#"{"version":1,"payload":{"kind":"request","request_id":"r1","revision":1,"op":{"op":"click","element_id":"b_1","extra":1}}}"#,
        // Unknown field on BridgeResponse & ActionOutcome
        r#"{"version":1,"payload":{"kind":"response","request_id":"r1","revision":1,"extra":1,"result":{"status":"action","performed":true,"navigation_observed":false,"dom_changed":false}}}"#,
        r#"{"version":1,"payload":{"kind":"response","request_id":"r1","revision":1,"result":{"status":"action","performed":true,"navigation_observed":false,"dom_changed":false,"extra":1}}}"#,
        // Unknown field on RawSnapshot & RawBridgeElement
        r#"{"version":1,"payload":{"kind":"response","request_id":"r1","revision":1,"result":{"status":"snapshot","url":"https://a.test","title":"A","elements":[],"truncated":false,"warnings":[],"extra":1}}}"#,
        r#"{"version":1,"payload":{"kind":"response","request_id":"r1","revision":1,"result":{"status":"snapshot","url":"https://a.test","title":"A","elements":[{"bridge_id":"b_1","role":"button","name":null,"text":null,"visible":true,"enabled":true,"checked":null,"selected":null,"sensitive":false,"input_type":null,"value":null,"extra":1}],"truncated":false,"warnings":[]}}}"#,
        // Zero revision
        r#"{"version":1,"payload":{"kind":"event","revision":0,"event":{"event":"dom_mutated","significant":false}}}"#,
        // Unknown enum variants
        r#"{"version":1,"payload":{"kind":"privileged_eval","code":"alert(1)"}}"#,
        r#"{"version":1,"payload":{"kind":"request","request_id":"r1","revision":1,"op":{"op":"eval","script":"1+1"}}}"#,
        r#"{"version":1,"payload":{"kind":"request","request_id":"r1","revision":1,"op":{"op":"scroll","direction":"diagonal","amount":10}}}"#,
        r#"{"version":1,"payload":{"kind":"request","request_id":"r1","revision":1,"op":{"op":"wait","condition":{"condition":"unknown_condition"},"timeout_ms":100}}}"#,
        r#"{"version":1,"payload":{"kind":"response","request_id":"r1","revision":1,"result":{"status":"error","code":"unknown_code","message":"oops"}}}"#,
    ];

    for raw in malformed_cases {
        let res = BridgeMessage::from_json(raw);
        assert!(
            res.is_err(),
            "expected rejection for malformed input: {raw}"
        );
    }
}

#[test]
fn select_request_requires_exactly_one_criterion() {
    let valid_cases = [
        SelectRequest {
            element_id: "b_1".to_string(),
            value: Some("a".to_string()),
            label: None,
            index: None,
        },
        SelectRequest {
            element_id: "b_1".to_string(),
            value: None,
            label: Some("Option A".to_string()),
            index: None,
        },
        SelectRequest {
            element_id: "b_1".to_string(),
            value: None,
            label: None,
            index: Some(0),
        },
    ];
    for req in valid_cases {
        assert!(req.validate().is_ok());
    }

    let invalid_cases = [
        SelectRequest {
            element_id: "b_1".to_string(),
            value: None,
            label: None,
            index: None,
        },
        SelectRequest {
            element_id: "b_1".to_string(),
            value: Some("a".to_string()),
            label: Some("A".to_string()),
            index: None,
        },
        SelectRequest {
            element_id: "b_1".to_string(),
            value: Some("a".to_string()),
            label: None,
            index: Some(0),
        },
        SelectRequest {
            element_id: "b_1".to_string(),
            value: None,
            label: Some("A".to_string()),
            index: Some(0),
        },
    ];
    for req in invalid_cases {
        assert!(req.validate().is_err());
    }
}

#[test]
fn select_request_debug_redacts_value_and_label() {
    let by_value = SelectRequest {
        element_id: "b_1".to_string(),
        value: Some("secret-select-value".to_string()),
        label: None,
        index: None,
    };
    let by_label = SelectRequest {
        element_id: "b_1".to_string(),
        value: None,
        label: Some("Secret Select Label".to_string()),
        index: None,
    };
    let val_dbg = format!("{by_value:?}");
    let lbl_dbg = format!("{by_label:?}");
    assert!(!val_dbg.contains("secret-select-value"));
    assert!(val_dbg.contains("<redacted>"));
    assert!(!lbl_dbg.contains("Secret Select Label"));
    assert!(lbl_dbg.contains("<redacted>"));
}

#[test]
fn drag_request_round_trips_and_validates_target_or_bounded_delta(
) -> Result<(), Box<dyn std::error::Error>> {
    let valid_cases = [
        DragRequest {
            source_element_id: "b_1".to_string(),
            target_element_id: Some("b_2".to_string()),
            delta_x: None,
            delta_y: None,
        },
        DragRequest {
            source_element_id: "b_1".to_string(),
            target_element_id: None,
            delta_x: Some(120),
            delta_y: None,
        },
        DragRequest {
            source_element_id: "b_1".to_string(),
            target_element_id: None,
            delta_x: None,
            delta_y: Some(-250),
        },
        DragRequest {
            source_element_id: "b_1".to_string(),
            target_element_id: None,
            delta_x: Some(MAX_DRAG_DELTA),
            delta_y: Some(-MAX_DRAG_DELTA),
        },
    ];

    for (idx, req) in valid_cases.iter().enumerate() {
        req.validate()?;
        let msg = BridgeMessage::request(BridgeRequest {
            request_id: format!("req_drag_{idx}"),
            revision: DocumentRevision::first(),
            op: BridgeOp::Drag(req.clone()),
        });
        let json = msg.to_json()?;
        let decoded = BridgeMessage::from_json(&json)?;
        assert_eq!(decoded, msg);
    }

    let invalid_cases = [
        // Neither target nor delta
        DragRequest {
            source_element_id: "b_1".to_string(),
            target_element_id: None,
            delta_x: None,
            delta_y: None,
        },
        // Both target and delta_x
        DragRequest {
            source_element_id: "b_1".to_string(),
            target_element_id: Some("b_2".to_string()),
            delta_x: Some(10),
            delta_y: None,
        },
        // Both target and delta_y
        DragRequest {
            source_element_id: "b_1".to_string(),
            target_element_id: Some("b_2".to_string()),
            delta_x: None,
            delta_y: Some(10),
        },
        // Out of bounds delta_x
        DragRequest {
            source_element_id: "b_1".to_string(),
            target_element_id: None,
            delta_x: Some(MAX_DRAG_DELTA + 1),
            delta_y: None,
        },
        // Out of bounds delta_y
        DragRequest {
            source_element_id: "b_1".to_string(),
            target_element_id: None,
            delta_x: None,
            delta_y: Some(-MAX_DRAG_DELTA - 1),
        },
    ];

    for req in invalid_cases {
        let Err(err) = req.validate() else {
            return Err("expected validation failure".into());
        };
        assert_eq!(err.error_code(), "INVALID_ARGUMENT");
    }

    Ok(())
}

#[test]
fn wait_conditions_round_trip_redact_debug_and_validate_bounds(
) -> Result<(), Box<dyn std::error::Error>> {
    let cases = [
        BridgeWaitCondition::TextPresent {
            text: "SecretLoadingText".to_string(),
        },
        BridgeWaitCondition::TextGone {
            text: "SecretSpinnerText".to_string(),
        },
        BridgeWaitCondition::UrlMatches {
            pattern: "/secret/callback".to_string(),
        },
        BridgeWaitCondition::ElementEnabled {
            element_id: "b_submit".to_string(),
        },
        BridgeWaitCondition::NetworkIdle {
            idle_ms: DEFAULT_NETWORK_IDLE_MS,
        },
    ];

    for (idx, condition) in cases.into_iter().enumerate() {
        let req = WaitRequest {
            condition,
            timeout_ms: 5000,
        };
        req.validate()?;
        let msg = BridgeMessage::request(BridgeRequest {
            request_id: format!("req_wait_{idx}"),
            revision: DocumentRevision::first(),
            op: BridgeOp::Wait(req),
        });
        let debug_str = format!("{msg:?}");
        assert!(!debug_str.contains("SecretLoadingText"));
        assert!(!debug_str.contains("SecretSpinnerText"));
        assert!(!debug_str.contains("/secret/callback"));

        let json = msg.to_json()?;
        let decoded = BridgeMessage::from_json(&json)?;
        assert_eq!(decoded, msg);
    }

    // network_idle defaults idle_ms to 500 when omitted in JSON
    let default_idle_json = r#"{"version":1,"payload":{"kind":"request","request_id":"req_idle","revision":1,"op":{"op":"wait","condition":{"condition":"network_idle"},"timeout_ms":2000}}}"#;
    let decoded_idle = BridgeMessage::from_json(default_idle_json)?;
    assert_eq!(
        decoded_idle,
        BridgeMessage::request(BridgeRequest {
            request_id: "req_idle".to_string(),
            revision: DocumentRevision::first(),
            op: BridgeOp::Wait(WaitRequest {
                condition: BridgeWaitCondition::NetworkIdle {
                    idle_ms: DEFAULT_NETWORK_IDLE_MS,
                },
                timeout_ms: 2000,
            }),
        })
    );

    // Invalid bounds
    let invalid_arg_cases = [
        WaitRequest {
            condition: BridgeWaitCondition::DomReady,
            timeout_ms: 0,
        },
        WaitRequest {
            condition: BridgeWaitCondition::TextPresent {
                text: "   ".to_string(),
            },
            timeout_ms: 1000,
        },
        WaitRequest {
            condition: BridgeWaitCondition::TextGone {
                text: String::new(),
            },
            timeout_ms: 1000,
        },
        WaitRequest {
            condition: BridgeWaitCondition::UrlMatches {
                pattern: "  ".to_string(),
            },
            timeout_ms: 1000,
        },
        WaitRequest {
            condition: BridgeWaitCondition::ElementEnabled {
                element_id: String::new(),
            },
            timeout_ms: 1000,
        },
        WaitRequest {
            condition: BridgeWaitCondition::NetworkIdle {
                idle_ms: MIN_NETWORK_IDLE_MS - 1,
            },
            timeout_ms: 1000,
        },
    ];
    for req in invalid_arg_cases {
        let Err(err) = req.validate() else {
            return Err("expected validation failure".into());
        };
        assert_eq!(err.error_code(), "INVALID_ARGUMENT");
    }

    let resource_limit_cases = [
        WaitRequest {
            condition: BridgeWaitCondition::DomReady,
            timeout_ms: MAX_WAIT_TIMEOUT_MS + 1,
        },
        WaitRequest {
            condition: BridgeWaitCondition::TextPresent {
                text: "a".repeat(MAX_WAIT_TEXT_LEN + 1),
            },
            timeout_ms: 1000,
        },
        WaitRequest {
            condition: BridgeWaitCondition::UrlMatches {
                pattern: "a".repeat(MAX_WAIT_URL_PATTERN_LEN + 1),
            },
            timeout_ms: 1000,
        },
        WaitRequest {
            condition: BridgeWaitCondition::NetworkIdle {
                idle_ms: MAX_NETWORK_IDLE_MS + 1,
            },
            timeout_ms: 1000,
        },
    ];
    for req in resource_limit_cases {
        let Err(err) = req.validate() else {
            return Err("expected resource limit failure".into());
        };
        assert_eq!(err.error_code(), "RESOURCE_LIMIT");
    }

    Ok(())
}

#[test]
fn read_request_and_response_round_trip_redact_debug_and_validate_bounds() -> Result<(), BridgeError>
{
    assert_eq!(MIN_READ_MAX_CHARS, 256);
    assert_eq!(DEFAULT_READ_MAX_CHARS, 16_000);
    assert_eq!(MAX_READ_MAX_CHARS, 100_000);

    let req = ReadRequest {
        max_chars: DEFAULT_READ_MAX_CHARS,
        include_links: true,
        root_element_id: Some("b_42".to_string()),
    };
    if let Err(err) = req.validate() {
        return Err(BridgeError::InvalidMessage(serde::de::Error::custom(
            err.to_string(),
        )));
    }

    let msg = BridgeMessage::request(BridgeRequest {
        request_id: "req_read".to_string(),
        revision: DocumentRevision::first(),
        op: BridgeOp::Read(req),
    });
    let json = msg.to_json()?;
    assert_eq!(BridgeMessage::from_json(&json)?, msg);

    let resp = BridgeMessage::response(BridgeResponse {
        request_id: "req_read".to_string(),
        revision: DocumentRevision::first(),
        result: BridgeResult::Read(RawReadResult {
            url: "https://example.com/article".to_string(),
            title: "Example".to_string(),
            markdown: "SECRET_PAGE_CONTENT_DO_NOT_LOG".to_string(),
            truncated: false,
            char_count: 30,
            warnings: vec![],
        }),
    });
    let resp_json = resp.to_json()?;
    assert_eq!(BridgeMessage::from_json(&resp_json)?, resp);
    let debug_str = format!("{resp:?}");
    assert!(!debug_str.contains("SECRET_PAGE_CONTENT_DO_NOT_LOG"));
    assert!(debug_str.contains("<redacted>"));

    let too_small = ReadRequest {
        max_chars: MIN_READ_MAX_CHARS - 1,
        include_links: true,
        root_element_id: None,
    };
    assert!(matches!(
        too_small.validate(),
        Err(ref err) if err.error_code() == "INVALID_ARGUMENT"
    ));

    let empty_root = ReadRequest {
        max_chars: DEFAULT_READ_MAX_CHARS,
        include_links: false,
        root_element_id: Some("  ".to_string()),
    };
    assert!(matches!(
        empty_root.validate(),
        Err(ref err) if err.error_code() == "INVALID_ARGUMENT"
    ));

    let too_large = ReadRequest {
        max_chars: MAX_READ_MAX_CHARS + 1,
        include_links: true,
        root_element_id: None,
    };
    assert!(matches!(
        too_large.validate(),
        Err(ref err) if err.error_code() == "RESOURCE_LIMIT"
    ));

    Ok(())
}

#[test]
fn upload_file_request_round_trips_redacts_content_and_validates() -> Result<(), BridgeError> {
    use page_bridge::{BridgeUploadFile, UploadFileRequest};

    let req = UploadFileRequest {
        element_id: "b_file_1".to_string(),
        files: vec![BridgeUploadFile {
            name: "report.pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            content_base64: "U0VDUkVUX0ZJTEVfQ09OVEVOVA==".to_string(),
        }],
    };
    req.validate()
        .map_err(|err| BridgeError::InvalidMessage(serde::de::Error::custom(err.to_string())))?;

    let msg = BridgeMessage::request(BridgeRequest {
        request_id: "req_upload_1".to_string(),
        revision: DocumentRevision::first(),
        op: BridgeOp::UploadFile(req),
    });
    let json = msg.to_json()?;
    assert_eq!(BridgeMessage::from_json(&json)?, msg);

    let debug_str = format!("{msg:?}");
    assert!(!debug_str.contains("U0VDUkVUX0ZJTEVfQ09OVEVOVA=="));
    assert!(debug_str.contains("<redacted>"));

    // Reject path separator in bridge filename (defense-in-depth).
    let bad_name = UploadFileRequest {
        element_id: "b_file_1".to_string(),
        files: vec![BridgeUploadFile {
            name: "../etc/passwd".to_string(),
            mime_type: "text/plain".to_string(),
            content_base64: "aGk=".to_string(),
        }],
    };
    assert!(matches!(
        bad_name.validate(),
        Err(ref err) if err.error_code() == "INVALID_ARGUMENT"
    ));

    // Reject empty files list.
    let empty_files = UploadFileRequest {
        element_id: "b_file_1".to_string(),
        files: Vec::new(),
    };
    assert!(matches!(
        empty_files.validate(),
        Err(ref err) if err.error_code() == "INVALID_ARGUMENT"
    ));

    Ok(())
}

#[test]
fn action_effect_redacts_debug_and_clamps_bounds() -> Result<(), BridgeError> {
    use page_bridge::{
        ActionEffect, AriaChange, MAX_EFFECT_ARIA_CHANGES, MAX_EFFECT_NEW_POPUPS,
        MAX_EFFECT_TEXT_LEN,
    };

    let mut aria_changes = Vec::new();
    for i in 0..25 {
        aria_changes.push(AriaChange {
            target: Some(format!("target-{i}")),
            attribute: "aria-selected".to_string(),
            before: Some("false".to_string()),
            after: Some("true".to_string()),
        });
    }
    let new_popups: Vec<String> = (0..15).map(|i| format!("dialog: Popup {i}")).collect();
    let long_value = "x".repeat(400);

    let msg = BridgeMessage::response(BridgeResponse {
        request_id: "req_eff".to_string(),
        revision: DocumentRevision::first(),
        result: BridgeResult::Action(ActionOutcome {
            performed: true,
            navigation_observed: false,
            dom_changed: true,
            effect: Some(ActionEffect {
                target_state_changed: true,
                aria_changes,
                value_after: Some(long_value.clone()),
                focus_changed: true,
                new_popups,
            }),
        }),
    });

    let debug_str = format!("{msg:?}");
    assert!(!debug_str.contains(&long_value));
    assert!(debug_str.contains("<redacted>"));

    let json = msg.to_json()?;
    let decoded = BridgeMessage::from_json(&json)?;
    let BridgePayload::Response(BridgeResponse {
        result: BridgeResult::Action(outcome),
        ..
    }) = decoded.payload
    else {
        return Err(BridgeError::InvalidMessage(serde::de::Error::custom(
            "expected action response",
        )));
    };
    let effect = outcome
        .effect
        .ok_or_else(|| BridgeError::InvalidMessage(serde::de::Error::custom("expected effect")))?;
    assert_eq!(effect.aria_changes.len(), MAX_EFFECT_ARIA_CHANGES);
    assert_eq!(effect.new_popups.len(), MAX_EFFECT_NEW_POPUPS);
    assert_eq!(
        effect.value_after.as_deref().map(str::len),
        Some(MAX_EFFECT_TEXT_LEN)
    );
    Ok(())
}
