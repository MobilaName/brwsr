//! MCP handler for `page_find` (bounded query over accessibility snapshot elements).

use browser_core::BrowserHandle;
use browser_domain::{BrowserError, SnapshotElement, SnapshotLimits, TabId};
use page_bridge::SnapshotRequest;
use rmcp::model::{CallToolResult, JsonObject};
use serde::Deserialize;
use serde_json::json;

use crate::handlers::{optional_non_empty, parse_args, require_handle};
use crate::registry::{DEFAULT_FIND_LIMIT, MAX_FIND_LIMIT};

const DEFAULT_SNAPSHOT_MAX_DEPTH: usize = 32;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageFindArgs {
    tab_id: String,
    query: Option<String>,
    role: Option<String>,
    text: Option<String>,
    limit: Option<usize>,
    #[serde(default)]
    visible_only: bool,
}

struct FindCriteria {
    query: Option<String>,
    role: Option<String>,
    text: Option<String>,
    visible_only: bool,
}

pub(crate) async fn handle_page_find(
    handle: Option<&BrowserHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageFindArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let limit = validate_limit(args.limit)?;
    let criteria = FindCriteria {
        query: optional_non_empty("query", args.query.as_deref())?.map(str::to_ascii_lowercase),
        role: optional_non_empty("role", args.role.as_deref())?.map(str::to_ascii_lowercase),
        text: optional_non_empty("text", args.text.as_deref())?.map(str::to_ascii_lowercase),
        visible_only: args.visible_only,
    };

    let handle = require_handle(handle)?;
    let req = SnapshotRequest {
        include_non_interactive: true,
        max_elements: SnapshotLimits::MAX_ELEMENTS_CEILING,
        max_text_len: SnapshotLimits::DEFAULT_MAX_TEXT_CHARS,
        max_depth: DEFAULT_SNAPSHOT_MAX_DEPTH,
        root_element_id: None,
        viewport_only: false,
        focus: None,
    };
    let snapshot = handle.capture_snapshot(tab_id, None, None, &req).await?;

    let mut matched: Vec<SnapshotElement> = snapshot
        .elements
        .into_iter()
        .filter(|el| matches_criteria(el, &criteria))
        .collect();
    let total_matches = matched.len();
    let truncated = total_matches > limit || snapshot.truncated;
    matched.truncate(limit);

    Ok(CallToolResult::structured(json!({
        "tab_id": snapshot.tab_id,
        "document_revision": snapshot.document_revision,
        "elements": matched,
        "total_matches": total_matches,
        "truncated": truncated,
    })))
}

fn validate_limit(limit: Option<usize>) -> Result<usize, BrowserError> {
    let value = limit.unwrap_or(DEFAULT_FIND_LIMIT);
    if value == 0 || value > MAX_FIND_LIMIT {
        return Err(BrowserError::InvalidArgument {
            message: format!("limit must be between 1 and {MAX_FIND_LIMIT}, got {value}"),
        });
    }
    Ok(value)
}

fn matches_criteria(el: &SnapshotElement, criteria: &FindCriteria) -> bool {
    if is_excluded_sensitive(el) {
        return false;
    }
    if criteria.visible_only && !el.visible {
        return false;
    }
    if let Some(role) = &criteria.role {
        if el.role.to_ascii_lowercase() != *role {
            return false;
        }
    }
    if let Some(text) = &criteria.text {
        if !contains_lower(el.text.as_deref(), text) && !contains_lower(el.name.as_deref(), text) {
            return false;
        }
    }
    if let Some(query) = &criteria.query {
        let hit = contains_lower(el.name.as_deref(), query)
            || contains_lower(el.text.as_deref(), query)
            || contains_lower(Some(el.role.as_str()), query);
        if !hit {
            return false;
        }
    }
    true
}

fn is_excluded_sensitive(el: &SnapshotElement) -> bool {
    el.sensitive
        || el.role.eq_ignore_ascii_case("password")
        || el.role.eq_ignore_ascii_case("hidden")
}

fn contains_lower(haystack: Option<&str>, needle_lower: &str) -> bool {
    haystack.is_some_and(|s| s.to_ascii_lowercase().contains(needle_lower))
}
