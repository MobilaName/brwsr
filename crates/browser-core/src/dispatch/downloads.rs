//! Bounded download tracking, wait coordination, and `DownloadUpdated` event emission.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use browser_domain::{BrowserError, DownloadId, DownloadInfo};
use browser_engine::{validate_download_wait_timeout, MAX_TRACKED_DOWNLOADS};

use crate::event_bus::BrowserEvent;

use super::{BrowserHandle, EngineCommand, EngineReply};

const DOWNLOAD_WAIT_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Bounded in-memory tracker of recent downloads for deduplicated event emission.
#[derive(Default, Debug)]
pub(super) struct DownloadTracker {
    entries: VecDeque<DownloadInfo>,
}

impl DownloadTracker {
    /// Reconciles `incoming` into the bounded tracker and returns every download
    /// that was newly observed or changed since the last observation.
    fn reconcile(&mut self, incoming: &[DownloadInfo]) -> Vec<DownloadInfo> {
        let mut changed = Vec::new();
        for item in incoming {
            if let Some(existing) = self
                .entries
                .iter_mut()
                .find(|entry| entry.download_id == item.download_id)
            {
                if existing != item {
                    *existing = item.clone();
                    changed.push(item.clone());
                }
            } else {
                if self.entries.len() >= MAX_TRACKED_DOWNLOADS {
                    self.entries.pop_front();
                }
                self.entries.push_back(item.clone());
                changed.push(item.clone());
            }
        }
        changed
    }

    fn record_one(&mut self, item: &DownloadInfo) -> bool {
        !self.reconcile(std::slice::from_ref(item)).is_empty()
    }
}

impl BrowserHandle {
    /// Lists recent managed downloads, updating core state and emitting
    /// [`BrowserEvent::DownloadUpdated`] for any newly observed or changed entries.
    pub async fn list_downloads(&self) -> Result<Vec<DownloadInfo>, BrowserError> {
        let downloads = match self
            .send_and_wait("list_downloads", EngineCommand::ListDownloads)
            .await?
        {
            EngineReply::Downloads(list) => list,
            _ => {
                return Err(BrowserError::EngineError {
                    detail: "unexpected engine reply for list_downloads".to_owned(),
                });
            }
        };

        self.reconcile_downloads(&downloads).await?;
        Ok(downloads)
    }

    /// Cancels an active managed download identified by `download_id` and emits
    /// [`BrowserEvent::DownloadUpdated`] when its state changes.
    pub async fn cancel_download(
        &self,
        download_id: DownloadId,
    ) -> Result<DownloadInfo, BrowserError> {
        let info = match self
            .send_and_wait(
                "cancel_download",
                EngineCommand::CancelDownload { download_id },
            )
            .await?
        {
            EngineReply::Download(info) => info,
            _ => {
                return Err(BrowserError::EngineError {
                    detail: "unexpected engine reply for cancel_download".to_owned(),
                });
            }
        };

        let changed = {
            let mut tracker = self.downloads.lock().await;
            tracker.record_one(&info)
        };
        if changed {
            self.event_bus.emit(BrowserEvent::DownloadUpdated {
                download: info.clone(),
            })?;
        }
        Ok(info)
    }

    /// Waits for `download_id` to reach a terminal state (`completed`, `failed`,
    /// or `cancelled`) within `timeout_ms` (`1..=30_000`).
    pub async fn wait_download(
        &self,
        download_id: DownloadId,
        timeout_ms: u64,
    ) -> Result<DownloadInfo, BrowserError> {
        validate_download_wait_timeout(timeout_ms)?;
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);

        loop {
            let downloads = self.list_downloads().await?;
            let entry = downloads
                .into_iter()
                .find(|d| d.download_id == download_id)
                .ok_or_else(|| BrowserError::InvalidArgument {
                    message: format!("download not found: {download_id}"),
                })?;

            if entry.state.is_terminal() {
                return Ok(entry);
            }

            let now = Instant::now();
            if now >= deadline {
                return Err(BrowserError::Timeout {
                    operation: "page_downloads".to_owned(),
                    timeout_ms,
                });
            }

            let sleep_for = (deadline - now).min(DOWNLOAD_WAIT_POLL_INTERVAL);
            tokio::time::sleep(sleep_for).await;
        }
    }

    async fn reconcile_downloads(&self, downloads: &[DownloadInfo]) -> Result<(), BrowserError> {
        let changed = {
            let mut tracker = self.downloads.lock().await;
            tracker.reconcile(downloads)
        };
        for download in changed {
            self.event_bus
                .emit(BrowserEvent::DownloadUpdated { download })?;
        }
        Ok(())
    }
}
