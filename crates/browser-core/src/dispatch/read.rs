use browser_domain::{BrowserError, DocumentRevision, ElementId, PageRead, TabId};
use page_bridge::ReadRequest;

use super::handle::unexpected_reply;
use super::{BrowserHandle, EngineCommand, EngineReply};

impl BrowserHandle {
    /// Extracts main readable content and tables as bounded Markdown from `tab_id`.
    pub async fn read_page(
        &self,
        tab_id: TabId,
        root_element_id: Option<ElementId>,
        expected_revision: Option<DocumentRevision>,
        options: &ReadRequest,
    ) -> Result<PageRead, BrowserError> {
        options.validate()?;
        let mut resolved_options = options.clone();
        self.run_on_tab(tab_id, || async move {
            self.sync_tab_state(tab_id).await;
            let (revision, bridge_root) = {
                let registry = self.registry.lock().await;
                Self::resolve_tab_and_optional_root(
                    &registry,
                    tab_id,
                    root_element_id,
                    expected_revision,
                )?
            };
            resolved_options.root_element_id = bridge_root;

            let max_chars = resolved_options.max_chars;
            let raw = match self
                .send_and_wait(
                    "read_page",
                    EngineCommand::ReadPage {
                        tab_id,
                        options: resolved_options,
                    },
                )
                .await?
            {
                EngineReply::Read(raw) => raw,
                _ => return Err(unexpected_reply("read_page")),
            };

            let registry = self.registry.lock().await;
            let entry = registry
                .tabs
                .get(&tab_id)
                .ok_or(BrowserError::TabNotFound { tab_id })?;
            let still_loading = entry.state.loading;
            if entry.state.revision != revision {
                return Err(BrowserError::NavigationInProgress { tab_id });
            }

            let mut markdown = raw.markdown;
            let mut rust_truncated = false;
            if let Some((byte_idx, _)) = markdown.char_indices().nth(max_chars) {
                markdown.truncate(byte_idx);
                rust_truncated = true;
            }
            let char_count = markdown.chars().count();
            let truncated = raw.truncated || rust_truncated;
            let mut warnings = Vec::new();
            for warning in raw.warnings {
                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
            }
            crate::append_loading_warning(still_loading, &mut warnings);
            if rust_truncated {
                let msg = "content truncated to max_chars".to_owned();
                if !warnings.contains(&msg) {
                    warnings.push(msg);
                }
            }

            Ok(PageRead {
                tab_id,
                url: raw.url,
                title: raw.title,
                markdown,
                truncated,
                char_count,
                warnings,
            })
        })
        .await
    }
}
