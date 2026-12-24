#![allow(clippy::unwrap_used, clippy::expect_used)]

use browser_domain::{BrowserError, DeterministicRandom, DocumentRevision, SnapshotLimits, TabId};
use page_bridge::{RawBridgeElement, RawSnapshot};
use snapshot::{ElementRegistry, SnapshotBuilder};

fn tab(n: u8) -> TabId {
    TabId::parse(&format!("tab_{n:016x}")).expect("valid tab id")
}

fn raw_el(bridge_id: &str, role: &str) -> RawBridgeElement {
    RawBridgeElement {
        bridge_id: bridge_id.to_owned(),
        role: role.to_owned(),
        name: None,
        text: None,
        visible: true,
        enabled: true,
        checked: None,
        selected: None,
        sensitive: false,
        input_type: None,
        value: None,
        frame_id: None,
    }
}

#[test]
fn builds_snapshot_and_registers_elements() {
    let builder = SnapshotBuilder::new(SnapshotLimits::default());
    let mut registry = ElementRegistry::new();
    let mut rng = DeterministicRandom::new(10);
    let tab_id = tab(1);
    let rev = DocumentRevision::first();

    let mut btn = raw_el("b_1", "button");
    btn.name = Some("Continue".to_owned());

    let mut heading = raw_el("b_2", "heading");
    heading.text = Some("Welcome".to_owned());

    let raw = RawSnapshot {
        url: "https://example.com/login".to_owned(),
        title: String::new(),
        elements: vec![btn, heading],
        truncated: false,
        warnings: Vec::new(),
    };

    let snap = builder
        .build(tab_id, rev, raw, &mut registry, &mut rng)
        .expect("build snapshot");

    assert_eq!(snap.tab_id, tab_id);
    assert_eq!(snap.url, "https://example.com/login");
    assert_eq!(snap.title, None);
    assert_eq!(snap.document_revision, rev);
    assert!(!snap.truncated);
    assert!(snap.warnings.is_empty());
    assert_eq!(snap.elements.len(), 2);

    assert_eq!(snap.elements[0].role, "button");
    assert_eq!(snap.elements[0].name.as_deref(), Some("Continue"));
    assert_eq!(
        registry
            .resolve(tab_id, snap.elements[0].element_id, rev)
            .expect("resolve button"),
        "b_1"
    );
    assert_eq!(
        registry
            .resolve(tab_id, snap.elements[1].element_id, rev)
            .expect("resolve heading"),
        "b_2"
    );
}

#[test]
fn masks_sensitive_values_across_bridge_flag_input_type_and_heuristics() {
    let builder = SnapshotBuilder::new(SnapshotLimits::default());
    let mut registry = ElementRegistry::new();
    let mut rng = DeterministicRandom::new(20);
    let tab_id = tab(1);
    let rev = DocumentRevision::first();

    let mut flagged = raw_el("b_1", "textbox");
    flagged.sensitive = true;
    flagged.name = Some("Secret".to_owned());
    flagged.value = Some("hunter2".to_owned());

    let mut pwd_type = raw_el("b_2", "textbox");
    pwd_type.sensitive = false;
    pwd_type.input_type = Some("PASSWORD".to_owned());
    pwd_type.name = Some("Account Key".to_owned());
    pwd_type.value = Some("s3cr3t".to_owned());

    let mut hidden_type = raw_el("b_3", "textbox");
    hidden_type.sensitive = false;
    hidden_type.input_type = Some("hidden".to_owned());
    hidden_type.value = Some("csrf_token_xyz".to_owned());

    let mut cc_heuristic = raw_el("b_4", "textbox");
    cc_heuristic.sensitive = false;
    cc_heuristic.input_type = Some("text".to_owned());
    cc_heuristic.name = Some("Credit Card Number".to_owned());
    cc_heuristic.value = Some("4111111111111111".to_owned());

    let mut username = raw_el("b_5", "textbox");
    username.name = Some("Username".to_owned());
    username.input_type = Some("text".to_owned());
    username.value = Some("alice".to_owned());

    let mut spinning = raw_el("b_6", "textbox");
    spinning.name = Some("Spinning Speed".to_owned());
    spinning.input_type = Some("text".to_owned());
    spinning.value = Some("1200".to_owned());

    let raw = RawSnapshot {
        url: "https://example.com/pay".to_owned(),
        title: "Pay".to_owned(),
        elements: vec![
            flagged,
            pwd_type,
            hidden_type,
            cc_heuristic,
            username,
            spinning,
        ],
        truncated: false,
        warnings: Vec::new(),
    };

    let snap = builder
        .build(tab_id, rev, raw, &mut registry, &mut rng)
        .expect("build snapshot");

    for (idx, element) in snap.elements.iter().enumerate().take(4) {
        assert!(element.sensitive, "element {idx} must be sensitive");
        assert_eq!(element.value, None, "element {idx} value must be None");
        assert_eq!(element.value(), None);
    }
    assert!(!snap.elements[4].sensitive);
    assert_eq!(snap.elements[4].value.as_deref(), Some("alice"));
    assert!(!snap.elements[5].sensitive);
    assert_eq!(snap.elements[5].value.as_deref(), Some("1200"));

    let json = serde_json::to_string(&snap).expect("serialize snapshot");
    for secret in ["hunter2", "s3cr3t", "csrf_token_xyz", "4111111111111111"] {
        assert!(
            !json.contains(secret),
            "secret {secret} must never appear in serialized snapshot"
        );
    }
}

#[test]
fn applies_max_elements_limit_and_skips_registering_dropped_elements() {
    let limits = SnapshotLimits::new(2, 200, 100_000).expect("valid limits");
    let builder = SnapshotBuilder::new(limits);
    let mut registry = ElementRegistry::new();
    let mut rng = DeterministicRandom::new(30);
    let tab_id = tab(1);
    let rev = DocumentRevision::first();

    let raw = RawSnapshot {
        url: "https://example.com".to_owned(),
        title: "Test".to_owned(),
        elements: vec![
            raw_el("b_1", "button"),
            raw_el("b_2", "button"),
            raw_el("b_3", "button"),
            raw_el("b_4", "button"),
        ],
        truncated: false,
        warnings: Vec::new(),
    };

    let snap = builder
        .build(tab_id, rev, raw, &mut registry, &mut rng)
        .expect("build snapshot");

    assert_eq!(snap.elements.len(), 2);
    assert!(snap.truncated);
    assert!(snap.warnings.iter().any(|w| w == "element limit reached"));
    assert_eq!(registry.active_count(tab_id), 2);
}

#[test]
fn applies_per_node_text_cap_on_utf8_boundaries() {
    let limits = SnapshotLimits::new(10, 5, 100_000).expect("valid limits");
    let builder = SnapshotBuilder::new(limits);
    let mut registry = ElementRegistry::new();
    let mut rng = DeterministicRandom::new(31);
    let tab_id = tab(1);
    let rev = DocumentRevision::first();

    let mut heading = raw_el("b_1", "heading");
    heading.text = Some("héllo world".to_owned());

    let raw = RawSnapshot {
        url: "https://example.com".to_owned(),
        title: "Example".to_owned(),
        elements: vec![heading],
        truncated: false,
        warnings: Vec::new(),
    };

    let snap = builder
        .build(tab_id, rev, raw, &mut registry, &mut rng)
        .expect("build snapshot");

    assert_eq!(snap.elements[0].text.as_deref(), Some("héllo"));
    assert_eq!(snap.title.as_deref(), Some("Examp"));
    assert!(snap.truncated);
    assert!(snap.warnings.iter().any(|w| w == "element text truncated"));
}

#[test]
fn applies_total_chars_and_total_bytes_limits() {
    let char_limits = SnapshotLimits::new(10, 50, 12).expect("valid limits");
    let char_builder = SnapshotBuilder::new(char_limits);
    let mut registry = ElementRegistry::new();
    let mut rng = DeterministicRandom::new(32);
    let tab_id = tab(1);
    let rev = DocumentRevision::first();

    let mut first = raw_el("b_1", "paragraph");
    first.text = Some("12345678".to_owned());
    let mut second = raw_el("b_2", "paragraph");
    second.text = Some("abcdefgh".to_owned());

    let raw_chars = RawSnapshot {
        url: "https://example.com".to_owned(),
        title: "Chars".to_owned(),
        elements: vec![first.clone(), second.clone()],
        truncated: false,
        warnings: Vec::new(),
    };

    let snap_chars = char_builder
        .build(tab_id, rev, raw_chars, &mut registry, &mut rng)
        .expect("build char-limited snapshot");
    assert_eq!(snap_chars.elements.len(), 1);
    assert!(snap_chars.truncated);
    assert!(snap_chars
        .warnings
        .iter()
        .any(|w| w == "total text limit reached"));

    // Byte limit test
    assert!(matches!(
        SnapshotBuilder::default().with_max_total_bytes(0),
        Err(BrowserError::InvalidArgument { .. })
    ));

    let byte_builder = SnapshotBuilder::new(SnapshotLimits::default())
        .with_max_total_bytes(20)
        .expect("valid byte limit");
    let raw_bytes = RawSnapshot {
        url: "https://example.com".to_owned(),
        title: "Bytes".to_owned(),
        elements: vec![first, second],
        truncated: false,
        warnings: Vec::new(),
    };
    let snap_bytes = byte_builder
        .build(tab_id, rev.next(), raw_bytes, &mut registry, &mut rng)
        .expect("build byte-limited snapshot");
    assert_eq!(snap_bytes.elements.len(), 1);
    assert!(snap_bytes.truncated);
    assert!(snap_bytes
        .warnings
        .iter()
        .any(|w| w == "total byte limit reached"));
}

#[test]
fn preserves_bridge_truncation_and_invalidates_prior_revision_on_rebuild() {
    let builder = SnapshotBuilder::default();
    let mut registry = ElementRegistry::new();
    let mut rng = DeterministicRandom::new(33);
    let tab_id = tab(1);
    let rev_1 = DocumentRevision::first();
    let rev_2 = rev_1.next();

    let raw_1 = RawSnapshot {
        url: "https://example.com/1".to_owned(),
        title: "Page 1".to_owned(),
        elements: vec![raw_el("b_1", "button")],
        truncated: true,
        warnings: vec!["max depth reached".to_owned()],
    };

    let snap_1 = builder
        .build(tab_id, rev_1, raw_1, &mut registry, &mut rng)
        .expect("snap 1");
    assert!(snap_1.truncated);
    assert!(snap_1.warnings.iter().any(|w| w == "max depth reached"));
    let el_1 = snap_1.elements[0].element_id;

    let raw_2 = RawSnapshot {
        url: "https://example.com/2".to_owned(),
        title: "Page 2".to_owned(),
        elements: vec![raw_el("b_2", "link")],
        truncated: false,
        warnings: Vec::new(),
    };

    let snap_2 = builder
        .build(tab_id, rev_2, raw_2, &mut registry, &mut rng)
        .expect("snap 2");
    let el_2 = snap_2.elements[0].element_id;

    assert!(matches!(
        registry.resolve(tab_id, el_1, rev_1),
        Err(BrowserError::StaleElement { .. })
    ));
    assert!(matches!(
        registry.resolve(tab_id, el_1, rev_2),
        Err(BrowserError::StaleElement { .. })
    ));
    assert_eq!(
        registry.resolve(tab_id, el_2, rev_2).expect("resolve el_2"),
        "b_2"
    );
}

#[test]
fn golden_snapshot_json_matches_mcp_spec_shape() {
    let builder = SnapshotBuilder::default();
    let mut registry = ElementRegistry::new();
    let mut rng = DeterministicRandom::new(2026);
    let tab_id = TabId::parse("tab_0123456789abcdef").expect("valid tab");
    let rev = DocumentRevision::first().next();

    let mut email = raw_el("b_email", "textbox");
    email.name = Some("Email".to_owned());
    email.input_type = Some("email".to_owned());
    email.value = Some("user@example.com".to_owned());

    let mut password = raw_el("b_pwd", "textbox");
    password.name = Some("Password".to_owned());
    password.input_type = Some("password".to_owned());
    password.value = Some("super-secret-password".to_owned());

    let mut submit = raw_el("b_submit", "button");
    submit.name = Some("Sign in".to_owned());

    let raw = RawSnapshot {
        url: "https://example.com/login".to_owned(),
        title: "Sign in".to_owned(),
        elements: vec![email, password, submit],
        truncated: false,
        warnings: Vec::new(),
    };

    let snap = builder
        .build(tab_id, rev, raw, &mut registry, &mut rng)
        .expect("golden snapshot");
    let actual: serde_json::Value = serde_json::to_value(&snap).expect("to json value");

    let expected = serde_json::json!({
        "tab_id": "tab_0123456789abcdef",
        "url": "https://example.com/login",
        "title": "Sign in",
        "document_revision": 2,
        "elements": [
            {
                "element_id": "el_77e9f34ed52609b0",
                "role": "textbox",
                "name": "Email",
                "visible": true,
                "enabled": true,
                "value": "user@example.com"
            },
            {
                "element_id": "el_10bb4e23e5f618b7",
                "role": "textbox",
                "name": "Password",
                "visible": true,
                "enabled": true,
                "sensitive": true
            },
            {
                "element_id": "el_41368e7e7a421924",
                "role": "button",
                "name": "Sign in",
                "visible": true,
                "enabled": true
            }
        ],
        "truncated": false,
        "warnings": []
    });

    assert_eq!(actual, expected);
}

#[test]
fn deduplicates_bridge_warnings_and_preserves_shadow_dom_masking() {
    let builder = SnapshotBuilder::new(SnapshotLimits::default());
    let mut registry = ElementRegistry::new();
    let mut rng = DeterministicRandom::new(99);
    let tab_id = tab(3);
    let rev = DocumentRevision::first();

    let mut shadow_pw = raw_el("b_10", "textbox");
    shadow_pw.name = Some("Shadow Password".to_owned());
    shadow_pw.input_type = Some("password".to_owned());
    shadow_pw.value = Some("shadow-secret-123".to_owned());

    let mut shadow_btn = raw_el("b_11", "button");
    shadow_btn.name = Some("Shadow Submit".to_owned());

    let raw = RawSnapshot {
        url: "https://example.com/shadow".to_owned(),
        title: "Shadow".to_owned(),
        elements: vec![shadow_pw, shadow_btn],
        truncated: true,
        warnings: vec![
            "closed shadow DOM skipped".to_owned(),
            "closed shadow DOM skipped".to_owned(),
            "max depth reached".to_owned(),
        ],
    };

    let snap = builder
        .build(tab_id, rev, raw, &mut registry, &mut rng)
        .expect("build snapshot");

    assert_eq!(
        snap.warnings,
        vec![
            "closed shadow DOM skipped".to_owned(),
            "max depth reached".to_owned(),
        ]
    );
    assert!(snap.elements[0].sensitive);
    assert_eq!(snap.elements[0].value, None);
    assert_eq!(
        registry
            .resolve(tab_id, snap.elements[1].element_id, rev)
            .expect("resolve shadow button"),
        "b_11"
    );
}

#[test]
fn registers_iframe_metadata_internally_without_exposing_it_in_snapshot_json() {
    let builder = SnapshotBuilder::new(SnapshotLimits::default());
    let mut registry = ElementRegistry::new();
    let mut rng = DeterministicRandom::new(101);
    let tab_id = tab(4);
    let rev = DocumentRevision::first();

    let mut main_btn = raw_el("b_1", "button");
    main_btn.name = Some("Main Button".to_owned());

    let mut frame_btn = raw_el("b_2", "button");
    frame_btn.name = Some("Frame Button".to_owned());
    frame_btn.frame_id = Some("f_1".to_owned());

    let raw = RawSnapshot {
        url: "https://example.com/iframe".to_owned(),
        title: "Iframe Host".to_owned(),
        elements: vec![main_btn, frame_btn],
        truncated: false,
        warnings: vec!["cross_origin_iframe_skipped: 1".to_owned()],
    };

    let snap = builder
        .build(tab_id, rev, raw, &mut registry, &mut rng)
        .expect("build snapshot");

    assert_eq!(
        snap.warnings,
        vec!["cross_origin_iframe_skipped: 1".to_owned()]
    );
    assert_eq!(
        registry
            .resolve_frame(tab_id, snap.elements[0].element_id, rev)
            .expect("main element frame"),
        None
    );
    assert_eq!(
        registry
            .resolve_frame(tab_id, snap.elements[1].element_id, rev)
            .expect("iframe element frame"),
        Some("f_1")
    );

    let json = serde_json::to_string(&snap).expect("serialize snapshot");
    assert!(!json.contains("frame_id"), "frame_id must remain internal");
    assert!(
        !json.contains("f_1"),
        "internal frame_id must not leak to wire"
    );
}
