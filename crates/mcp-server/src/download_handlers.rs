//! MCP handler for `page_downloads` (`list` | `wait` | `cancel`).

use browser_core::BrowserHandle;
use browser_domain::{BrowserError, DownloadId};
use browser_engine::{validate_download_wait_timeout, DEFAULT_DOWNLOAD_WAIT_TIMEOUT_MS};
use rmcp::model::{CallToolResult, JsonObject};
use serde::Deserialize;
use serde_json::json;

use crate::handlers::{parse_args, require_handle};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageDownloadsArgs {
    action: String,
    download_id: Option<String>,
    timeout_ms: Option<u64>,
}

pub(crate) async fn handle_page_downloads(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageDownloadsArgs = parse_args(arguments)?;
    match args.action.as_str() {
        "list" => handle_list(handle, args.download_id, args.timeout_ms).await,
        "wait" => handle_wait(handle, args.download_id, args.timeout_ms).await,
        "cancel" => handle_cancel(handle, args.download_id, args.timeout_ms).await,
        other => Err(BrowserError::InvalidArgument {
            message: format!("invalid download action: {other}"),
        }),
    }
}

async fn handle_list(
    handle: Option<&BrowserHandle>,
    download_id: Option<String>,
    timeout_ms: Option<u64>,
) -> Result<CallToolResult, BrowserError> {
    if download_id.is_some() {
        return Err(BrowserError::InvalidArgument {
            message: "download_id is not allowed for action 'list'".to_owned(),
        });
    }
    if timeout_ms.is_some() {
        return Err(BrowserError::InvalidArgument {
            message: "timeout_ms is only valid for action 'wait'".to_owned(),
        });
    }
    let handle = require_handle(handle)?;
    let downloads = handle.list_downloads().await?;
    Ok(CallToolResult::structured(json!({
        "action": "list",
        "downloads": downloads,
    })))
}

async fn handle_wait(
    handle: Option<&BrowserHandle>,
    download_id: Option<String>,
    timeout_ms: Option<u64>,
) -> Result<CallToolResult, BrowserError> {
    let download_id = parse_required_download_id(download_id, "wait")?;
    let timeout_ms = timeout_ms.unwrap_or(DEFAULT_DOWNLOAD_WAIT_TIMEOUT_MS);
    validate_download_wait_timeout(timeout_ms)?;
    let handle = require_handle(handle)?;
    let download = handle.wait_download(download_id, timeout_ms).await?;
    Ok(CallToolResult::structured(json!({
        "action": "wait",
        "download": download,
    })))
}

async fn handle_cancel(
    handle: Option<&BrowserHandle>,
    download_id: Option<String>,
    timeout_ms: Option<u64>,
) -> Result<CallToolResult, BrowserError> {
    if timeout_ms.is_some() {
        return Err(BrowserError::InvalidArgument {
            message: "timeout_ms is only valid for action 'wait'".to_owned(),
        });
    }
    let download_id = parse_required_download_id(download_id, "cancel")?;
    let handle = require_handle(handle)?;
    let download = handle.cancel_download(download_id).await?;
    Ok(CallToolResult::structured(json!({
        "action": "cancel",
        "download": download,
    })))
}

fn parse_required_download_id(
    raw: Option<String>,
    action: &str,
) -> Result<DownloadId, BrowserError> {
    let raw = raw.ok_or_else(|| BrowserError::InvalidArgument {
        message: format!("download_id is required for action '{action}'"),
    })?;
    DownloadId::parse(&raw)
}
