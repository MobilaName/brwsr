//! MCP tool call argument validation and dispatch to `browser-core`.
//!
//! Handlers never touch native WebView APIs or `browser-engine-wry`; all
//! browser operations route through [`BrowserHandle`] and map [`BrowserError`]
//! to the 12 stable `MCP_SPEC.md` §5 error codes.

use browser_core::BrowserHandle;
use browser_domain::{BrowserError, DocumentRevision, ElementId, SnapshotLimits, TabId, UrlPolicy};
use browser_engine::{validate_window_size, NavigationOutcome};
use credentials::CredentialService;
use page_bridge::{
    ActionOutcome, BridgeWaitCondition, DragRequest, KeyModifier, PressKeyRequest, ReadRequest,
    ScrollDirection, ScrollRequest, SelectRequest, SnapshotFocus, SnapshotRequest, TypeRequest,
    WaitRequest, DEFAULT_NETWORK_IDLE_MS, DEFAULT_READ_MAX_CHARS, MAX_NETWORK_IDLE_MS,
};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, JsonObject, ProtocolVersion,
};
use rmcp::ErrorData as McpError;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use transcription::TranscriptionHandle;

use crate::registry::{DEFAULT_WAIT_TIMEOUT_MS, MAX_SCROLL_AMOUNT, MAX_WAIT_TIMEOUT_MS};
use crate::screenshot_handler::handle_page_screenshot;

const DEFAULT_SNAPSHOT_MAX_DEPTH: usize = 32;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EmptyArgs {}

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
    root_element_id: Option<String>,
    expected_revision: Option<DocumentRevision>,
    #[serde(default)]
    viewport_only: bool,
    since_revision: Option<DocumentRevision>,
    #[serde(default)]
    focus: Option<SnapshotFocus>,
}

pub(crate) fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageReadArgs {
    tab_id: String,
    max_chars: Option<usize>,
    #[serde(default = "default_true")]
    include_links: bool,
    root_element_id: Option<String>,
    expected_revision: Option<DocumentRevision>,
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
    text: Option<String>,
    pattern: Option<String>,
    idle_ms: Option<u64>,
    timeout_ms: Option<u64>,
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

pub(crate) fn serialize_structured<T: Serialize>(
    value: &T,
    label: &str,
) -> Result<CallToolResult, BrowserError> {
    let json = serde_json::to_value(value).map_err(|err| BrowserError::EngineError {
        detail: format!("failed to serialize {label}: {err}"),
    })?;
    Ok(CallToolResult::structured(json))
}

pub(crate) fn require_non_empty<'a>(name: &str, value: &'a str) -> Result<&'a str, BrowserError> {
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
    } else if name == "page_act_batch" {
        crate::batch_handler::handle_page_act_batch(handle, credentials, request.arguments).await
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
        "page_find" => crate::find_handler::handle_page_find(handle, arguments).await,
        "page_read" => handle_page_read(handle, arguments).await,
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
        "page_dialog_respond" => {
            crate::dialog_handlers::handle_page_dialog_respond(handle, arguments).await
        }
        "page_downloads" => {
            crate::download_handlers::handle_page_downloads(handle, arguments).await
        }
        "page_upload_file" => {
            crate::upload_handlers::handle_page_upload_file(handle, arguments).await
        }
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
        "transcription_status" => {
            crate::transcription_handlers::handle_transcription_status(transcription, arguments)
                .await
        }
        "transcription_start" => {
            crate::transcription_handlers::handle_transcription_start(transcription, arguments)
                .await
        }
        "transcription_read" => {
            crate::transcription_handlers::handle_transcription_read(transcription, arguments).await
        }
        "transcription_stop" => {
            crate::transcription_handlers::handle_transcription_stop(transcription, arguments).await
        }
        "transcription_delete" => {
            crate::transcription_handlers::handle_transcription_delete(transcription, arguments)
                .await
        }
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
        "git_sha": env!("BRWSR_GIT_SHA"),
        "build_time": env!("BRWSR_BUILD_TIME"),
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
            let mut item = json!({
                "tab_id": t.tab_id,
                "url": t.url,
                "title": t.title,
                "loading": t.loading,
                "active": t.active,
            });
            if let (Some(dialog), Some(map)) = (t.pending_dialog, item.as_object_mut()) {
                map.insert("pending_dialog".to_owned(), json!(dialog));
            }
            item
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

pub(crate) fn parse_bounded_u32(name: &str, value: u64, max: u64) -> Result<u32, BrowserError> {
    if value == 0 || value > max {
        return Err(BrowserError::InvalidArgument {
            message: format!("{name} must be between 1 and {max}"),
        });
    }
    u32::try_from(value).map_err(|_| BrowserError::InvalidArgument {
        message: format!("{name} must be between 1 and {max}"),
    })
}

pub(crate) fn action_result(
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
    if let (Some(effect), Some(map)) = (outcome.effect, obj.as_object_mut()) {
        map.insert("effect".to_owned(), json!(effect));
    }
    CallToolResult::structured(obj)
}

fn parse_optional_root_element(
    root_element_id: Option<&str>,
    expected_revision: Option<DocumentRevision>,
) -> Result<Option<ElementId>, BrowserError> {
    let parsed = root_element_id.map(ElementId::parse).transpose()?;
    if parsed.is_some() && expected_revision.is_none() {
        return Err(BrowserError::InvalidArgument {
            message: "expected_revision is required when root_element_id is provided".to_owned(),
        });
    }
    Ok(parsed)
}

async fn handle_page_snapshot(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageSnapshotArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let root_element_id =
        parse_optional_root_element(args.root_element_id.as_deref(), args.expected_revision)?;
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
        root_element_id: None,
        viewport_only: args.viewport_only,
        focus: args.focus,
    };
    let snapshot = handle
        .capture_snapshot_since(
            tab_id,
            root_element_id,
            args.expected_revision,
            args.since_revision,
            &req,
        )
        .await?;
    let value = serde_json::to_value(&snapshot).map_err(|err| BrowserError::EngineError {
        detail: format!("failed to serialize snapshot: {err}"),
    })?;
    Ok(CallToolResult::structured(value))
}

async fn handle_page_read(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageReadArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let root_element_id =
        parse_optional_root_element(args.root_element_id.as_deref(), args.expected_revision)?;
    let req = ReadRequest {
        max_chars: args.max_chars.unwrap_or(DEFAULT_READ_MAX_CHARS),
        include_links: args.include_links,
        root_element_id: None,
    };
    req.validate()?;
    let handle = require_handle(handle)?;
    let read = handle
        .read_page(tab_id, root_element_id, args.expected_revision, &req)
        .await?;
    let value = serde_json::to_value(&read).map_err(|err| BrowserError::EngineError {
        detail: format!("failed to serialize page_read result: {err}"),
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

pub(crate) fn validate_press_key(key: &str) -> Result<(), BrowserError> {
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

pub(crate) fn parse_key_modifiers(modifiers: &[String]) -> Result<Vec<KeyModifier>, BrowserError> {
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

pub(crate) fn parse_scroll_direction(direction: &str) -> Result<ScrollDirection, BrowserError> {
    match direction {
        "up" => Ok(ScrollDirection::Up),
        "down" => Ok(ScrollDirection::Down),
        "left" => Ok(ScrollDirection::Left),
        "right" => Ok(ScrollDirection::Right),
        other => Err(BrowserError::InvalidArgument {
            message: format!("invalid scroll direction: {other}"),
        }),
    }
}

async fn handle_page_scroll(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageScrollArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let direction = parse_scroll_direction(&args.direction)?;
    let amount = parse_bounded_u32("amount", args.amount, MAX_SCROLL_AMOUNT)?;
    let handle = require_handle(handle)?;
    let outcome = handle
        .scroll(tab_id, ScrollRequest { direction, amount })
        .await?;
    Ok(action_result(tab_id, None, outcome))
}

pub(crate) enum WaitTarget {
    ElementVisible {
        element_id: ElementId,
        timeout_ms: u32,
    },
    ElementEnabled {
        element_id: ElementId,
        timeout_ms: u32,
    },
    Condition(WaitRequest),
}

pub(crate) struct RawWaitParams {
    pub condition: String,
    pub element_id: Option<String>,
    pub text: Option<String>,
    pub pattern: Option<String>,
    pub idle_ms: Option<u64>,
    pub timeout_ms: Option<u64>,
}

fn require_wait_arg<T>(value: Option<T>, field: &str, condition: &str) -> Result<T, BrowserError> {
    value.ok_or_else(|| BrowserError::InvalidArgument {
        message: format!("{field} is required when condition is {condition}"),
    })
}

pub(crate) fn parse_wait_target(params: RawWaitParams) -> Result<WaitTarget, BrowserError> {
    let timeout_ms_u64 = params.timeout_ms.unwrap_or(DEFAULT_WAIT_TIMEOUT_MS);
    let timeout_ms = parse_bounded_u32("timeout_ms", timeout_ms_u64, MAX_WAIT_TIMEOUT_MS)?;

    match params.condition.as_str() {
        "element_visible" => {
            let raw_id = require_wait_arg(params.element_id, "element_id", "element_visible")?;
            Ok(WaitTarget::ElementVisible {
                element_id: ElementId::parse(&raw_id)?,
                timeout_ms,
            })
        }
        "element_enabled" => {
            let raw_id = require_wait_arg(params.element_id, "element_id", "element_enabled")?;
            Ok(WaitTarget::ElementEnabled {
                element_id: ElementId::parse(&raw_id)?,
                timeout_ms,
            })
        }
        cond => {
            let condition = match cond {
                "dom_ready" => BridgeWaitCondition::DomReady,
                "navigation_complete" => BridgeWaitCondition::NavigationComplete,
                "text_present" => BridgeWaitCondition::TextPresent {
                    text: require_wait_arg(params.text, "text", "text_present")?,
                },
                "text_gone" => BridgeWaitCondition::TextGone {
                    text: require_wait_arg(params.text, "text", "text_gone")?,
                },
                "url_matches" => BridgeWaitCondition::UrlMatches {
                    pattern: require_wait_arg(params.pattern, "pattern", "url_matches")?,
                },
                "network_idle" => {
                    let idle_u64 = params
                        .idle_ms
                        .unwrap_or_else(|| u64::from(DEFAULT_NETWORK_IDLE_MS));
                    let idle_ms =
                        u32::try_from(idle_u64).map_err(|_| BrowserError::ResourceLimit {
                            limit: format!(
                                "idle_ms must be at most {MAX_NETWORK_IDLE_MS}, got {idle_u64}"
                            ),
                        })?;
                    BridgeWaitCondition::NetworkIdle { idle_ms }
                }
                other => {
                    return Err(BrowserError::InvalidArgument {
                        message: format!("invalid wait condition: {other}"),
                    });
                }
            };
            let request = WaitRequest {
                condition,
                timeout_ms,
            };
            request.validate()?;
            Ok(WaitTarget::Condition(request))
        }
    }
}

pub(crate) async fn execute_wait_target(
    handle: &BrowserHandle,
    tab_id: TabId,
    target: WaitTarget,
) -> Result<(Option<ElementId>, ActionOutcome), BrowserError> {
    match target {
        WaitTarget::ElementVisible {
            element_id,
            timeout_ms,
        } => {
            let outcome = handle
                .wait_element_visible(tab_id, element_id, timeout_ms)
                .await?;
            Ok((Some(element_id), outcome))
        }
        WaitTarget::ElementEnabled {
            element_id,
            timeout_ms,
        } => {
            let outcome = handle
                .wait_element_enabled(tab_id, element_id, timeout_ms)
                .await?;
            Ok((Some(element_id), outcome))
        }
        WaitTarget::Condition(request) => {
            let outcome = handle.wait(tab_id, request).await?;
            Ok((None, outcome))
        }
    }
}

async fn handle_page_wait(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageWaitArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let target = parse_wait_target(RawWaitParams {
        condition: args.condition,
        element_id: args.element_id,
        text: args.text,
        pattern: args.pattern,
        idle_ms: args.idle_ms,
        timeout_ms: args.timeout_ms,
    })?;
    let handle = require_handle(handle)?;
    let (element_id, outcome) = execute_wait_target(handle, tab_id, target).await?;
    Ok(action_result(tab_id, element_id, outcome))
}
