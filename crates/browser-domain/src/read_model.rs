//! The `page_read` response model (MCP_SPEC.md §4).

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::ids::TabId;

/// Bounded readable Markdown extracted from a tab's main content or scoped element.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageRead {
    /// Target tab identifier.
    pub tab_id: TabId,
    /// Current document URL.
    pub url: String,
    /// Current document title.
    pub title: String,
    /// Extracted Markdown content; redacted in `Debug` output to avoid logging page text.
    pub markdown: String,
    /// Whether output was truncated due to `max_chars`.
    pub truncated: bool,
    /// Character count of `markdown` (Unicode scalar values).
    pub char_count: usize,
    /// Non-fatal extraction warnings.
    pub warnings: Vec<String>,
}

impl fmt::Debug for PageRead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PageRead")
            .field("tab_id", &self.tab_id)
            .field("url", &self.url)
            .field("title", &self.title)
            .field("markdown", &"<redacted>")
            .field("truncated", &self.truncated)
            .field("char_count", &self.char_count)
            .field("warnings", &self.warnings)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_read_debug_redacts_markdown() {
        let read = PageRead {
            tab_id: TabId::parse("tab_0000000000000001").expect("tab id"),
            url: "https://example.com".to_owned(),
            title: "Example".to_owned(),
            markdown: "PRIVATE_PAGE_TEXT_SHOULD_NOT_LOG".to_owned(),
            truncated: false,
            char_count: 32,
            warnings: Vec::new(),
        };
        let dbg = format!("{read:?}");
        assert!(!dbg.contains("PRIVATE_PAGE_TEXT_SHOULD_NOT_LOG"));
        assert!(dbg.contains("<redacted>"));
    }
}
