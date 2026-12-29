use browser_domain::{
    BrowserError, DocumentRevision, ElementId, OsRandom, Snapshot, SnapshotLimits, SnapshotOutcome,
    TabId,
};
use page_bridge::SnapshotRequest;
use snapshot::{diff_snapshots, SnapshotBuilder};

use super::handle::unexpected_reply;
use super::{BrowserHandle, EngineCommand, EngineReply};
use crate::tab_manager::TabRegistry;

impl BrowserHandle {
    /// Captures a bounded [`Snapshot`] for `tab_id` at its current revision.
    pub async fn capture_snapshot(
        &self,
        tab_id: TabId,
        root_element_id: Option<ElementId>,
        expected_revision: Option<DocumentRevision>,
        options: &SnapshotRequest,
    ) -> Result<Snapshot, BrowserError> {
        match self
            .capture_snapshot_since(tab_id, root_element_id, expected_revision, None, options)
            .await?
        {
            SnapshotOutcome::Full(snapshot) => Ok(snapshot),
            SnapshotOutcome::Diff(_) => Err(unexpected_reply("capture_snapshot")),
        }
    }

    /// Captures a bounded snapshot or incremental diff against `since_revision`.
    ///
    /// Scoped (`root_element_id.is_some()`) and `viewport_only` snapshots are
    /// excluded from the per-tab baseline cache so they never overwrite a
    /// full-page baseline or produce misleading diffs.
    pub async fn capture_snapshot_since(
        &self,
        tab_id: TabId,
        root_element_id: Option<ElementId>,
        expected_revision: Option<DocumentRevision>,
        since_revision: Option<DocumentRevision>,
        options: &SnapshotRequest,
    ) -> Result<SnapshotOutcome, BrowserError> {
        options.validate()?;
        if root_element_id.is_some() && options.focus.is_some() {
            return Err(BrowserError::InvalidArgument {
                message: "root_element_id and focus cannot be combined".to_owned(),
            });
        }
        let cache_eligible =
            root_element_id.is_none() && !options.viewport_only && options.focus.is_none();
        let include_non_interactive = options.include_non_interactive;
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

            let limits = SnapshotLimits::new(
                resolved_options.max_elements,
                SnapshotLimits::DEFAULT_MAX_TEXT_CHARS,
                SnapshotLimits::DEFAULT_MAX_TOTAL_CHARS,
            )?;
            let raw = match self
                .send_and_wait(
                    "capture_snapshot",
                    EngineCommand::CaptureSnapshot {
                        tab_id,
                        options: resolved_options,
                    },
                )
                .await?
            {
                EngineReply::Snapshot(raw) => raw,
                _ => return Err(unexpected_reply("capture_snapshot")),
            };

            let mut registry_guard = self.registry.lock().await;
            let registry = &mut *registry_guard;
            let entry = registry
                .tabs
                .get(&tab_id)
                .ok_or(BrowserError::TabNotFound { tab_id })?;
            let still_loading = entry.state.loading;
            if entry.state.revision != revision {
                return Err(BrowserError::NavigationInProgress { tab_id });
            }

            let base_opt = if cache_eligible {
                since_revision.and_then(|base_rev| {
                    registry
                        .snapshot_cache
                        .get_with_mode(tab_id, base_rev, include_non_interactive)
                })
            } else {
                None
            };

            let mut rng = OsRandom;
            let mut snapshot = SnapshotBuilder::new(limits).build(
                tab_id,
                revision,
                raw,
                &mut registry.elements,
                &mut rng,
            )?;
            crate::append_loading_warning(still_loading, &mut snapshot.warnings);

            let outcome = match (since_revision, base_opt) {
                (Some(_), Some(base)) => SnapshotOutcome::Diff(diff_snapshots(base, &snapshot)),
                (Some(_), None) => {
                    snapshot.diff_fallback = Some("revision_unavailable".to_owned());
                    let warning = "diff_fallback: revision_unavailable";
                    if !snapshot.warnings.iter().any(|w| w == warning) {
                        snapshot.warnings.push(warning.to_owned());
                    }
                    SnapshotOutcome::Full(snapshot.clone())
                }
                (None, _) => SnapshotOutcome::Full(snapshot.clone()),
            };

            if cache_eligible {
                registry
                    .snapshot_cache
                    .insert_with_mode(snapshot, include_non_interactive);
            }
            Ok(outcome)
        })
        .await
    }

    /// Resolves `element_id` for `(tab_id, expected_revision)`, rejecting stale IDs.
    pub async fn resolve_element(
        &self,
        tab_id: TabId,
        element_id: ElementId,
        expected_revision: DocumentRevision,
    ) -> Result<String, BrowserError> {
        let registry = self.registry.lock().await;
        Self::resolve_element_locked(&registry, tab_id, element_id, expected_revision)
    }

    pub(super) fn resolve_tab_and_optional_root(
        registry: &TabRegistry,
        tab_id: TabId,
        root_element_id: Option<ElementId>,
        expected_revision: Option<DocumentRevision>,
    ) -> Result<(DocumentRevision, Option<String>), BrowserError> {
        let entry = registry
            .tabs
            .get(&tab_id)
            .ok_or(BrowserError::TabNotFound { tab_id })?;
        if entry.state.loading && !entry.state.dom_ready {
            return Err(BrowserError::NavigationInProgress { tab_id });
        }
        let bridge_root = if let Some(el_id) = root_element_id {
            let expected = expected_revision.ok_or_else(|| BrowserError::InvalidArgument {
                message: "expected_revision is required when root_element_id is provided"
                    .to_owned(),
            })?;
            Some(Self::resolve_element_locked(
                registry, tab_id, el_id, expected,
            )?)
        } else {
            None
        };
        Ok((entry.state.revision, bridge_root))
    }

    pub(super) fn resolve_element_locked(
        registry: &TabRegistry,
        tab_id: TabId,
        element_id: ElementId,
        expected_revision: DocumentRevision,
    ) -> Result<String, BrowserError> {
        let entry = registry
            .tabs
            .get(&tab_id)
            .ok_or(BrowserError::TabNotFound { tab_id })?;
        if entry.state.revision != expected_revision {
            return Err(BrowserError::StaleElement { tab_id, element_id });
        }
        if entry.state.loading && !entry.state.dom_ready {
            return Err(BrowserError::NavigationInProgress { tab_id });
        }
        registry
            .elements
            .resolve(tab_id, element_id, expected_revision)
            .map(str::to_owned)
    }
}
