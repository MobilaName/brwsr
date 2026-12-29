//! MCP handler for permission-gated `page_upload_file`.

use std::fmt;

use browser_core::BrowserHandle;
use browser_domain::{validate_upload_paths, BrowserError, DocumentRevision, ElementId, TabId};
use rmcp::model::{CallToolResult, JsonObject};
use serde::Deserialize;

use crate::handlers::{action_result, parse_args, require_handle};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageUploadFileArgs {
    tab_id: String,
    element_id: String,
    expected_revision: DocumentRevision,
    paths: Vec<String>,
}

impl fmt::Debug for PageUploadFileArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PageUploadFileArgs")
            .field("tab_id", &self.tab_id)
            .field("element_id", &self.element_id)
            .field("expected_revision", &self.expected_revision)
            .field("paths_count", &self.paths.len())
            .finish()
    }
}

pub(crate) async fn handle_page_upload_file(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageUploadFileArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let element_id = ElementId::parse(&args.element_id)?;
    validate_upload_paths(&args.paths)?;
    let handle = require_handle(handle)?;
    let outcome = handle
        .upload_files(tab_id, element_id, args.expected_revision, args.paths)
        .await?;
    Ok(action_result(tab_id, Some(element_id), outcome))
}
