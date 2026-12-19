//! Rust-side sensitivity detection and value masking.
//!
//! Page-bridge output is untrusted input. Even when the injected JS bridge
//! marks `sensitive: false`, Rust re-validates `input_type`, `role`, and label
//! heuristics so password, hidden, payment, and secret fields never retain a
//! `value` in [`SnapshotElement`](browser_domain::SnapshotElement).

use page_bridge::RawBridgeElement;

const SENSITIVE_KEYWORDS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "passcode",
    "pin",
    "cvv",
    "cvc",
    "csc",
    "card number",
    "card-number",
    "card_number",
    "cardnumber",
    "cc-num",
    "cc_num",
    "credit card",
    "credit-card",
    "credit_card",
    "iban",
    "routing number",
    "routing-number",
    "routing_number",
    "ssn",
    "secret",
    "api key",
    "api-key",
    "api_key",
    "one-time-code",
    "otp",
];

const INPUT_LIKE_ROLES: &[&str] = &["textbox", "searchbox", "combobox", "spinbutton", "password"];

/// Returns `true` if `raw` should be treated as a sensitive element whose
/// `value` must be omitted.
pub(crate) fn is_sensitive(raw: &RawBridgeElement) -> bool {
    if raw.sensitive {
        return true;
    }

    if let Some(input_type) = raw.input_type.as_deref() {
        let normalized = input_type.trim().to_ascii_lowercase();
        if matches!(normalized.as_str(), "password" | "hidden") {
            return true;
        }
    }

    let role_lower = raw.role.trim().to_ascii_lowercase();
    if role_lower == "password" {
        return true;
    }

    if INPUT_LIKE_ROLES.contains(&role_lower.as_str()) {
        if let Some(name) = raw.name.as_deref() {
            if contains_sensitive_keyword(name) {
                return true;
            }
        }
    }

    false
}

fn contains_sensitive_keyword(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    SENSITIVE_KEYWORDS.iter().any(|&kw| {
        let kw_bytes = kw.as_bytes();
        let mut start = 0;
        while let Some(pos) = lower[start..].find(kw) {
            let abs = start + pos;
            let end = abs + kw_bytes.len();
            let left_ok = abs == 0 || !bytes[abs - 1].is_ascii_alphanumeric();
            let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
            if left_ok && right_ok {
                return true;
            }
            start = abs + 1;
        }
        false
    })
}
