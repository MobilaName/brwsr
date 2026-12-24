//! MCP tool call argument validation and dispatch to `browser-core`.
//!
//! Handlers never touch native WebView APIs or `browser-engine-wry`; all
//! browser operations route through [`BrowserHandle`] and map [`BrowserError`]
//! to the 12 stable `MCP_SPEC.md` §5 error codes.

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use browser_core::BrowserHandle;
use browser_domain::{
    BrowserError, DocumentRevision, ElementId, ScreenshotLimits, SnapshotLimits, TabId, UrlPolicy,
};
use browser_engine::{
    validate_window_size, NavigationOutcome, ScreenshotFormat, ScreenshotOptions,
};
use credentials::CredentialService;
use page_bridge::{
    ActionOutcome, BridgeWaitCondition, DragRequest, KeyModifier, PressKeyRequest, ScrollDirection,
    ScrollRequest, SelectRequest, SnapshotRequest, TypeRequest, WaitRequest,
};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, JsonObject,
    ProtocolVersion,
};
use rmcp::ErrorData as McpError;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use transcription::{
    AudioSource, TranscriptFormat, TranscriptionHandle, TranscriptionReadQuery, MAX_READ_LIMIT,
};

use crate::registry::{DEFAULT_WAIT_TIMEOUT_MS, MAX_SCROLL_AMOUNT, MAX_WAIT_TIMEOUT_MS};

const DEFAULT_SNAPSHOT_MAX_DEPTH: usize = 32;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyArgs {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserResizeArgs {
    width: u64,
    height: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TabsOpenArgs {
    url: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageNavigateArgs {
    tab_id: String,
    url: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageSnapshotArgs {
    tab_id: String,
    #[serde(default)]
    include_non_interactive: bool,
    max_elements: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ElementRevisionArgs {
    tab_id: String,
    element_id: String,
    expected_revision: DocumentRevision,
}

#[derive(Clone, Copy)]
enum ElementActionKind {
    Click,
    Hover,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageTypeArgs {
    tab_id: String,
    element_id: String,
    text: String,
    expected_revision: DocumentRevision,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PagePressKeyArgs {
    tab_id: String,
    key: String,
    #[serde(default)]
    modifiers: Vec<String>,
    element_id: Option<String>,
    expected_revision: DocumentRevision,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageSelectOptionArgs {
    tab_id: String,
    element_id: String,
    value: Option<String>,
    label: Option<String>,
    index: Option<usize>,
    expected_revision: DocumentRevision,
}

impl std::fmt::Debug for PageSelectOptionArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageSelectOptionArgs")
            .field("tab_id", &self.tab_id)
            .field("element_id", &self.element_id)
            .field("value", &self.value.as_ref().map(|_| "<redacted>"))
            .field("label", &self.label.as_ref().map(|_| "<redacted>"))
            .field("index", &self.index)
            .field("expected_revision", &self.expected_revision)
            .finish()
    }
}

impl std::fmt::Debug for PagePressKeyArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PagePressKeyArgs")
            .field("tab_id", &self.tab_id)
            .field("key", &"<redacted>")
            .field("modifiers", &self.modifiers)
            .field("element_id", &self.element_id)
            .field("expected_revision", &self.expected_revision)
            .finish()
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageDragArgs {
    tab_id: String,
    source_element_id: String,
    target_element_id: Option<String>,
    delta_x: Option<i32>,
    delta_y: Option<i32>,
    expected_revision: DocumentRevision,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageScrollArgs {
    tab_id: String,
    direction: String,
    amount: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageWaitArgs {
    tab_id: String,
    condition: String,
    element_id: Option<String>,
    timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageScreenshotArgs {
    tab_id: String,
    format: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TranscriptionStartArgs {
    source: Option<String>,
    language: Option<String>,
    tab_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TranscriptionReadArgs {
    session_id: String,
    since_seq: Option<u64>,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    query: Option<String>,
    format: Option<String>,
    limit: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TranscriptionStopArgs {
    session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TranscriptionDeleteArgs {
    session_id: String,
}

/// Converts a [`BrowserError`] into a structured MCP tool error result.
pub(crate) fn error_result(err: BrowserError) -> CallToolResult {
    CallToolResult::structured_error(json!({
        "code": err.error_code(),
        "message": err.to_string(),
    }))
}

pub(crate) fn parse_args<T: DeserializeOwned>(
    arguments: Option<JsonObject>,
) -> Result<T, BrowserError> {
    let value = Value::Object(arguments.unwrap_or_default());
    serde_json::from_value(value).map_err(|err| BrowserError::InvalidArgument {
        message: format!("invalid tool arguments: {err}"),
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TabIdArgs {
    tab_id: String,
}

pub(crate) fn require_handle(
    handle: Option<&BrowserHandle>,
) -> Result<&BrowserHandle, BrowserError> {
    handle.ok_or_else(|| BrowserError::EngineError {
        detail: "browser engine is not attached".to_owned(),
    })
}

fn require_transcription(
    handle: Option<&TranscriptionHandle>,
) -> Result<&TranscriptionHandle, BrowserError> {
    handle.ok_or_else(|| BrowserError::EngineError {
        detail: "transcription service is not attached".to_owned(),
    })
}

fn serialize_structured<T: Serialize>(
    value: &T,
    label: &str,
) -> Result<CallToolResult, BrowserError> {
    let json = serde_json::to_value(value).map_err(|err| BrowserError::EngineError {
        detail: format!("failed to serialize {label}: {err}"),
    })?;
    Ok(CallToolResult::structured(json))
}

fn require_non_empty<'a>(name: &str, value: &'a str) -> Result<&'a str, BrowserError> {
    if value.trim().is_empty() {
        return Err(BrowserError::InvalidArgument {
            message: format!("{name} must not be empty"),
        });
    }
    Ok(value)
}

pub(crate) fn optional_non_empty<'a>(
    name: &str,
    value: Option<&'a str>,
) -> Result<Option<&'a str>, BrowserError> {
    value.map(|v| require_non_empty(name, v)).transpose()
}

fn navigation_result(tab_id: TabId, outcome: NavigationOutcome) -> CallToolResult {
    CallToolResult::structured(json!({
        "tab_id": tab_id,
        "url": outcome.url,
        "title": outcome.title,
        "document_revision": outcome.revision,
        "navigated": outcome.navigated,
    }))
}

/// Dispatches an MCP `tools/call` request to the corresponding core handler.
pub(crate) async fn dispatch_call_tool(
    handle: Option<&BrowserHandle>,
    transcription: Option<&TranscriptionHandle>,
    credentials: Option<&CredentialService>,
    url_policy: UrlPolicy,
    request: CallToolRequestParams,
) -> Result<CallToolResponse, McpError> {
    let name = request.name.as_ref();
    let result = if name.starts_with("transcription_") {
        dispatch_transcription_tool(name, transcription, request.arguments).await?
    } else if name.starts_with("credential_") {
        dispatch_credential_tool(name, handle, credentials, request.arguments).await?
    } else if name.starts_with("page_") {
        dispatch_page_tool(name, handle, url_policy, request.arguments).await?
    } else {
        dispatch_browser_and_tab_tool(name, handle, url_policy, request.arguments).await?
    };

    Ok(CallToolResponse::Complete(match result {
        Ok(res) => res,
        Err(err) => error_result(err),
    }))
}

async fn dispatch_browser_and_tab_tool(
    name: &str,
    handle: Option<&BrowserHandle>,
    url_policy: UrlPolicy,
    arguments: Option<JsonObject>,
) -> Result<Result<CallToolResult, BrowserError>, McpError> {
    Ok(match name {
        "browser_status" => handle_browser_status(handle, arguments).await,
        "browser_resize" => handle_browser_resize(handle, arguments).await,
        "tabs_list" => handle_tabs_list(handle, arguments).await,
        "tabs_open" => handle_tabs_open(handle, url_policy, arguments).await,
        "tabs_close" => handle_tabs_close(handle, arguments).await,
        _ => {
            return Err(McpError::invalid_params(
                format!("unknown tool: {name}"),
                None,
            ));
        }
    })
}

async fn dispatch_page_tool(
    name: &str,
    handle: Option<&BrowserHandle>,
    url_policy: UrlPolicy,
    arguments: Option<JsonObject>,
) -> Result<Result<CallToolResult, BrowserError>, McpError> {
    Ok(match name {
        "page_navigate" => handle_page_navigate(handle, url_policy, arguments).await,
        "page_snapshot" => handle_page_snapshot(handle, arguments).await,
        "page_click" => handle_element_action(handle, arguments, ElementActionKind::Click).await,
        "page_hover" => handle_element_action(handle, arguments, ElementActionKind::Hover).await,
        "page_drag" => handle_page_drag(handle, arguments).await,
        "page_type" => handle_page_type(handle, arguments).await,
        "page_press_key" => handle_page_press_key(handle, arguments).await,
        "page_select_option" => handle_page_select_option(handle, arguments).await,
        "page_scroll" => handle_page_scroll(handle, arguments).await,
        "page_wait" => handle_page_wait(handle, arguments).await,
        "page_screenshot" => handle_page_screenshot(handle, arguments).await,
        "page_back" => handle_tab_navigation(handle, arguments, NavOp::Back).await,
        "page_forward" => handle_tab_navigation(handle, arguments, NavOp::Forward).await,
        "page_reload" => handle_tab_navigation(handle, arguments, NavOp::Reload).await,
        _ => {
            return Err(McpError::invalid_params(
                format!("unknown tool: {name}"),
                None,
            ));
        }
    })
}

async fn dispatch_transcription_tool(
    name: &str,
    transcription: Option<&TranscriptionHandle>,
    arguments: Option<JsonObject>,
) -> Result<Result<CallToolResult, BrowserError>, McpError> {
    Ok(match name {
        "transcription_status" => handle_transcription_status(transcription, arguments).await,
        "transcription_start" => handle_transcription_start(transcription, arguments).await,
        "transcription_read" => handle_transcription_read(transcription, arguments).await,
        "transcription_stop" => handle_transcription_stop(transcription, arguments).await,
        "transcription_delete" => handle_transcription_delete(transcription, arguments).await,
        _ => {
            return Err(McpError::invalid_params(
                format!("unknown tool: {name}"),
                None,
            ));
        }
    })
}

async fn dispatch_credential_tool(
    name: &str,
    handle: Option<&BrowserHandle>,
    credentials: Option<&CredentialService>,
    arguments: Option<JsonObject>,
) -> Result<Result<CallToolResult, BrowserError>, McpError> {
    Ok(match name {
        "credential_list" => {
            crate::credential_handlers::handle_credential_list(credentials, arguments)
        }
        "credential_save" => {
            crate::credential_handlers::handle_credential_save(credentials, arguments)
        }
        "credential_update" => {
            crate::credential_handlers::handle_credential_update(credentials, arguments)
        }
        "credential_fill" => {
            crate::credential_handlers::handle_credential_fill(handle, credentials, arguments).await
        }
        _ => {
            return Err(McpError::invalid_params(
                format!("unknown tool: {name}"),
                None,
            ));
        }
    })
}

async fn handle_browser_status(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let _: EmptyArgs = parse_args(arguments)?;
    let handle = require_handle(handle)?;
    let info = handle.engine_info().await?;
    let capabilities = handle.capabilities().await?;

    Ok(CallToolResult::structured(json!({
        "app_version": env!("CARGO_PKG_VERSION"),
        "mcp_protocol_version": ProtocolVersion::LATEST.as_str(),
        "engine": {
            "name": info.name,
            "version": info.version,
        },
        "platform": std::env::consts::OS,
        "ready": true,
        "capabilities": capabilities,
    })))
}

async fn handle_browser_resize(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: BrowserResizeArgs = parse_args(arguments)?;
    let width = u32::try_from(args.width).map_err(|_| BrowserError::InvalidArgument {
        message: "window width out of u32 range".to_owned(),
    })?;
    let height = u32::try_from(args.height).map_err(|_| BrowserError::InvalidArgument {
        message: "window height out of u32 range".to_owned(),
    })?;
    let requested = validate_window_size(width, height)?;
    let handle = require_handle(handle)?;
    let size = handle
        .resize_window(requested.width, requested.height)
        .await?;

    Ok(CallToolResult::structured(json!({
        "width": size.width,
        "height": size.height,
    })))
}

async fn handle_tabs_list(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let _: EmptyArgs = parse_args(arguments)?;
    let handle = require_handle(handle)?;
    let tabs = handle.list_tabs().await?;
    let items: Vec<Value> = tabs
        .into_iter()
        .map(|t| {
            json!({
                "tab_id": t.tab_id,
                "url": t.url,
                "title": t.title,
                "loading": t.loading,
                "active": t.active,
            })
        })
        .collect();

    Ok(CallToolResult::structured(json!({ "tabs": items })))
}

async fn handle_tabs_open(
    handle: Option<&BrowserHandle>,
    url_policy: UrlPolicy,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: TabsOpenArgs = parse_args(arguments)?;
    let validated = url_policy.validate(&args.url)?;
    let handle = require_handle(handle)?;
    let state = handle.create_tab(Some(validated.as_str())).await?;

    Ok(CallToolResult::structured(json!({
        "tab_id": state.tab_id,
        "url": state.url,
        "loading": state.loading,
    })))
}

async fn handle_tabs_close(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: TabIdArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let handle = require_handle(handle)?;
    handle.close_tab(tab_id).await?;

    Ok(CallToolResult::structured(json!({
        "tab_id": tab_id,
        "closed": true,
    })))
}

#[derive(Clone, Copy)]
enum NavOp {
    Back,
    Forward,
    Reload,
}

async fn handle_page_navigate(
    handle: Option<&BrowserHandle>,
    url_policy: UrlPolicy,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageNavigateArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let validated = url_policy.validate(&args.url)?;
    let handle = require_handle(handle)?;
    let outcome = handle.navigate(tab_id, validated.as_str()).await?;
    Ok(navigation_result(tab_id, outcome))
}

async fn handle_tab_navigation(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
    op: NavOp,
) -> Result<CallToolResult, BrowserError> {
    let args: TabIdArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let handle = require_handle(handle)?;
    let outcome = match op {
        NavOp::Back => handle.go_back(tab_id).await?,
        NavOp::Forward => handle.go_forward(tab_id).await?,
        NavOp::Reload => handle.reload(tab_id).await?,
    };
    Ok(navigation_result(tab_id, outcome))
}

fn parse_bounded_u32(name: &str, value: u64, max: u64) -> Result<u32, BrowserError> {
    if value == 0 || value > max {
        return Err(BrowserError::InvalidArgument {
            message: format!("{name} must be between 1 and {max}"),
        });
    }
    u32::try_from(value).map_err(|_| BrowserError::InvalidArgument {
        message: format!("{name} must be between 1 and {max}"),
    })
}

fn action_result(
    tab_id: TabId,
    element_id: Option<ElementId>,
    outcome: ActionOutcome,
) -> CallToolResult {
    let mut obj = json!({
        "tab_id": tab_id,
        "performed": outcome.performed,
        "navigation_observed": outcome.navigation_observed,
        "dom_changed": outcome.dom_changed,
    });
    if let (Some(el), Some(map)) = (element_id, obj.as_object_mut()) {
        map.insert("element_id".to_owned(), json!(el));
    }
    CallToolResult::structured(obj)
}

async fn handle_page_snapshot(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageSnapshotArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let max_elements = args
        .max_elements
        .unwrap_or(SnapshotLimits::DEFAULT_MAX_ELEMENTS);
    let limits = SnapshotLimits::new(
        max_elements,
        SnapshotLimits::DEFAULT_MAX_TEXT_CHARS,
        SnapshotLimits::DEFAULT_MAX_TOTAL_CHARS,
    )?;
    let handle = require_handle(handle)?;
    let req = SnapshotRequest {
        include_non_interactive: args.include_non_interactive,
        max_elements: limits.max_elements,
        max_text_len: limits.max_text_chars,
        max_depth: DEFAULT_SNAPSHOT_MAX_DEPTH,
    };
    let snapshot = handle.capture_snapshot(tab_id, &req).await?;
    let value = serde_json::to_value(&snapshot).map_err(|err| BrowserError::EngineError {
        detail: format!("failed to serialize snapshot: {err}"),
    })?;
    Ok(CallToolResult::structured(value))
}

async fn handle_element_action(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
    kind: ElementActionKind,
) -> Result<CallToolResult, BrowserError> {
    let args: ElementRevisionArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let element_id = ElementId::parse(&args.element_id)?;
    let handle = require_handle(handle)?;
    let outcome = match kind {
        ElementActionKind::Click => {
            handle
                .click(tab_id, element_id, args.expected_revision)
                .await?
        }
        ElementActionKind::Hover => {
            handle
                .hover(tab_id, element_id, args.expected_revision)
                .await?
        }
    };
    Ok(action_result(tab_id, Some(element_id), outcome))
}

async fn handle_page_type(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageTypeArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let element_id = ElementId::parse(&args.element_id)?;
    let handle = require_handle(handle)?;
    let req = TypeRequest {
        element_id: String::new(),
        text: args.text,
        clear_first: false,
    };
    let outcome = handle
        .type_text(tab_id, element_id, args.expected_revision, req)
        .await?;
    Ok(action_result(tab_id, Some(element_id), outcome))
}

async fn handle_page_select_option(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageSelectOptionArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let element_id = ElementId::parse(&args.element_id)?;
    let req = SelectRequest {
        element_id: String::new(),
        value: args.value,
        label: args.label,
        index: args.index,
    };
    req.validate()?;
    let handle = require_handle(handle)?;
    let outcome = handle
        .select(tab_id, element_id, args.expected_revision, req)
        .await?;
    Ok(action_result(tab_id, Some(element_id), outcome))
}

async fn handle_page_drag(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageDragArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let source_element_id = ElementId::parse(&args.source_element_id)?;
    let target_element_id = args
        .target_element_id
        .as_deref()
        .map(ElementId::parse)
        .transpose()?;
    let req = DragRequest {
        source_element_id: String::new(),
        target_element_id: target_element_id.map(|_| String::new()),
        delta_x: args.delta_x,
        delta_y: args.delta_y,
    };
    req.validate()?;
    let handle = require_handle(handle)?;
    let outcome = handle
        .drag(
            tab_id,
            source_element_id,
            target_element_id,
            args.expected_revision,
            req,
        )
        .await?;
    Ok(action_result(tab_id, Some(source_element_id), outcome))
}

const ALLOWED_NAMED_KEYS: &[&str] = &[
    "Enter",
    "Escape",
    "Tab",
    "Backspace",
    "Delete",
    "Space",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "Insert",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
];

fn validate_press_key(key: &str) -> Result<(), BrowserError> {
    let is_single_ascii = key.len() == 1
        && key
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_graphic() || *b == b' ');
    if is_single_ascii || ALLOWED_NAMED_KEYS.contains(&key) {
        Ok(())
    } else {
        Err(BrowserError::InvalidArgument {
            message: "unsupported key".to_owned(),
        })
    }
}

fn parse_key_modifiers(modifiers: &[String]) -> Result<Vec<KeyModifier>, BrowserError> {
    modifiers
        .iter()
        .map(|m| match m.as_str() {
            "Control" => Ok(KeyModifier::Control),
            "Alt" => Ok(KeyModifier::Alt),
            "Shift" => Ok(KeyModifier::Shift),
            "Meta" => Ok(KeyModifier::Meta),
            other => Err(BrowserError::InvalidArgument {
                message: format!("invalid key modifier: {other}"),
            }),
        })
        .collect()
}

async fn handle_page_press_key(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PagePressKeyArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    validate_press_key(&args.key)?;
    let modifiers = parse_key_modifiers(&args.modifiers)?;
    let element_id = args
        .element_id
        .as_deref()
        .map(ElementId::parse)
        .transpose()?;
    let handle = require_handle(handle)?;
    let req = PressKeyRequest {
        key: args.key,
        modifiers,
        element_id: None,
    };
    let outcome = handle
        .press_key(tab_id, element_id, args.expected_revision, req)
        .await?;
    Ok(action_result(tab_id, element_id, outcome))
}

async fn handle_page_scroll(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageScrollArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let direction = match args.direction.as_str() {
        "up" => ScrollDirection::Up,
        "down" => ScrollDirection::Down,
        "left" => ScrollDirection::Left,
        "right" => ScrollDirection::Right,
        other => {
            return Err(BrowserError::InvalidArgument {
                message: format!("invalid scroll direction: {other}"),
            });
        }
    };
    let amount = parse_bounded_u32("amount", args.amount, MAX_SCROLL_AMOUNT)?;
    let handle = require_handle(handle)?;
    let outcome = handle
        .scroll(tab_id, ScrollRequest { direction, amount })
        .await?;
    Ok(action_result(tab_id, None, outcome))
}

async fn handle_page_wait(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageWaitArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let timeout_ms_u64 = args.timeout_ms.unwrap_or(DEFAULT_WAIT_TIMEOUT_MS);
    let timeout_ms = parse_bounded_u32("timeout_ms", timeout_ms_u64, MAX_WAIT_TIMEOUT_MS)?;
    let handle = require_handle(handle)?;

    let (element_id, outcome) = match args.condition.as_str() {
        "dom_ready" => {
            let outcome = handle
                .wait(
                    tab_id,
                    WaitRequest {
                        condition: BridgeWaitCondition::DomReady,
                        timeout_ms,
                    },
                )
                .await?;
            (None, outcome)
        }
        "navigation_complete" => {
            let outcome = handle
                .wait(
                    tab_id,
                    WaitRequest {
                        condition: BridgeWaitCondition::NavigationComplete,
                        timeout_ms,
                    },
                )
                .await?;
            (None, outcome)
        }
        "element_visible" => {
            let raw_id = args
                .element_id
                .ok_or_else(|| BrowserError::InvalidArgument {
                    message: "element_id is required when condition is element_visible".to_owned(),
                })?;
            let el_id = ElementId::parse(&raw_id)?;
            let outcome = handle
                .wait_element_visible(tab_id, el_id, timeout_ms)
                .await?;
            (Some(el_id), outcome)
        }
        other => {
            return Err(BrowserError::InvalidArgument {
                message: format!("invalid wait condition: {other}"),
            });
        }
    };

    Ok(action_result(tab_id, element_id, outcome))
}

async fn handle_page_screenshot(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageScreenshotArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let format = match args.format.as_deref().unwrap_or("png") {
        "png" => ScreenshotFormat::Png,
        "jpeg" => ScreenshotFormat::Jpeg,
        other => {
            return Err(BrowserError::InvalidArgument {
                message: format!("invalid screenshot format: {other}"),
            });
        }
    };
    let handle = require_handle(handle)?;
    let data = handle
        .capture_screenshot(
            tab_id,
            ScreenshotOptions {
                format,
                limits: ScreenshotLimits::default(),
            },
        )
        .await?;
    let mime_type = match data.format {
        ScreenshotFormat::Png => "image/png",
        ScreenshotFormat::Jpeg => "image/jpeg",
    };
    let encoded = BASE64_STANDARD.encode(&data.bytes);
    Ok(CallToolResult::success(vec![ContentBlock::image(
        encoded, mime_type,
    )]))
}

async fn handle_transcription_status(
    transcription: Option<&TranscriptionHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let _: EmptyArgs = parse_args(arguments)?;
    let handle = require_transcription(transcription)?;
    let status = handle.status().await?;
    serialize_structured(&status, "transcription status")
}

async fn handle_transcription_start(
    transcription: Option<&TranscriptionHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: TranscriptionStartArgs = parse_args(arguments)?;
    let source = match args.source.as_deref().unwrap_or("both") {
        "system" => AudioSource::System,
        "microphone" => AudioSource::Microphone,
        "both" => AudioSource::Both,
        other => {
            return Err(BrowserError::InvalidArgument {
                message: format!("invalid audio source: {other}"),
            });
        }
    };
    let language = optional_non_empty("language", args.language.as_deref())?.map(str::to_owned);
    let tab_id = args.tab_id.as_deref().map(TabId::parse).transpose()?;

    let handle = require_transcription(transcription)?;
    let status = handle.start(source, language, tab_id).await?;
    serialize_structured(&status, "transcription status")
}

async fn handle_transcription_read(
    transcription: Option<&TranscriptionHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: TranscriptionReadArgs = parse_args(arguments)?;
    let session_id = require_non_empty("session_id", &args.session_id)?;
    if let (Some(start), Some(end)) = (args.start_ms, args.end_ms) {
        if start > end {
            return Err(BrowserError::InvalidArgument {
                message: "start_ms must be <= end_ms".to_owned(),
            });
        }
    }
    let query = optional_non_empty("query", args.query.as_deref())?.map(str::to_owned);
    let format = match args.format.as_deref().unwrap_or("segments") {
        "segments" => TranscriptFormat::Segments,
        "text" => TranscriptFormat::Text,
        other => {
            return Err(BrowserError::InvalidArgument {
                message: format!("invalid transcript format: {other}"),
            });
        }
    };
    let limit = args
        .limit
        .map(|v| parse_bounded_u32("limit", v, MAX_READ_LIMIT as u64).map(|n| n as usize))
        .transpose()?;

    let handle = require_transcription(transcription)?;
    let page = handle
        .read_filtered(TranscriptionReadQuery {
            session_id: session_id.to_owned(),
            since_seq: args.since_seq,
            start_ms: args.start_ms,
            end_ms: args.end_ms,
            query,
            format,
            limit,
        })
        .await?;
    serialize_structured(&page, "transcription read result")
}

async fn handle_transcription_stop(
    transcription: Option<&TranscriptionHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: TranscriptionStopArgs = parse_args(arguments)?;
    let session_id = optional_non_empty("session_id", args.session_id.as_deref())?;

    let handle = require_transcription(transcription)?;
    let status = handle.stop(session_id).await?;
    serialize_structured(&status, "transcription status")
}

async fn handle_transcription_delete(
    transcription: Option<&TranscriptionHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: TranscriptionDeleteArgs = parse_args(arguments)?;
    let session_id = require_non_empty("session_id", &args.session_id)?;

    let handle = require_transcription(transcription)?;
    handle.delete_session(session_id).await?;
    Ok(CallToolResult::structured(json!({
        "ok": true,
        "session_id": session_id,
    })))
}
