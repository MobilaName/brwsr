//! MCP handler for `page_dialog_respond`.

use browser_core::BrowserHandle;
use browser_domain::{BrowserError, DialogAction, DialogResponse, TabId};
use rmcp::model::{CallToolResult, JsonObject};
use serde::Deserialize;
use serde_json::json;

use crate::handlers::{parse_args, require_handle};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageDialogRespondArgs {
    tab_id: String,
    action: String,
    prompt_text: Option<String>,
}

impl std::fmt::Debug for PageDialogRespondArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageDialogRespondArgs")
            .field("tab_id", &self.tab_id)
            .field("action", &self.action)
            .field(
                "prompt_text",
                &self.prompt_text.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

pub(crate) async fn handle_page_dialog_respond(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageDialogRespondArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let action = match args.action.as_str() {
        "accept" => DialogAction::Accept,
        "dismiss" => DialogAction::Dismiss,
        other => {
            return Err(BrowserError::InvalidArgument {
                message: format!("invalid dialog action: {other}"),
            });
        }
    };
    let handle = require_handle(handle)?;
    let response = DialogResponse {
        action,
        prompt_text: args.prompt_text,
    };
    handle.respond_dialog(tab_id, response).await?;
    Ok(CallToolResult::structured(json!({
        "tab_id": tab_id,
        "resolved": true,
        "action": action,
    })))
}
