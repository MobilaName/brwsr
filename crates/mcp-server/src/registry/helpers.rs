use std::sync::Arc;

use page_bridge::{DEFAULT_NETWORK_IDLE_MS, MAX_NETWORK_IDLE_MS, MIN_NETWORK_IDLE_MS};
use rmcp::model::Tool;
use serde_json::{json, Map, Value};

use super::{DEFAULT_WAIT_TIMEOUT_MS, MAX_BATCH_STEPS, MAX_SCROLL_AMOUNT, MAX_WAIT_TIMEOUT_MS};

pub(super) fn tool(
    name: &'static str,
    description: &'static str,
    schema: Map<String, Value>,
) -> Tool {
    Tool::new(name, description, Arc::new(schema))
}

pub(super) fn tab_id_only_schema(tab_id_desc: &str) -> Map<String, Value> {
    object_schema(
        vec![("tab_id", non_empty_string_prop(tab_id_desc))],
        &["tab_id"],
    )
}

pub(super) fn object_schema(
    properties: Vec<(&str, Value)>,
    required: &[&str],
) -> Map<String, Value> {
    let mut props = Map::new();
    for (name, prop_schema) in properties {
        props.insert(name.to_owned(), prop_schema);
    }

    let mut schema = Map::new();
    schema.insert("type".to_owned(), Value::String("object".to_owned()));
    schema.insert("properties".to_owned(), Value::Object(props));
    if !required.is_empty() {
        schema.insert(
            "required".to_owned(),
            Value::Array(
                required
                    .iter()
                    .map(|field| Value::String((*field).to_owned()))
                    .collect(),
            ),
        );
    }
    schema.insert("additionalProperties".to_owned(), Value::Bool(false));
    schema
}

pub(super) fn string_prop(description: &str) -> Value {
    json!({
        "type": "string",
        "description": description,
    })
}

pub(super) fn non_empty_string_prop(description: &str) -> Value {
    json!({
        "type": "string",
        "minLength": 1,
        "description": description,
    })
}

pub(super) fn bounded_string_prop(
    description: &str,
    min_length: Option<usize>,
    max_length: usize,
) -> Value {
    let mut obj = Map::new();
    obj.insert("type".to_owned(), Value::String("string".to_owned()));
    if let Some(min) = min_length {
        obj.insert("minLength".to_owned(), Value::from(min));
    }
    obj.insert("maxLength".to_owned(), Value::from(max_length));
    obj.insert(
        "description".to_owned(),
        Value::String(description.to_owned()),
    );
    Value::Object(obj)
}

pub(super) fn bool_prop(description: &str, default: bool) -> Value {
    json!({
        "type": "boolean",
        "default": default,
        "description": description,
    })
}

pub(super) fn int_prop(
    description: &str,
    minimum: u64,
    maximum: Option<u64>,
    default: Option<u64>,
) -> Value {
    let mut obj = Map::new();
    obj.insert("type".to_owned(), Value::String("integer".to_owned()));
    obj.insert("minimum".to_owned(), Value::from(minimum));
    if let Some(max) = maximum {
        obj.insert("maximum".to_owned(), Value::from(max));
    }
    if let Some(def) = default {
        obj.insert("default".to_owned(), Value::from(def));
    }
    obj.insert(
        "description".to_owned(),
        Value::String(description.to_owned()),
    );
    Value::Object(obj)
}

pub(super) fn signed_int_prop(description: &str, minimum: i64, maximum: i64) -> Value {
    json!({
        "type": "integer",
        "minimum": minimum,
        "maximum": maximum,
        "description": description,
    })
}

pub(super) fn enum_prop(description: &str, variants: &[&str], default: Option<&str>) -> Value {
    let mut obj = Map::new();
    obj.insert("type".to_owned(), Value::String("string".to_owned()));
    obj.insert(
        "enum".to_owned(),
        Value::Array(
            variants
                .iter()
                .map(|v| Value::String((*v).to_owned()))
                .collect(),
        ),
    );
    if let Some(def) = default {
        obj.insert("default".to_owned(), Value::String(def.to_owned()));
    }
    obj.insert(
        "description".to_owned(),
        Value::String(description.to_owned()),
    );
    Value::Object(obj)
}

pub(super) fn enum_array_prop(description: &str, variants: &[&str]) -> Value {
    let mut items = Map::new();
    items.insert("type".to_owned(), Value::String("string".to_owned()));
    items.insert(
        "enum".to_owned(),
        Value::Array(
            variants
                .iter()
                .map(|v| Value::String((*v).to_owned()))
                .collect(),
        ),
    );
    let mut obj = Map::new();
    obj.insert("type".to_owned(), Value::String("array".to_owned()));
    obj.insert("items".to_owned(), Value::Object(items));
    obj.insert(
        "description".to_owned(),
        Value::String(description.to_owned()),
    );
    Value::Object(obj)
}

pub(super) fn element_revision_schema() -> Map<String, Value> {
    object_schema(
        vec![
            (
                "tab_id",
                non_empty_string_prop("Opaque identifier of the target tab."),
            ),
            (
                "element_id",
                non_empty_string_prop("Opaque element identifier from the latest snapshot."),
            ),
            (
                "expected_revision",
                int_prop(
                    "Expected document revision for stale-element protection.",
                    0,
                    None,
                    None,
                ),
            ),
        ],
        &["tab_id", "element_id", "expected_revision"],
    )
}

pub(super) fn page_act_batch_schema() -> Map<String, Value> {
    object_schema(
        vec![
            (
                "tab_id",
                non_empty_string_prop("Opaque identifier of the target tab."),
            ),
            (
                "expected_revision",
                int_prop(
                    "Expected document revision for stale-element protection.",
                    0,
                    None,
                    None,
                ),
            ),
            (
                "steps",
                json!({
                    "type": "array",
                    "minItems": 1,
                    "maxItems": MAX_BATCH_STEPS,
                    "description": "Ordered sequence of 1 to 20 interaction steps to execute sequentially.",
                    "items": {
                        "type": "object",
                        "required": ["action"],
                        "properties": {
                            "action": {
                                "type": "string",
                                "enum": [
                                    "click",
                                    "hover",
                                    "type",
                                    "press_key",
                                    "select_option",
                                    "scroll",
                                    "wait",
                                    "credential_fill"
                                ],
                                "description": "Interaction primitive to execute."
                            },
                            "element_id": non_empty_string_prop("Target opaque element identifier (required for click, hover, type, select_option, credential_fill, and element_visible/element_enabled waits; optional for press_key)."),
                            "text": string_prop("Text to type (for type) or text to wait for (for text_present/text_gone waits)."),
                            "key": non_empty_string_prop("Key name or single printable ASCII character (for press_key)."),
                            "modifiers": enum_array_prop("Optional modifier keys held during press_key.", &["Control", "Alt", "Shift", "Meta"]),
                            "value": string_prop("Option value attribute to match (for select_option)."),
                            "label": string_prop("Option visible label/text to match (for select_option)."),
                            "index": int_prop("Zero-based option index to select (for select_option).", 0, None, None),
                            "direction": enum_prop("Scroll direction (for scroll).", &["up", "down", "left", "right"], None),
                            "amount": int_prop("Bounded scroll distance in pixels (for scroll).", 1, Some(MAX_SCROLL_AMOUNT), None),
                            "condition": enum_prop(
                                "Wait condition (for wait).",
                                &[
                                    "navigation_complete",
                                    "dom_ready",
                                    "element_visible",
                                    "element_enabled",
                                    "text_present",
                                    "text_gone",
                                    "url_matches",
                                    "network_idle",
                                ],
                                None,
                            ),
                            "pattern": non_empty_string_prop("URL substring or prefix pattern (for url_matches wait)."),
                            "idle_ms": int_prop(
                                "Quiet period in milliseconds with zero in-flight fetch/XHR requests (for network_idle wait).",
                                u64::from(MIN_NETWORK_IDLE_MS),
                                Some(u64::from(MAX_NETWORK_IDLE_MS)),
                                Some(u64::from(DEFAULT_NETWORK_IDLE_MS)),
                            ),
                            "timeout_ms": int_prop(
                                "Maximum wait timeout in milliseconds (for wait).",
                                1,
                                Some(MAX_WAIT_TIMEOUT_MS),
                                Some(DEFAULT_WAIT_TIMEOUT_MS),
                            ),
                            "kind": enum_prop("Credential field kind (for credential_fill).", &["username", "password", "otp"], None),
                            "domain": non_empty_string_prop("Optional domain override (for credential_fill)."),
                            "username": non_empty_string_prop("Optional username selector (for credential_fill)."),
                            "entry_id": non_empty_string_prop("Optional entry_id selector (for credential_fill).")
                        }
                    }
                }),
            ),
            (
                "stop_on_navigation",
                bool_prop(
                    "Abort remaining steps if a step triggers navigation or changes the document revision.",
                    true,
                ),
            ),
            (
                "stop_on_no_effect",
                bool_prop(
                    "Abort remaining steps if an action step produces no observable effect.",
                    false,
                ),
            ),
        ],
        &["tab_id", "expected_revision", "steps"],
    )
}
