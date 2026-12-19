use page_bridge::{BridgeMessage, BRIDGE_JS_V1, BRIDGE_PROTOCOL_VERSION};

#[test]
fn security_page_js_cannot_invoke_privileged_commands_via_bridge_schema() {
    let privileged_payloads = [
        // Attempted shell/process execution op
        format!(
            r#"{{"version":{BRIDGE_PROTOCOL_VERSION},"payload":{{"kind":"request","request_id":"r1","revision":1,"op":{{"type":"exec","cmd":"whoami"}}}}}}"#
        ),
        // Attempted filesystem read op
        format!(
            r#"{{"version":{BRIDGE_PROTOCOL_VERSION},"payload":{{"kind":"request","request_id":"r2","revision":1,"op":{{"type":"fs_read","path":"/etc/passwd"}}}}}}"#
        ),
        // Attempted token exfiltration op
        format!(
            r#"{{"version":{BRIDGE_PROTOCOL_VERSION},"payload":{{"kind":"request","request_id":"r3","revision":1,"op":{{"type":"get_token"}}}}}}"#
        ),
        // Attempted arbitrary JS eval op
        format!(
            r#"{{"version":{BRIDGE_PROTOCOL_VERSION},"payload":{{"kind":"request","request_id":"r4","revision":1,"op":{{"type":"eval","script":"alert(1)"}}}}}}"#
        ),
        // Attempted unknown field smuggling on a valid op (deny_unknown_fields)
        format!(
            r#"{{"version":{BRIDGE_PROTOCOL_VERSION},"payload":{{"kind":"request","request_id":"r5","revision":1,"op":{{"type":"click","element_id":"b_1","__privileged":true}}}}}}"#
        ),
        // Attempted unknown top-level field
        format!(
            r#"{{"version":{BRIDGE_PROTOCOL_VERSION},"extra":"smuggled","payload":{{"kind":"event","revision":1,"event":{{"type":"dom_ready"}}}}}}"#
        ),
        // Unsupported protocol version
        r#"{"version":999,"payload":{"kind":"event","revision":1,"event":{"type":"dom_ready"}}}"#
            .to_owned(),
    ];

    for raw in privileged_payloads {
        let parsed = BridgeMessage::from_json(&raw);
        assert!(
            parsed.is_err(),
            "bridge schema must reject privileged/malformed payload: {raw}"
        );
    }
}

#[test]
fn security_bridge_js_asset_contains_no_privileged_or_secret_references() {
    let lower = BRIDGE_JS_V1.to_ascii_lowercase();
    for forbidden in [
        "mcp-token",
        "mcp_token",
        "bearer ",
        "child_process",
        "execsync",
        "require(",
        "0.0.0.0",
    ] {
        assert!(
            !lower.contains(forbidden),
            "bridge-v1.js must not reference forbidden pattern `{forbidden}`"
        );
    }
}
