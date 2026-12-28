//! The `page_snapshot` response model (MCP_SPEC.md §4).
//!
//! [`Snapshot`] and [`SnapshotElement`] mirror the spec's returned JSON
//! shape field-for-field with stable snake_case names. `element_id` is the
//! [`ElementId`] opaque string on the wire.
//!
//! Security (SECURITY.md §5): [`SnapshotElement`] implements `Serialize`
//! by hand, not via derive, so a sensitive element's `value` can never
//! reach the wire even if a builder stored one. Deserialization drops
//! `value` on sensitive elements too: a round trip must not resurrect
//! the secret. See [`SnapshotElement`]'s docs for the exact rules.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::ids::{ElementId, TabId};
use crate::revision::DocumentRevision;

/// One element of a snapshot, keyed by its opaque element ID.
///
/// Serde contract (field order and omission rules are part of the stable
/// MCP wire format, see `MCP_SPEC.md` §4):
///
/// - Serialization emits fields in declaration order:
///   `element_id`, `role`, `name`, `text`, `visible`, `enabled`,
///   `checked`, `selected`, `sensitive`, `value`.
/// - `name`, `text`, `checked`, `selected`, and `value` are omitted
///   when `None`; `sensitive` is omitted when `false`.
/// - `value` is **always omitted when `sensitive == true`**, even when
///   the in-memory field is `Some`. `sensitive` itself is still emitted
///   so agents can tell the element is a password/payment input.
/// - Deserialization accepts the same shape; `value` on a sensitive
///   element is silently dropped (the field becomes `None`) so the
///   secret does not survive a round trip inside the process. This is
///   a deliberate choice over rejecting the field: a client relaying
///   its own element data back must not break, but the value must not
///   persist.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SnapshotElement {
    /// Opaque element handle; serializes as the `el_` string form.
    pub element_id: ElementId,
    /// Accessibility role, e.g. `button`.
    pub role: String,
    /// Accessible name, when the element exposes one.
    pub name: Option<String>,
    /// Visible text content, bounded by snapshot limits.
    pub text: Option<String>,
    /// Whether the element is rendered and not hidden.
    pub visible: bool,
    /// Whether the element is interactive and not disabled.
    pub enabled: bool,
    /// Tri-state checkbox/radio state, when applicable.
    pub checked: Option<bool>,
    /// Whether an option is selected, when applicable.
    pub selected: Option<bool>,
    /// Whether the element is a password, payment, or other secret input.
    pub sensitive: bool,
    /// Current value, `None` for sensitive elements or valueless elements.
    ///
    /// The builder layer should store `None` for sensitive elements; the
    /// hand-rolled serde impls and [`Self::value`] guarantee the field
    /// never leaks even when a builder misses the invariant.
    pub value: Option<String>,
}

impl Serialize for SnapshotElement {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        // 9 fields plus `value`; `value` is skipped for sensitive elements
        // and for `None` non-sensitive values, so the count is a maximum.
        let mut state =
            serializer.serialize_struct("SnapshotElement", 10 - usize::from(self.sensitive))?;
        state.serialize_field("element_id", &self.element_id)?;
        state.serialize_field("role", &self.role)?;
        if let Some(name) = &self.name {
            state.serialize_field("name", name)?;
        }
        if let Some(text) = &self.text {
            state.serialize_field("text", text)?;
        }
        state.serialize_field("visible", &self.visible)?;
        state.serialize_field("enabled", &self.enabled)?;
        if let Some(checked) = &self.checked {
            state.serialize_field("checked", checked)?;
        }
        if let Some(selected) = &self.selected {
            state.serialize_field("selected", selected)?;
        }
        if self.sensitive {
            state.serialize_field("sensitive", &self.sensitive)?;
        } else if let Some(value) = &self.value {
            state.serialize_field("value", value)?;
        }
        state.end()
    }
}

/// Visitor for [`SnapshotElement`]: reads the spec-shaped JSON, drops
/// `value` when `sensitive` is set, and fills omitted fields with the
/// derive's defaults (`None` / `false`).
struct ElementVisitor;

impl<'de> serde::de::Visitor<'de> for ElementVisitor {
    type Value = SnapshotElement;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a SnapshotElement object")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        #[derive(Deserialize)]
        #[serde(field_identifier, rename_all = "snake_case")]
        enum Field {
            ElementId,
            Role,
            Name,
            Text,
            Visible,
            Enabled,
            Checked,
            Selected,
            Sensitive,
            Value,
            #[serde(other)]
            Other,
        }

        let mut element_id = None;
        let mut role = None;
        let mut name = None;
        let mut text = None;
        let mut visible = None;
        let mut enabled = None;
        let mut checked = None;
        let mut selected = None;
        let mut sensitive = false;
        let mut value = None;

        while let Some(key) = map.next_key::<Field>()? {
            match key {
                Field::ElementId => element_id = Some(map.next_value()?),
                Field::Role => role = Some(map.next_value()?),
                Field::Name => name = map.next_value()?,
                Field::Text => text = map.next_value()?,
                Field::Visible => visible = map.next_value()?,
                Field::Enabled => enabled = map.next_value()?,
                Field::Checked => checked = map.next_value()?,
                Field::Selected => selected = map.next_value()?,
                Field::Sensitive => sensitive = map.next_value()?,
                Field::Value => {
                    // Accept the field (an agent may echo our own object
                    // back) but never keep it for a sensitive element:
                    // the value must not survive a round trip.
                    let raw: Option<String> = map.next_value()?;
                    if !sensitive {
                        value = raw;
                    }
                }
                Field::Other => {
                    map.next_value::<serde::de::IgnoredAny>()?;
                }
            }
        }

        Ok(SnapshotElement {
            element_id: element_id.ok_or_else(|| A::Error::missing_field("element_id"))?,
            role: role.ok_or_else(|| A::Error::missing_field("role"))?,
            name,
            text,
            visible: visible.unwrap_or(true),
            enabled: enabled.unwrap_or(true),
            checked,
            selected,
            sensitive,
            value,
        })
    }
}

impl<'de> Deserialize<'de> for SnapshotElement {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(ElementVisitor)
    }
}

impl SnapshotElement {
    /// Builds a non-sensitive element with only the always-serialized
    /// fields set; all optional fields start `None`.
    pub fn new(element_id: ElementId, role: impl Into<String>) -> Self {
        Self {
            element_id,
            role: role.into(),
            name: None,
            text: None,
            visible: true,
            enabled: true,
            checked: None,
            selected: None,
            sensitive: false,
            value: None,
        }
    }

    /// The current value of this element.
    ///
    /// Always `None` for sensitive elements: the builder layer may store
    /// nothing at all, and this accessor makes the invariant checkable.
    pub fn value(&self) -> Option<&str> {
        if self.sensitive {
            None
        } else {
            self.value.as_deref()
        }
    }
}

/// The `page_snapshot` response payload (MCP_SPEC.md §4).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    /// Tab the snapshot was taken from.
    pub tab_id: TabId,
    /// The tab's current URL.
    pub url: String,
    /// The document title, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Revision of the document the elements belong to.
    pub document_revision: DocumentRevision,
    /// The snapshot's elements, bounded by [`crate::limits::SnapshotLimits`].
    pub elements: Vec<SnapshotElement>,
    /// Whether elements or text were dropped by limits.
    pub truncated: bool,
    /// Non-fatal problems the builder wants the agent to see.
    pub warnings: Vec<String>,
    /// Present when `since_revision` was requested but unavailable in cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_fallback: Option<String>,
}

/// Incremental delta returned by `page_snapshot` when `since_revision` hits cache.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct SnapshotDiff {
    /// Tab the snapshot was taken from.
    pub tab_id: TabId,
    /// The tab's current URL.
    pub url: String,
    /// The document title, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Always `true` for incremental diff responses.
    pub diff_mode: bool,
    /// Cached revision this diff was computed against.
    pub base_revision: DocumentRevision,
    /// Current revision of the document.
    pub document_revision: DocumentRevision,
    /// Elements added since `base_revision`.
    pub added: Vec<SnapshotElement>,
    /// Elements whose attributes/state changed since `base_revision`.
    pub changed: Vec<SnapshotElement>,
    /// Opaque IDs of elements from `base_revision` that are no longer present.
    pub removed: Vec<ElementId>,
    /// Whether elements or text were dropped by limits.
    pub truncated: bool,
    /// Non-fatal problems the builder wants the agent to see.
    pub warnings: Vec<String>,
}

/// Result of `page_snapshot`: either a full [`Snapshot`] or an incremental [`SnapshotDiff`].
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SnapshotOutcome {
    /// Incremental diff against a cached baseline snapshot.
    Diff(SnapshotDiff),
    /// Full snapshot (default or fallback when `since_revision` is unavailable).
    Full(Snapshot),
}

#[cfg(test)]
mod tests {
    use super::*;

    // Independent source of truth: MCP_SPEC.md §4 element example.
    const SPEC_ELEMENT_JSON: &str = r#"{
        "element_id": "el_7f31",
        "role": "button",
        "name": "Continue",
        "visible": true,
        "enabled": true
    }"#;

    fn spec_element() -> SnapshotElement {
        SnapshotElement {
            element_id: ElementId::parse("el_7f31000000000000").expect("valid element literal"),
            role: "button".to_owned(),
            name: Some("Continue".to_owned()),
            text: None,
            visible: true,
            enabled: true,
            checked: None,
            selected: None,
            sensitive: false,
            value: None,
        }
    }

    #[test]
    fn element_serializes_to_the_spec_shape() {
        let json = serde_json::to_string(&spec_element()).expect("element json");
        let value: serde_json::Value = serde_json::from_str(&json).expect("element value");

        // Exact field set and casing of MCP_SPEC.md §4, as a set: the spec
        // example shows a subset of optional fields omitted.
        let spec: serde_json::Value = serde_json::from_str(SPEC_ELEMENT_JSON).expect("spec");
        let mut spec_keys: Vec<&str> = spec
            .as_object()
            .expect("spec object")
            .keys()
            .map(|k| k.as_str())
            .collect();
        let mut ours: Vec<&str> = value
            .as_object()
            .expect("element object")
            .keys()
            .map(|k| k.as_str())
            .collect();
        spec_keys.sort_unstable();
        ours.sort_unstable();
        assert_eq!(
            ours, spec_keys,
            "serialized element keys must match the spec example"
        );

        assert_eq!(value["element_id"], "el_7f31000000000000");
        assert_eq!(value["role"], "button");
        assert_eq!(value["name"], "Continue");
        assert_eq!(value["visible"], true);
        assert_eq!(value["enabled"], true);
    }

    #[test]
    fn sensitive_elements_serialize_the_flag_and_omit_the_value() {
        let mut element = spec_element();
        element.sensitive = true;
        let value: serde_json::Value = serde_json::to_value(&element).expect("json value");
        assert_eq!(value["sensitive"], true, "the flag itself must be present");
        assert!(
            value.get("value").is_none(),
            "serialized sensitive element must omit value: {value}"
        );
    }

    #[test]
    fn element_round_trips_through_json() {
        let element = spec_element();
        let json = serde_json::to_string(&element).expect("element json");
        let back: SnapshotElement = serde_json::from_str(&json).expect("element back");
        assert_eq!(back, element);
    }

    #[test]
    fn sensitive_elements_serialize_no_secret_even_when_value_is_stored() {
        // CRITICAL regression: the accessor masks, but serde must not —
        // a builder that stores a secret must not leak it on the wire.
        let mut element = spec_element();
        element.sensitive = true;
        element.value = Some("hunter2".to_owned());
        let json = serde_json::to_string(&element).expect("element json");
        assert!(
            !json.contains("hunter2"),
            "sensitive value must never appear in serialized element: {json}"
        );
        let value: serde_json::Value = serde_json::from_str(&json).expect("value");
        assert!(
            value.get("value").is_none(),
            "value key must be absent: {json}"
        );
        assert_eq!(value["sensitive"], true);
    }

    #[test]
    fn sensitive_elements_drop_the_value_on_deserialize() {
        // A hostile or echoing client may include a value; the element
        // must not keep it once parsed.
        let mut element = spec_element();
        element.sensitive = true;
        element.value = Some("hunter2".to_owned());
        let json = serde_json::to_string(&element).expect("element json");
        assert!(!json.contains("hunter2"));

        let back: SnapshotElement = serde_json::from_str(&json).expect("element back");
        assert!(back.value.is_none(), "round trip must drop the value");
        assert!(back.sensitive);

        // Direct parse of a crafted payload with a value on a sensitive
        // element: the field is dropped, not rejected.
        let crafted = r#"{
            "element_id": "el_7f31000000000000",
            "role": "textbox",
            "sensitive": true,
            "value": "hunter2"
        }"#;
        let parsed: SnapshotElement = serde_json::from_str(crafted).expect("parsed");
        assert!(
            parsed.value.is_none(),
            "value on sensitive input is dropped"
        );
        assert!(!serde_json::to_string(&parsed)
            .expect("re-serialize")
            .contains("hunter2"));
    }

    #[test]
    fn sensitive_elements_never_expose_a_value() {
        let mut element = spec_element();
        element.sensitive = true;
        assert_eq!(element.value(), None, "value accessor must mask sensitive");
        assert!(
            element.value.is_none(),
            "sensitive elements must not carry a stored value"
        );
    }

    #[test]
    fn snapshot_serializes_with_the_spec_field_names() {
        let snapshot = Snapshot {
            tab_id: TabId::parse("tab_0123456789abcdef").expect("valid tab"),
            url: "https://example.com/".to_owned(),
            title: Some("Example Domain".to_owned()),
            document_revision: DocumentRevision::first().next(),
            elements: vec![spec_element()],
            truncated: false,
            warnings: Vec::new(),
            diff_fallback: None,
        };

        let value: serde_json::Value = serde_json::to_value(&snapshot).expect("snapshot value");
        // The exact top-level field set from MCP_SPEC.md §4.
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("snapshot object")
            .keys()
            .map(|k| k.as_str())
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "document_revision",
                "elements",
                "tab_id",
                "title",
                "truncated",
                "url",
                "warnings"
            ]
        );

        assert_eq!(value["tab_id"], "tab_0123456789abcdef");
        assert_eq!(value["url"], "https://example.com/");
        assert_eq!(value["title"], "Example Domain");
        assert_eq!(value["document_revision"], 2);
        assert_eq!(value["truncated"], false);
        assert_eq!(value["warnings"], serde_json::json!([]));
        assert!(value["elements"].as_array().expect("elements array").len() == 1);
    }

    #[test]
    fn snapshot_round_trips_through_json() {
        let snapshot = Snapshot {
            tab_id: TabId::parse("tab_0123456789abcdef").expect("valid tab"),
            url: "https://example.com/".to_owned(),
            title: None,
            document_revision: DocumentRevision::first(),
            elements: vec![spec_element()],
            truncated: true,
            warnings: vec!["max text chars exceeded".to_owned()],
            diff_fallback: None,
        };

        let json = serde_json::to_string(&snapshot).expect("snapshot json");
        let back: Snapshot = serde_json::from_str(&json).expect("snapshot back");
        assert_eq!(back, snapshot);
    }
}
