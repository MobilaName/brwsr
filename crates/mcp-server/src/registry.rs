//! Canonical registry of the MCP tools and their JSON input schemas.
//!
//! Tool names, parameters, and bounds are kept in lockstep with `MCP_SPEC.md` §4
//! and the committed golden schema fixture. Future tools listed in `MCP_SPEC.md`
//! §7 are intentionally excluded.

use std::sync::Arc;

use browser_domain::SnapshotLimits;
use browser_engine::{MAX_WINDOW_HEIGHT, MAX_WINDOW_WIDTH, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use credentials::service::{
    MAX_ALLOWED_DOMAINS, MAX_DOMAIN_LEN, MAX_LABEL_LEN, MAX_PASSWORD_LEN, MAX_TOTP_SECRET_LEN,
    MAX_USERNAME_LEN,
};
use page_bridge::{
    DEFAULT_NETWORK_IDLE_MS, DEFAULT_READ_MAX_CHARS, MAX_DRAG_DELTA, MAX_NETWORK_IDLE_MS,
    MAX_READ_MAX_CHARS, MIN_NETWORK_IDLE_MS, MIN_READ_MAX_CHARS,
};
use rmcp::model::Tool;
use serde_json::{json, Map, Value};
use transcription::{DEFAULT_READ_LIMIT, MAX_READ_LIMIT};

/// Maximum pixel distance accepted by `page_scroll`.
pub const MAX_SCROLL_AMOUNT: u64 = 10_000;
/// Default timeout in milliseconds for `page_wait`.
pub const DEFAULT_WAIT_TIMEOUT_MS: u64 = 10_000;
/// Maximum timeout in milliseconds accepted by `page_wait`.
pub const MAX_WAIT_TIMEOUT_MS: u64 = 30_000;

/// Builds the complete list of MVP tools returned by `tools/list`.
#[must_use]
pub fn mvp_tools() -> Vec<Tool> {
    vec![
        tool(
            "browser_status",
            "Return browser readiness, app version, MCP protocol version, engine info, platform, and supported capabilities.",
            object_schema(Vec::new(), &[]),
        ),
        tool(
            "browser_resize",
            "Resize the browser window to the specified logical width and height (minimum 320x480).",
            object_schema(
                vec![
                    (
                        "width",
                        int_prop(
                            "Target window width in logical pixels (minimum 320).",
                            u64::from(MIN_WINDOW_WIDTH),
                            Some(u64::from(MAX_WINDOW_WIDTH)),
                            None,
                        ),
                    ),
                    (
                        "height",
                        int_prop(
                            "Target window height in logical pixels (minimum 480).",
                            u64::from(MIN_WINDOW_HEIGHT),
                            Some(u64::from(MAX_WINDOW_HEIGHT)),
                            None,
                        ),
                    ),
                ],
                &["width", "height"],
            ),
        ),
        tool(
            "tabs_list",
            "List all open browser tabs with their tab_id, url, title, loading, and active state.",
            object_schema(Vec::new(), &[]),
        ),
        tool(
            "tabs_open",
            "Open a new browser tab and navigate to the given URL.",
            object_schema(
                vec![("url", non_empty_string_prop("Target URL to open (http or https by default)."))],
                &["url"],
            ),
        ),
        tool(
            "tabs_close",
            "Close an open browser tab by tab_id.",
            tab_id_only_schema("Opaque identifier of the tab to close."),
        ),
        tool(
            "page_navigate",
            "Navigate an existing tab to a new URL.",
            object_schema(
                vec![
                    ("tab_id", non_empty_string_prop("Opaque identifier of the target tab.")),
                    ("url", non_empty_string_prop("Destination URL (http or https by default).")),
                ],
                &["tab_id", "url"],
            ),
        ),
        tool(
            "page_snapshot",
            "Capture a bounded, accessibility-oriented snapshot of the page with opaque element IDs and document revision.",
            object_schema(
                vec![
                    ("tab_id", non_empty_string_prop("Opaque identifier of the target tab.")),
                    (
                        "include_non_interactive",
                        bool_prop("Include non-interactive elements in the snapshot.", false),
                    ),
                    (
                        "max_elements",
                        int_prop(
                            "Maximum number of elements to include in the snapshot.",
                            1,
                            Some(SnapshotLimits::MAX_ELEMENTS_CEILING as u64),
                            Some(SnapshotLimits::DEFAULT_MAX_ELEMENTS as u64),
                        ),
                    ),
                    (
                        "root_element_id",
                        non_empty_string_prop("Optional opaque element identifier to restrict traversal to its subtree (requires expected_revision)."),
                    ),
                    (
                        "expected_revision",
                        int_prop(
                            "Expected document revision when root_element_id is provided.",
                            0,
                            None,
                            None,
                        ),
                    ),
                    (
                        "viewport_only",
                        bool_prop("Include only elements intersecting the viewport bounding box.", false),
                    ),
                    (
                        "since_revision",
                        int_prop(
                            "Optional prior document revision to diff against; returns added/changed/removed elements when cached, or falls back to a full snapshot.",
                            1,
                            None,
                            None,
                        ),
                    ),
                ],
                &["tab_id"],
            ),
        ),
        tool(
            "page_read",
            "Extract main readable content, headings, links, code blocks, and HTML tables into compact, bounded Markdown.",
            object_schema(
                vec![
                    ("tab_id", non_empty_string_prop("Opaque identifier of the target tab.")),
                    (
                        "max_chars",
                        int_prop(
                            "Maximum character count of extracted Markdown (256..=100000, default 16000).",
                            MIN_READ_MAX_CHARS as u64,
                            Some(MAX_READ_MAX_CHARS as u64),
                            Some(DEFAULT_READ_MAX_CHARS as u64),
                        ),
                    ),
                    (
                        "include_links",
                        bool_prop("Include link URLs as Markdown links.", true),
                    ),
                    (
                        "root_element_id",
                        non_empty_string_prop("Optional opaque element identifier to scope extraction to (requires expected_revision)."),
                    ),
                    (
                        "expected_revision",
                        int_prop(
                            "Expected document revision when root_element_id is provided.",
                            0,
                            None,
                            None,
                        ),
                    ),
                ],
                &["tab_id"],
            ),
        ),
        tool(
            "page_click",
            "Click an element identified by element_id at expected_revision.",
            element_revision_schema(),
        ),
        tool(
            "page_hover",
            "Hover over an element identified by element_id at expected_revision to trigger hover menus or tooltips.",
            element_revision_schema(),
        ),
        tool(
            "page_drag",
            "Drag a source element onto a target element or by bounded pixel offsets (delta_x/delta_y) at expected_revision.",
            object_schema(
                vec![
                    ("tab_id", non_empty_string_prop("Opaque identifier of the target tab.")),
                    (
                        "source_element_id",
                        non_empty_string_prop("Opaque identifier of the source element to drag."),
                    ),
                    (
                        "target_element_id",
                        non_empty_string_prop("Optional opaque identifier of the target element to drop onto (mutually exclusive with delta_x/delta_y)."),
                    ),
                    (
                        "delta_x",
                        signed_int_prop(
                            "Optional horizontal drag offset in pixels (-4000..=4000, mutually exclusive with target_element_id).",
                            i64::from(-MAX_DRAG_DELTA),
                            i64::from(MAX_DRAG_DELTA),
                        ),
                    ),
                    (
                        "delta_y",
                        signed_int_prop(
                            "Optional vertical drag offset in pixels (-4000..=4000, mutually exclusive with target_element_id).",
                            i64::from(-MAX_DRAG_DELTA),
                            i64::from(MAX_DRAG_DELTA),
                        ),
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
                &["tab_id", "source_element_id", "expected_revision"],
            ),
        ),
        tool(
            "page_type",
            "Type text into an element identified by element_id at expected_revision.",
            object_schema(
                vec![
                    ("tab_id", non_empty_string_prop("Opaque identifier of the target tab.")),
                    (
                        "element_id",
                        non_empty_string_prop("Opaque element identifier from the latest snapshot."),
                    ),
                    ("text", string_prop("Text to type into the element.")),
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
                &["tab_id", "element_id", "text", "expected_revision"],
            ),
        ),
        tool(
            "page_press_key",
            "Press a key or modifier chord on the focused element or an optional element_id at expected_revision.",
            object_schema(
                vec![
                    ("tab_id", non_empty_string_prop("Opaque identifier of the target tab.")),
                    (
                        "key",
                        non_empty_string_prop("Allowlisted key name (e.g. Enter, Escape, Tab, Backspace, ArrowDown) or single printable ASCII character."),
                    ),
                    (
                        "modifiers",
                        enum_array_prop(
                            "Optional modifier keys held during the key press.",
                            &["Control", "Alt", "Shift", "Meta"],
                        ),
                    ),
                    (
                        "element_id",
                        non_empty_string_prop("Optional opaque element identifier to focus before pressing the key."),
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
                &["tab_id", "key", "expected_revision"],
            ),
        ),
        tool(
            "page_select_option",
            "Select an option in a <select> or [role=\"listbox\"] element by value, label, or index at expected_revision.",
            object_schema(
                vec![
                    ("tab_id", non_empty_string_prop("Opaque identifier of the target tab.")),
                    (
                        "element_id",
                        non_empty_string_prop("Opaque element identifier from the latest snapshot."),
                    ),
                    ("value", string_prop("Option value attribute to match (mutually exclusive with label and index).")),
                    ("label", string_prop("Option visible label/text to match (mutually exclusive with value and index).")),
                    (
                        "index",
                        int_prop(
                            "Zero-based option index to select (mutually exclusive with value and label).",
                            0,
                            None,
                            None,
                        ),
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
            ),
        ),
        tool(
            "page_scroll",
            "Scroll the page in a given direction by a bounded pixel amount.",
            object_schema(
                vec![
                    ("tab_id", non_empty_string_prop("Opaque identifier of the target tab.")),
                    (
                        "direction",
                        enum_prop("Scroll direction.", &["up", "down", "left", "right"], None),
                    ),
                    (
                        "amount",
                        int_prop(
                            "Bounded scroll distance in pixels.",
                            1,
                            Some(MAX_SCROLL_AMOUNT),
                            None,
                        ),
                    ),
                ],
                &["tab_id", "direction", "amount"],
            ),
        ),
        tool(
            "page_wait",
            "Wait for a bounded page condition (navigation_complete, dom_ready, element_visible, element_enabled, text_present, text_gone, url_matches, or network_idle).",
            object_schema(
                vec![
                    ("tab_id", non_empty_string_prop("Opaque identifier of the target tab.")),
                    (
                        "condition",
                        enum_prop(
                            "Condition to wait for.",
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
                    ),
                    (
                        "element_id",
                        non_empty_string_prop(
                            "Opaque element identifier, required when condition is element_visible or element_enabled.",
                        ),
                    ),
                    (
                        "text",
                        non_empty_string_prop(
                            "Target text, required when condition is text_present or text_gone.",
                        ),
                    ),
                    (
                        "pattern",
                        non_empty_string_prop(
                            "URL substring or prefix pattern, required when condition is url_matches.",
                        ),
                    ),
                    (
                        "idle_ms",
                        int_prop(
                            "Quiet period in milliseconds with zero in-flight fetch/XHR requests when condition is network_idle.",
                            u64::from(MIN_NETWORK_IDLE_MS),
                            Some(u64::from(MAX_NETWORK_IDLE_MS)),
                            Some(u64::from(DEFAULT_NETWORK_IDLE_MS)),
                        ),
                    ),
                    (
                        "timeout_ms",
                        int_prop(
                            "Maximum wait timeout in milliseconds.",
                            1,
                            Some(MAX_WAIT_TIMEOUT_MS),
                            Some(DEFAULT_WAIT_TIMEOUT_MS),
                        ),
                    ),
                ],
                &["tab_id", "condition"],
            ),
        ),
        tool(
            "page_screenshot",
            "Capture a bounded screenshot of the tab, a specific element, the full scrollable page, or an annotated Set-of-Mark view in png or jpeg format.",
            object_schema(
                vec![
                    ("tab_id", non_empty_string_prop("Opaque identifier of the target tab.")),
                    (
                        "format",
                        enum_prop("Image encoding format.", &["png", "jpeg"], Some("png")),
                    ),
                    (
                        "element_id",
                        non_empty_string_prop("Optional opaque element identifier to crop the screenshot to (mutually exclusive with full_page and annotate)."),
                    ),
                    (
                        "expected_revision",
                        int_prop("Document revision from the snapshot that produced element_id (required when element_id is set).", 1, None, None),
                    ),
                    (
                        "full_page",
                        bool_prop("Capture the full scrollable page, bounded by ScreenshotLimits (mutually exclusive with element_id and annotate).", false),
                    ),
                    (
                        "annotate",
                        bool_prop("Render Set-of-Mark element_id badges over visible interactive elements and return document_revision + annotation metadata (mutually exclusive with element_id and full_page).", false),
                    ),
                ],
                &["tab_id"],
            ),
        ),
        tool(
            "page_back",
            "Navigate back in the tab's history.",
            tab_id_only_schema("Opaque identifier of the target tab."),
        ),
        tool(
            "page_forward",
            "Navigate forward in the tab's history.",
            tab_id_only_schema("Opaque identifier of the target tab."),
        ),
        tool(
            "page_reload",
            "Reload the current page in the tab.",
            tab_id_only_schema("Opaque identifier of the target tab."),
        ),
        tool(
            "page_dialog_respond",
            "Accept or dismiss an active native JavaScript dialog (alert, confirm, prompt, or beforeunload) in a tab.",
            object_schema(
                vec![
                    ("tab_id", non_empty_string_prop("Opaque identifier of the target tab.")),
                    (
                        "action",
                        enum_prop(
                            "How to resolve the active dialog.",
                            &["accept", "dismiss"],
                            None,
                        ),
                    ),
                    (
                        "prompt_text",
                        string_prop("Optional text to submit when accepting a prompt dialog."),
                    ),
                ],
                &["tab_id", "action"],
            ),
        ),
        tool(
            "transcription_status",
            "Return transcription readiness, pinned whisper model status, and active session details.",
            object_schema(Vec::new(), &[]),
        ),
        tool(
            "transcription_start",
            "Start OS-level call audio capture and local whisper.cpp transcription.",
            object_schema(
                vec![
                    (
                        "source",
                        enum_prop(
                            "Audio source to capture.",
                            &["system", "microphone", "both"],
                            Some("both"),
                        ),
                    ),
                    (
                        "language",
                        non_empty_string_prop(
                            "Optional BCP-47 / ISO-639-1 language hint (for example, 'en').",
                        ),
                    ),
                    (
                        "tab_id",
                        non_empty_string_prop("Optional browser tab ID associated with the call."),
                    ),
                ],
                &[],
            ),
        ),
        tool(
            "transcription_read",
            "Read transcript segments for a session with optional time-range, keyword, and format filters.",
            object_schema(
                vec![
                    (
                        "session_id",
                        non_empty_string_prop(
                            "Transcription session identifier returned by transcription_start.",
                        ),
                    ),
                    (
                        "since_seq",
                        int_prop(
                            "Only return segments with seq strictly greater than since_seq.",
                            0,
                            None,
                            None,
                        ),
                    ),
                    (
                        "start_ms",
                        int_prop(
                            "Only return segments overlapping [start_ms, ..) (end_ms >= start_ms).",
                            0,
                            None,
                            None,
                        ),
                    ),
                    (
                        "end_ms",
                        int_prop(
                            "Only return segments overlapping (.., end_ms] (start_ms <= end_ms).",
                            0,
                            None,
                            None,
                        ),
                    ),
                    (
                        "query",
                        non_empty_string_prop(
                            "Optional case-insensitive substring filter on segment text.",
                        ),
                    ),
                    (
                        "format",
                        enum_prop(
                            "Output format.",
                            &["segments", "text"],
                            Some("segments"),
                        ),
                    ),
                    (
                        "limit",
                        int_prop(
                            "Maximum number of segments to return.",
                            1,
                            Some(MAX_READ_LIMIT as u64),
                            Some(DEFAULT_READ_LIMIT as u64),
                        ),
                    ),
                ],
                &["session_id"],
            ),
        ),
        tool(
            "transcription_stop",
            "Stop the active transcription session and flush remaining buffered audio.",
            object_schema(
                vec![(
                    "session_id",
                    non_empty_string_prop(
                        "Optional session identifier to verify before stopping.",
                    ),
                )],
                &[],
            ),
        ),
        tool(
            "transcription_delete",
            "Delete a stopped or past transcription session and all of its persisted segments.",
            object_schema(
                vec![(
                    "session_id",
                    non_empty_string_prop(
                        "Transcription session identifier to delete.",
                    ),
                )],
                &["session_id"],
            ),
        ),
        tool(
            "credential_list",
            "List stored credential metadata (never returns passwords or TOTP secrets).",
            object_schema(
                vec![(
                    "domain",
                    bounded_string_prop(
                        "Optional primary domain filter.",
                        Some(1),
                        MAX_DOMAIN_LEN,
                    ),
                )],
                &[],
            ),
        ),
        tool(
            "credential_save",
            "Save a new credential entry in the vault (secrets stored in OS keychain, never returned).",
            object_schema(
                vec![
                    (
                        "domain",
                        bounded_string_prop("Primary domain host name.", Some(1), MAX_DOMAIN_LEN),
                    ),
                    (
                        "allowed_domains",
                        json!({
                            "type": "array",
                            "maxItems": MAX_ALLOWED_DOMAINS,
                            "items": bounded_string_prop("Allowed domain alias.", Some(1), MAX_DOMAIN_LEN),
                            "description": "Optional extra domains where this credential may be filled.",
                        }),
                    ),
                    (
                        "username",
                        bounded_string_prop("Optional username or email.", None, MAX_USERNAME_LEN),
                    ),
                    (
                        "label",
                        bounded_string_prop("Optional human-readable label.", None, MAX_LABEL_LEN),
                    ),
                    (
                        "password",
                        bounded_string_prop(
                            "Password to store (mutually exclusive with generate_password).",
                            Some(1),
                            MAX_PASSWORD_LEN,
                        ),
                    ),
                    (
                        "generate_password",
                        bool_prop("Generate and store a random password.", false),
                    ),
                    (
                        "totp_secret",
                        bounded_string_prop(
                            "Optional base32 TOTP shared secret.",
                            Some(1),
                            MAX_TOTP_SECRET_LEN,
                        ),
                    ),
                ],
                &["domain"],
            ),
        ),
        tool(
            "credential_update",
            "Update mutable fields of an existing credential entry (domain and allowed_domains are immutable).",
            object_schema(
                vec![
                    (
                        "entry_id",
                        non_empty_string_prop("Opaque credential entry identifier."),
                    ),
                    (
                        "username",
                        bounded_string_prop("New username or empty string to clear.", None, MAX_USERNAME_LEN),
                    ),
                    (
                        "label",
                        bounded_string_prop("New label or empty string to clear.", None, MAX_LABEL_LEN),
                    ),
                    (
                        "password",
                        bounded_string_prop(
                            "New password (mutually exclusive with generate_password).",
                            Some(1),
                            MAX_PASSWORD_LEN,
                        ),
                    ),
                    (
                        "generate_password",
                        bool_prop("Replace password with a newly generated one.", false),
                    ),
                    (
                        "totp_secret",
                        bounded_string_prop(
                            "New base32 TOTP shared secret.",
                            Some(1),
                            MAX_TOTP_SECRET_LEN,
                        ),
                    ),
                ],
                &["entry_id"],
            ),
        ),
        tool(
            "credential_fill",
            "Resolve a credential field (username, password, or TOTP code) for the tab's HTTPS origin and type it into the target element without exposing the secret.",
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
                    (
                        "kind",
                        enum_prop(
                            "Which credential field to fill.",
                            &["username", "password", "otp"],
                            None,
                        ),
                    ),
                    (
                        "domain",
                        bounded_string_prop(
                            "Optional primary domain override (tab host must be in allowed_domains).",
                            Some(1),
                            MAX_DOMAIN_LEN,
                        ),
                    ),
                    (
                        "username",
                        bounded_string_prop(
                            "Optional username selector when multiple entries match.",
                            Some(1),
                            MAX_USERNAME_LEN,
                        ),
                    ),
                    (
                        "entry_id",
                        non_empty_string_prop("Optional entry_id selector when multiple entries match."),
                    ),
                ],
                &["tab_id", "element_id", "expected_revision", "kind"],
            ),
        ),
    ]
}

fn tool(name: &'static str, description: &'static str, schema: Map<String, Value>) -> Tool {
    Tool::new(name, description, Arc::new(schema))
}

fn tab_id_only_schema(tab_id_desc: &str) -> Map<String, Value> {
    object_schema(
        vec![("tab_id", non_empty_string_prop(tab_id_desc))],
        &["tab_id"],
    )
}

fn object_schema(properties: Vec<(&str, Value)>, required: &[&str]) -> Map<String, Value> {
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

fn string_prop(description: &str) -> Value {
    json!({
        "type": "string",
        "description": description,
    })
}

fn non_empty_string_prop(description: &str) -> Value {
    json!({
        "type": "string",
        "minLength": 1,
        "description": description,
    })
}

fn bounded_string_prop(description: &str, min_length: Option<usize>, max_length: usize) -> Value {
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

fn bool_prop(description: &str, default: bool) -> Value {
    json!({
        "type": "boolean",
        "default": default,
        "description": description,
    })
}

fn int_prop(description: &str, minimum: u64, maximum: Option<u64>, default: Option<u64>) -> Value {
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

fn signed_int_prop(description: &str, minimum: i64, maximum: i64) -> Value {
    json!({
        "type": "integer",
        "minimum": minimum,
        "maximum": maximum,
        "description": description,
    })
}

fn enum_prop(description: &str, variants: &[&str], default: Option<&str>) -> Value {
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

fn enum_array_prop(description: &str, variants: &[&str]) -> Value {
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

fn element_revision_schema() -> Map<String, Value> {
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
