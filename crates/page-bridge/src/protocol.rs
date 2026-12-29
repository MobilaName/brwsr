//! Versioned JSON protocol between the Rust host and the injected page bridge.

use std::fmt;

use browser_domain::DocumentRevision;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

/// Current wire protocol version for bridge messages.
pub const BRIDGE_PROTOCOL_VERSION: u32 = 1;

/// Maximum absolute pixel delta allowed for drag offsets (`-4000..=4000`).
pub const MAX_DRAG_DELTA: i32 = 4_000;

/// Maximum bounded wait timeout in milliseconds (`1..=30000`).
pub const MAX_WAIT_TIMEOUT_MS: u32 = 30_000;

/// Default quiet period in milliseconds for `network_idle`.
pub const DEFAULT_NETWORK_IDLE_MS: u32 = 500;

/// Minimum quiet period in milliseconds for `network_idle`.
pub const MIN_NETWORK_IDLE_MS: u32 = 100;

/// Maximum quiet period in milliseconds for `network_idle`.
pub const MAX_NETWORK_IDLE_MS: u32 = 5_000;

/// Maximum byte length for `text_present` / `text_gone` target text.
pub const MAX_WAIT_TEXT_LEN: usize = 1_024;

/// Maximum byte length for `url_matches` pattern.
pub const MAX_WAIT_URL_PATTERN_LEN: usize = 2_048;

/// Minimum character budget accepted by `page_read`.
pub const MIN_READ_MAX_CHARS: usize = 256;

/// Default character budget for `page_read`.
pub const DEFAULT_READ_MAX_CHARS: usize = 16_000;

/// Maximum character budget accepted by `page_read`.
pub const MAX_READ_MAX_CHARS: usize = 100_000;

/// Errors produced when encoding or decoding bridge protocol messages.
#[derive(Debug, Error)]
pub enum BridgeError {
    /// Failed to serialize a bridge message to JSON.
    #[error("failed to serialize bridge message: {0}")]
    Serialize(#[source] serde_json::Error),
    /// Failed to deserialize or validate a bridge message from JSON.
    #[error("invalid bridge message: {0}")]
    InvalidMessage(#[source] serde_json::Error),
}

fn deserialize_protocol_version<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<u32, D::Error> {
    let version = u32::deserialize(deserializer)?;
    if version != BRIDGE_PROTOCOL_VERSION {
        return Err(D::Error::custom(format!(
            "unsupported bridge protocol version {version}; expected {BRIDGE_PROTOCOL_VERSION}"
        )));
    }
    Ok(version)
}

/// Top-level versioned envelope for all host <-> page bridge messages.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BridgeMessage {
    /// Protocol version; must equal [`BRIDGE_PROTOCOL_VERSION`].
    #[serde(deserialize_with = "deserialize_protocol_version")]
    pub version: u32,
    /// Message payload (request, response, or event).
    pub payload: BridgePayload,
}

impl BridgeMessage {
    /// Wraps a [`BridgeRequest`] in a versioned [`BridgeMessage`].
    pub fn request(request: BridgeRequest) -> Self {
        Self {
            version: BRIDGE_PROTOCOL_VERSION,
            payload: BridgePayload::Request(request),
        }
    }

    /// Wraps a [`BridgeResponse`] in a versioned [`BridgeMessage`].
    pub fn response(response: BridgeResponse) -> Self {
        Self {
            version: BRIDGE_PROTOCOL_VERSION,
            payload: BridgePayload::Response(response),
        }
    }

    /// Wraps a [`BridgeEvent`] in a versioned [`BridgeMessage`].
    pub fn event(event: BridgeEvent) -> Self {
        Self {
            version: BRIDGE_PROTOCOL_VERSION,
            payload: BridgePayload::Event(event),
        }
    }

    /// Serializes this message to compact JSON.
    pub fn to_json(&self) -> Result<String, BridgeError> {
        serde_json::to_string(self).map_err(BridgeError::Serialize)
    }

    /// Deserializes and validates a bridge message from JSON.
    pub fn from_json(json: &str) -> Result<Self, BridgeError> {
        let mut msg: Self = serde_json::from_str(json).map_err(BridgeError::InvalidMessage)?;
        if let BridgePayload::Response(BridgeResponse {
            result: BridgeResult::Action(ref mut outcome),
            ..
        }) = msg.payload
        {
            if let Some(ref mut effect) = outcome.effect {
                effect.clamp_bounds();
            }
        }
        Ok(msg)
    }
}

/// Discriminated payload inside a [`BridgeMessage`].
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BridgePayload {
    /// Host-to-page command request.
    Request(BridgeRequest),
    /// Page-to-host command response.
    Response(BridgeResponse),
    /// Unsolicited page-to-host lifecycle or mutation event.
    Event(BridgeEvent),
}

/// A host-to-page command bound to a correlation ID and document revision.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BridgeRequest {
    /// Caller-assigned correlation ID echoed in [`BridgeResponse`].
    pub request_id: String,
    /// Expected document revision in the target tab.
    pub revision: DocumentRevision,
    /// Operation to perform in the page.
    pub op: BridgeOp,
}

/// Operations the host may request from the injected bridge.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum BridgeOp {
    /// Collect a bounded accessibility-oriented snapshot of the current document.
    Snapshot(SnapshotRequest),
    /// Click an element identified by its bridge-local ID.
    Click(ClickRequest),
    /// Hover over an element identified by its bridge-local ID.
    Hover(HoverRequest),
    /// Drag an element onto another element or by a bounded pixel offset.
    Drag(DragRequest),
    /// Type text into an element identified by its bridge-local ID.
    Type(TypeRequest),
    /// Press a key or modifier chord on the focused element or a specified element.
    PressKey(PressKeyRequest),
    /// Scroll the viewport or active scrollable container.
    Scroll(ScrollRequest),
    /// Select an option in a `<select>` or `[role="listbox"]` element.
    Select(SelectRequest),
    /// Attach one or more host-authorized files (by basename + MIME + base64 bytes) to an `<input type="file">`.
    UploadFile(UploadFileRequest),
    /// Wait until a page condition holds or times out.
    Wait(WaitRequest),
    /// Extract main readable content and tables as bounded Markdown.
    Read(ReadRequest),
    /// Look up viewport/full-page scroll dimensions and optional element bounding rect.
    ScreenshotMetrics(ScreenshotMetricsRequest),
}

/// Focus scoping mode for a `page_snapshot` request.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotFocus {
    /// Restrict traversal to the topmost open dialog/popup subtree.
    Popup,
}

/// Parameters controlling how the bridge collects a snapshot.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotRequest {
    /// Whether to include non-interactive elements (headings, text blocks, etc.).
    pub include_non_interactive: bool,
    /// Maximum number of elements to collect.
    pub max_elements: usize,
    /// Maximum character length for per-element text/name fields.
    pub max_text_len: usize,
    /// Maximum DOM depth to traverse.
    pub max_depth: usize,
    /// Optional bridge-local element identifier to restrict traversal to its subtree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_element_id: Option<String>,
    /// Whether to include only elements intersecting the viewport bounding box.
    #[serde(default)]
    pub viewport_only: bool,
    /// Optional focus mode (`"popup"` restricts traversal to the topmost open popup).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<SnapshotFocus>,
}

impl SnapshotRequest {
    /// Validates optional snapshot scoping parameters.
    pub fn validate(&self) -> Result<(), browser_domain::BrowserError> {
        if let Some(root_id) = &self.root_element_id {
            if root_id.trim().is_empty() {
                return Err(browser_domain::BrowserError::InvalidArgument {
                    message: "root_element_id must not be empty".to_owned(),
                });
            }
            if self.focus.is_some() {
                return Err(browser_domain::BrowserError::InvalidArgument {
                    message: "root_element_id and focus cannot be combined".to_owned(),
                });
            }
        }
        Ok(())
    }
}

/// One host-authorized file payload transferred across the page bridge.
///
/// Only the sanitized basename, inferred MIME type, and base64-encoded bytes are
/// sent to page JS — never raw or canonical filesystem paths.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BridgeUploadFile {
    /// Sanitized single-segment filename (no directory separators).
    pub name: String,
    /// Inferred MIME type (e.g. `"text/plain"`, `"image/png"`).
    pub mime_type: String,
    /// Base64-encoded file bytes; redacted in `Debug` output.
    pub content_base64: String,
}

impl fmt::Debug for BridgeUploadFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BridgeUploadFile")
            .field("name", &self.name)
            .field("mime_type", &self.mime_type)
            .field("content_base64", &"<redacted>")
            .finish()
    }
}

/// File upload interaction parameters for `<input type="file">` elements.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadFileRequest {
    /// Bridge-local element identifier from the current revision's snapshot.
    pub element_id: String,
    /// Bounded list (`1..=10`) of host-authorized file payloads to attach.
    pub files: Vec<BridgeUploadFile>,
}

impl UploadFileRequest {
    /// Validates element ID, file count bounds (`1..=10`), and single-segment filenames.
    pub fn validate(&self) -> Result<(), browser_domain::BrowserError> {
        if self.element_id.trim().is_empty() {
            return Err(browser_domain::BrowserError::InvalidArgument {
                message: "element_id must not be empty".to_owned(),
            });
        }
        if self.files.is_empty() || self.files.len() > browser_domain::MAX_UPLOAD_FILES {
            return Err(browser_domain::BrowserError::InvalidArgument {
                message: format!(
                    "upload requires between 1 and {} files",
                    browser_domain::MAX_UPLOAD_FILES
                ),
            });
        }
        for file in &self.files {
            if file.name.trim().is_empty()
                || file.name.contains('/')
                || file.name.contains('\\')
                || file.name.contains('\0')
                || file.name == "."
                || file.name == ".."
            {
                return Err(browser_domain::BrowserError::InvalidArgument {
                    message: "upload filename must be a non-empty single-segment basename"
                        .to_owned(),
                });
            }
            if file.mime_type.trim().is_empty() {
                return Err(browser_domain::BrowserError::InvalidArgument {
                    message: "upload mime_type must not be empty".to_owned(),
                });
            }
        }
        Ok(())
    }
}

/// Click interaction parameters.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClickRequest {
    /// Bridge-local element identifier from the current revision's snapshot.
    pub element_id: String,
}

/// Hover interaction parameters.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoverRequest {
    /// Bridge-local element identifier from the current revision's snapshot.
    pub element_id: String,
}

/// Drag-and-drop interaction parameters.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DragRequest {
    /// Bridge-local source element identifier from the current revision's snapshot.
    pub source_element_id: String,
    /// Optional bridge-local target element identifier to drop onto (mutually exclusive with `delta_x`/`delta_y`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_element_id: Option<String>,
    /// Optional horizontal pixel offset from the source element's center (`-4000..=4000`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_x: Option<i32>,
    /// Optional vertical pixel offset from the source element's center (`-4000..=4000`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_y: Option<i32>,
}

impl DragRequest {
    /// Validates that either `target_element_id` or bounded `delta_x`/`delta_y` is provided.
    pub fn validate(&self) -> Result<(), browser_domain::BrowserError> {
        let has_target = self.target_element_id.is_some();
        let has_delta = self.delta_x.is_some() || self.delta_y.is_some();
        if has_target == has_delta {
            return Err(browser_domain::BrowserError::InvalidArgument {
                message: "drag requires either target_element_id or delta_x/delta_y".to_owned(),
            });
        }
        for (name, val) in [("delta_x", self.delta_x), ("delta_y", self.delta_y)] {
            if let Some(delta) = val {
                if !(-MAX_DRAG_DELTA..=MAX_DRAG_DELTA).contains(&delta) {
                    return Err(browser_domain::BrowserError::InvalidArgument {
                        message: format!(
                            "{name} must be between -{MAX_DRAG_DELTA} and {MAX_DRAG_DELTA}"
                        ),
                    });
                }
            }
        }
        Ok(())
    }
}

/// Text input interaction parameters.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeRequest {
    /// Bridge-local element identifier from the current revision's snapshot.
    pub element_id: String,
    /// Text to enter; redacted in `Debug` output to avoid logging secrets.
    pub text: String,
    /// Whether to clear existing value before typing.
    pub clear_first: bool,
}

impl fmt::Debug for TypeRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypeRequest")
            .field("element_id", &self.element_id)
            .field("text", &"<redacted>")
            .field("clear_first", &self.clear_first)
            .finish()
    }
}

/// Keyboard modifier keys supported by [`BridgeOp::PressKey`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum KeyModifier {
    /// Control key (`ctrlKey`).
    Control,
    /// Alt / Option key (`altKey`).
    Alt,
    /// Shift key (`shiftKey`).
    Shift,
    /// Meta / Command / Windows key (`metaKey`).
    Meta,
}

/// Keyboard press interaction parameters.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PressKeyRequest {
    /// Key identifier (for example `"Enter"`, `"Escape"`, `"Tab"`, `"a"`); redacted in `Debug` output.
    pub key: String,
    /// Optional modifier keys held during the key press.
    #[serde(default)]
    pub modifiers: Vec<KeyModifier>,
    /// Optional bridge-local element identifier to focus before dispatching key events.
    #[serde(default)]
    pub element_id: Option<String>,
}

impl fmt::Debug for PressKeyRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PressKeyRequest")
            .field("key", &"<redacted>")
            .field("modifiers", &self.modifiers)
            .field("element_id", &self.element_id)
            .finish()
    }
}

/// Scroll direction on the page.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollDirection {
    /// Scroll upward.
    Up,
    /// Scroll downward.
    Down,
    /// Scroll left.
    Left,
    /// Scroll right.
    Right,
}

/// Scroll interaction parameters.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScrollRequest {
    /// Scroll direction.
    pub direction: ScrollDirection,
    /// Bounded pixel distance to scroll.
    pub amount: u32,
}

/// Option selection parameters for `<select>` and `[role="listbox"]` elements.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectRequest {
    /// Bridge-local element identifier from the current revision's snapshot.
    pub element_id: String,
    /// Option `value` attribute to match; redacted in `Debug` output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Option visible text / label to match; redacted in `Debug` output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Zero-based option index to select.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
}

impl fmt::Debug for SelectRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SelectRequest")
            .field("element_id", &self.element_id)
            .field("value", &self.value.as_ref().map(|_| "<redacted>"))
            .field("label", &self.label.as_ref().map(|_| "<redacted>"))
            .field("index", &self.index)
            .finish()
    }
}

impl SelectRequest {
    /// Validates that exactly one of `value`, `label`, or `index` is provided.
    pub fn validate(&self) -> Result<(), browser_domain::BrowserError> {
        let count = usize::from(self.value.is_some())
            + usize::from(self.label.is_some())
            + usize::from(self.index.is_some());
        if count != 1 {
            return Err(browser_domain::BrowserError::InvalidArgument {
                message: "select requires exactly one of value, label, or index".to_owned(),
            });
        }
        Ok(())
    }
}

fn default_network_idle_ms() -> u32 {
    DEFAULT_NETWORK_IDLE_MS
}

/// Conditions supported by [`BridgeOp::Wait`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "condition", rename_all = "snake_case", deny_unknown_fields)]
pub enum BridgeWaitCondition {
    /// Wait for the document to reach ready state.
    DomReady,
    /// Wait for an in-flight navigation to complete.
    NavigationComplete,
    /// Wait until a specific bridge-local element is visible.
    ElementVisible {
        /// Bridge-local element identifier.
        element_id: String,
    },
    /// Wait until a specific bridge-local element is enabled.
    ElementEnabled {
        /// Bridge-local element identifier.
        element_id: String,
    },
    /// Wait until `text` appears in the page's visible text.
    TextPresent {
        /// Non-empty target text to look for (never logged).
        text: String,
    },
    /// Wait until `text` is no longer present in the page's visible text.
    TextGone {
        /// Non-empty target text to wait to disappear (never logged).
        text: String,
    },
    /// Wait until the document URL contains or starts with `pattern`.
    UrlMatches {
        /// Non-empty URL substring/prefix pattern (never logged).
        pattern: String,
    },
    /// Wait until zero `fetch`/`XMLHttpRequest` requests are in flight for `idle_ms`.
    NetworkIdle {
        /// Quiet period in milliseconds (`100..=5000`, default `500`).
        #[serde(default = "default_network_idle_ms")]
        idle_ms: u32,
    },
}

impl fmt::Debug for BridgeWaitCondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DomReady => f.write_str("DomReady"),
            Self::NavigationComplete => f.write_str("NavigationComplete"),
            Self::ElementVisible { element_id } => f
                .debug_struct("ElementVisible")
                .field("element_id", element_id)
                .finish(),
            Self::ElementEnabled { element_id } => f
                .debug_struct("ElementEnabled")
                .field("element_id", element_id)
                .finish(),
            Self::TextPresent { .. } => f
                .debug_struct("TextPresent")
                .field("text", &"<redacted>")
                .finish(),
            Self::TextGone { .. } => f
                .debug_struct("TextGone")
                .field("text", &"<redacted>")
                .finish(),
            Self::UrlMatches { .. } => f
                .debug_struct("UrlMatches")
                .field("pattern", &"<redacted>")
                .finish(),
            Self::NetworkIdle { idle_ms } => f
                .debug_struct("NetworkIdle")
                .field("idle_ms", idle_ms)
                .finish(),
        }
    }
}

/// Wait operation parameters.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitRequest {
    /// Condition to wait for.
    pub condition: BridgeWaitCondition,
    /// Maximum wait duration in milliseconds.
    pub timeout_ms: u32,
}

fn validate_non_empty_bounded_str(
    name: &str,
    value: &str,
    max_len: usize,
) -> Result<(), browser_domain::BrowserError> {
    if value.trim().is_empty() {
        return Err(browser_domain::BrowserError::InvalidArgument {
            message: format!("{name} must not be empty"),
        });
    }
    if value.len() > max_len {
        return Err(browser_domain::BrowserError::ResourceLimit {
            limit: format!("{name} length {} exceeds max {max_len}", value.len()),
        });
    }
    Ok(())
}

fn validate_bounded_u32_range(
    name: &str,
    value: u32,
    min: u32,
    max: u32,
) -> Result<(), browser_domain::BrowserError> {
    if value < min {
        return Err(browser_domain::BrowserError::InvalidArgument {
            message: format!("{name} must be at least {min}, got {value}"),
        });
    }
    if value > max {
        return Err(browser_domain::BrowserError::ResourceLimit {
            limit: format!("{name} must be at most {max}, got {value}"),
        });
    }
    Ok(())
}

impl WaitRequest {
    /// Validates wait timeout and condition-specific bounds.
    pub fn validate(&self) -> Result<(), browser_domain::BrowserError> {
        validate_bounded_u32_range("wait timeout_ms", self.timeout_ms, 1, MAX_WAIT_TIMEOUT_MS)?;
        match &self.condition {
            BridgeWaitCondition::DomReady | BridgeWaitCondition::NavigationComplete => Ok(()),
            BridgeWaitCondition::ElementVisible { element_id }
            | BridgeWaitCondition::ElementEnabled { element_id } => {
                if element_id.trim().is_empty() {
                    return Err(browser_domain::BrowserError::InvalidArgument {
                        message: "element_id must not be empty".to_owned(),
                    });
                }
                Ok(())
            }
            BridgeWaitCondition::TextPresent { text } | BridgeWaitCondition::TextGone { text } => {
                validate_non_empty_bounded_str("text", text, MAX_WAIT_TEXT_LEN)
            }
            BridgeWaitCondition::UrlMatches { pattern } => {
                validate_non_empty_bounded_str("pattern", pattern, MAX_WAIT_URL_PATTERN_LEN)
            }
            BridgeWaitCondition::NetworkIdle { idle_ms } => validate_bounded_u32_range(
                "idle_ms",
                *idle_ms,
                MIN_NETWORK_IDLE_MS,
                MAX_NETWORK_IDLE_MS,
            ),
        }
    }
}

/// A page-to-host response correlated to a [`BridgeRequest`].
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BridgeResponse {
    /// Correlation ID copied from the matching [`BridgeRequest`].
    pub request_id: String,
    /// Document revision observed in the page when producing this response.
    pub revision: DocumentRevision,
    /// Structured outcome of the requested operation.
    pub result: BridgeResult,
}

/// Outcome payload of a [`BridgeResponse`].
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum BridgeResult {
    /// Snapshot data collected from the DOM.
    Snapshot(RawSnapshot),
    /// Readable Markdown content extracted from the DOM.
    Read(RawReadResult),
    /// Viewport, scroll, and optional element rect metrics for screenshots.
    ScreenshotMetrics(ScreenshotMetrics),
    /// Result of an interaction or wait operation.
    Action(ActionOutcome),
    /// Structured bridge-level failure.
    Error(BridgeProtocolError),
}

/// Parameters for [`BridgeOp::ScreenshotMetrics`].
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenshotMetricsRequest {
    /// Optional bridge-local element identifier to look up its viewport bounding rect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    /// Optional bridge-local element identifiers to look up viewport bounding rects for Set-of-Mark annotation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotate_element_ids: Vec<String>,
}

/// Viewport bounding rectangle in CSS pixels.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElementRect {
    /// Left edge relative to the viewport in CSS pixels.
    pub x: f64,
    /// Top edge relative to the viewport in CSS pixels.
    pub y: f64,
    /// Width in CSS pixels.
    pub width: f64,
    /// Height in CSS pixels.
    pub height: f64,
}

/// Bounding rectangle for a single element in a Set-of-Mark annotation pass.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnotatedElementRect {
    /// Bridge-local element identifier.
    pub element_id: String,
    /// Element bounding rectangle in viewport CSS pixels.
    pub rect: ElementRect,
}

/// Viewport and full-page scroll dimensions plus optional element bounding rect.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenshotMetrics {
    /// Viewport width in CSS pixels.
    pub viewport_width: f64,
    /// Viewport height in CSS pixels.
    pub viewport_height: f64,
    /// Full document scroll width in CSS pixels.
    pub scroll_width: f64,
    /// Full document scroll height in CSS pixels.
    pub scroll_height: f64,
    /// Current horizontal scroll offset in CSS pixels.
    pub scroll_x: f64,
    /// Current vertical scroll offset in CSS pixels.
    pub scroll_y: f64,
    /// Device pixel ratio (`window.devicePixelRatio || 1`).
    pub device_pixel_ratio: f64,
    /// Element bounding rectangle in viewport CSS pixels, if `element_id` was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_rect: Option<ElementRect>,
    /// Bounding rectangles for visible elements requested via `annotate_element_ids`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotate_rects: Vec<AnnotatedElementRect>,
}

/// Parameters controlling how the bridge extracts readable Markdown content.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadRequest {
    /// Maximum character count of extracted Markdown (`256..=100_000`).
    pub max_chars: usize,
    /// Whether to include link URLs (`[text](url)` vs `text`).
    pub include_links: bool,
    /// Optional bridge-local element identifier to scope extraction to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_element_id: Option<String>,
}

impl ReadRequest {
    /// Validates `max_chars` and optional `root_element_id`.
    pub fn validate(&self) -> Result<(), browser_domain::BrowserError> {
        if self.max_chars < MIN_READ_MAX_CHARS {
            return Err(browser_domain::BrowserError::InvalidArgument {
                message: format!(
                    "max_chars must be at least {MIN_READ_MAX_CHARS}, got {}",
                    self.max_chars
                ),
            });
        }
        if self.max_chars > MAX_READ_MAX_CHARS {
            return Err(browser_domain::BrowserError::ResourceLimit {
                limit: format!(
                    "max_chars must be at most {MAX_READ_MAX_CHARS}, got {}",
                    self.max_chars
                ),
            });
        }
        if let Some(root_id) = &self.root_element_id {
            if root_id.trim().is_empty() {
                return Err(browser_domain::BrowserError::InvalidArgument {
                    message: "root_element_id must not be empty".to_owned(),
                });
            }
        }
        Ok(())
    }
}

/// Unbounded/raw readable Markdown output emitted by the injected JS bridge.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawReadResult {
    /// Current document URL reported by the page.
    pub url: String,
    /// Current document title reported by the page.
    pub title: String,
    /// Extracted Markdown content; redacted in `Debug` output to avoid logging page text.
    pub markdown: String,
    /// Whether the bridge truncated output due to `max_chars`.
    pub truncated: bool,
    /// Character count of `markdown` (Unicode scalar values).
    pub char_count: usize,
    /// Non-fatal bridge warnings (e.g. shadow DOM skipped, empty content).
    pub warnings: Vec<String>,
}

impl fmt::Debug for RawReadResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawReadResult")
            .field("url", &self.url)
            .field("title", &self.title)
            .field("markdown", &"<redacted>")
            .field("truncated", &self.truncated)
            .field("char_count", &self.char_count)
            .field("warnings", &self.warnings)
            .finish()
    }
}

/// Unfiltered snapshot output emitted by the injected JS bridge.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawSnapshot {
    /// Current document URL reported by the page.
    pub url: String,
    /// Current document title reported by the page.
    pub title: String,
    /// Discovered elements in traversal order.
    pub elements: Vec<RawBridgeElement>,
    /// Whether the bridge stopped early due to configured bounds.
    pub truncated: bool,
    /// Non-fatal bridge warnings (e.g. shadow DOM skipped).
    pub warnings: Vec<String>,
}

/// Single element entry emitted by the injected JS bridge before Rust masking/limits.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawBridgeElement {
    /// Bridge-local element identifier (mapped to an opaque `ElementId` by Rust).
    pub bridge_id: String,
    /// Accessibility or inferred role.
    pub role: String,
    /// Accessible name, if present.
    pub name: Option<String>,
    /// Visible text content, if present.
    pub text: Option<String>,
    /// Whether the element appears visible.
    pub visible: bool,
    /// Whether the element is enabled.
    pub enabled: bool,
    /// Checkbox/radio checked state, when applicable.
    pub checked: Option<bool>,
    /// Option selected state, when applicable.
    pub selected: Option<bool>,
    /// Whether the bridge flagged the element as sensitive (password/payment/etc.).
    pub sensitive: bool,
    /// HTML `type` attribute or input kind for Rust-side sensitivity re-validation.
    pub input_type: Option<String>,
    /// Current input value, if non-sensitive; redacted in `Debug` output.
    pub value: Option<String>,
    /// Optional bridge-local frame identifier when the element belongs to an iframe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_id: Option<String>,
}

impl fmt::Debug for RawBridgeElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawBridgeElement")
            .field("bridge_id", &self.bridge_id)
            .field("role", &self.role)
            .field("name", &self.name)
            .field("text", &self.text)
            .field("visible", &self.visible)
            .field("enabled", &self.enabled)
            .field("checked", &self.checked)
            .field("selected", &self.selected)
            .field("sensitive", &self.sensitive)
            .field("input_type", &self.input_type)
            .field("value", &self.value.as_ref().map(|_| "<redacted>"))
            .field("frame_id", &self.frame_id)
            .finish()
    }
}

/// Maximum number of ARIA changes included in an [`ActionEffect`].
pub const MAX_EFFECT_ARIA_CHANGES: usize = 16;

/// Maximum number of newly opened popups included in an [`ActionEffect`].
pub const MAX_EFFECT_NEW_POPUPS: usize = 8;

/// Maximum byte/char length for string fields inside [`ActionEffect`].
pub const MAX_EFFECT_TEXT_LEN: usize = 256;

fn truncate_chars(s: &mut String, max_chars: usize) {
    if let Some((idx, _)) = s.char_indices().nth(max_chars) {
        s.truncate(idx);
    }
}

/// Single ARIA attribute change observed during an interaction.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AriaChange {
    /// Element role or accessible label, if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// ARIA attribute name (e.g. `aria-selected`, `aria-expanded`).
    pub attribute: String,
    /// Attribute value before the action, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// Attribute value after the action, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// Bounded post-action effect summary reported by the page bridge.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionEffect {
    /// Whether the target element's state (selected, checked, expanded, value, or attachment) changed.
    pub target_state_changed: bool,
    /// Bounded list of ARIA state attribute changes observed during the action.
    #[serde(default)]
    pub aria_changes: Vec<AriaChange>,
    /// Target element value after the action; always `None` for sensitive/password fields.
    #[serde(default)]
    pub value_after: Option<String>,
    /// Whether `document.activeElement` changed.
    pub focus_changed: bool,
    /// Bounded list of newly visible popup/dialog/listbox labels or roles.
    #[serde(default)]
    pub new_popups: Vec<String>,
}

impl ActionEffect {
    /// Enforces protocol size bounds on untrusted bridge effect payloads.
    pub fn clamp_bounds(&mut self) {
        self.aria_changes.truncate(MAX_EFFECT_ARIA_CHANGES);
        for change in &mut self.aria_changes {
            if let Some(ref mut target) = change.target {
                truncate_chars(target, MAX_EFFECT_TEXT_LEN);
            }
            truncate_chars(&mut change.attribute, MAX_EFFECT_TEXT_LEN);
            if let Some(ref mut before) = change.before {
                truncate_chars(before, MAX_EFFECT_TEXT_LEN);
            }
            if let Some(ref mut after) = change.after {
                truncate_chars(after, MAX_EFFECT_TEXT_LEN);
            }
        }
        if let Some(ref mut val) = self.value_after {
            truncate_chars(val, MAX_EFFECT_TEXT_LEN);
        }
        self.new_popups.truncate(MAX_EFFECT_NEW_POPUPS);
        for popup in &mut self.new_popups {
            truncate_chars(popup, MAX_EFFECT_TEXT_LEN);
        }
    }
}

impl fmt::Debug for ActionEffect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActionEffect")
            .field("target_state_changed", &self.target_state_changed)
            .field("aria_changes", &self.aria_changes)
            .field(
                "value_after",
                &self.value_after.as_ref().map(|_| "<redacted>"),
            )
            .field("focus_changed", &self.focus_changed)
            .field("new_popups", &self.new_popups)
            .finish()
    }
}

/// Outcome flags for interaction and wait operations.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionOutcome {
    /// Whether the requested interaction was executed.
    pub performed: bool,
    /// Whether a navigation was triggered or observed.
    pub navigation_observed: bool,
    /// Whether a material DOM mutation was observed.
    pub dom_changed: bool,
    /// Bounded summary of observed post-action effects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<ActionEffect>,
}

/// Structured error returned by the injected bridge.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BridgeProtocolError {
    /// Machine-readable bridge error code.
    pub code: BridgeErrorCode,
    /// Human-readable error summary (must not contain secrets or stack traces).
    pub message: String,
}

/// Machine-readable error codes emitted by the page bridge.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BridgeErrorCode {
    /// Malformed or invalid request payload.
    InvalidRequest,
    /// Target bridge-local element ID was not found in the registry.
    ElementNotFound,
    /// Document revision in the request does not match the page's revision.
    StaleRevision,
    /// Element exists but is hidden, disabled, or detached.
    ElementNotInteractable,
    /// Wait condition did not become true within `timeout_ms`.
    Timeout,
    /// Requested operation is not supported in this context.
    Unsupported,
    /// Unexpected internal bridge failure.
    Internal,
}

/// Unsolicited lifecycle or DOM event emitted by the page bridge.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BridgeEvent {
    /// Document revision associated with this event.
    pub revision: DocumentRevision,
    /// Event payload.
    pub event: BridgeEventKind,
}

/// Kinds of unsolicited events emitted by the page bridge.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub enum BridgeEventKind {
    /// Bridge script initialized in the document.
    BridgeReady {
        /// Current document URL.
        url: String,
    },
    /// Document finished initial DOM parsing.
    DomReady {
        /// Current document URL.
        url: String,
        /// Current document title.
        title: String,
    },
    /// Document and subresources finished loading (`window.load` / `readyState === 'complete'`).
    LoadComplete {
        /// Current document URL.
        url: String,
        /// Current document title.
        title: String,
    },
    /// A navigation away from the current document started.
    NavigationStarted {
        /// Target URL if known.
        url: String,
    },
    /// The DOM mutated after the last snapshot.
    DomMutated {
        /// Whether the mutation is likely to invalidate element handles.
        significant: bool,
    },
}
