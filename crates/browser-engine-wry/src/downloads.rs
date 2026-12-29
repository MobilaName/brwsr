//! Platform-agnostic download path resolution and bounded download store.

use std::collections::{HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};

use browser_domain::{
    sanitize_filename, BrowserError, DownloadId, DownloadInfo, DownloadPolicy, DownloadState,
};
use browser_engine::MAX_TRACKED_DOWNLOADS;

use crate::backend::{platform, WryBackend};

const MAX_COLLISION_ATTEMPTS: usize = 10_000;

/// Returns the default managed download directory (`~/Downloads/Brwsr`, falling
/// back to `<temp_dir>/brwsr-downloads` when `HOME` is unset).
#[must_use]
pub fn default_download_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        PathBuf::from(home).join("Downloads").join("Brwsr")
    } else {
        std::env::temp_dir().join("brwsr-downloads")
    }
}

/// Evaluates `policy` against both the original request URL and the final
/// response URL (after any HTTP redirects). Fails closed when neither URL is
/// present, and requires every present URL to satisfy `policy.allows_url`.
pub(crate) fn download_urls_allowed(
    policy: &DownloadPolicy,
    original_url: Option<&str>,
    response_url: Option<&str>,
) -> bool {
    if original_url.is_none() && response_url.is_none() {
        return false;
    }
    if let Some(url) = original_url {
        if !policy.allows_url(url) {
            return false;
        }
    }
    if let Some(url) = response_url {
        if !policy.allows_url(url) {
            return false;
        }
    }
    true
}

/// Sanitizes `suggested_filename` and resolves a unique, non-existing file path
/// strictly inside `download_dir`, creating `download_dir` if necessary.
///
/// Treats existing files, broken/dangling symlinks (`symlink_metadata().is_ok()`),
/// and paths currently reserved by in-flight downloads as occupied.
pub(crate) fn resolve_unique_download_path(
    download_dir: &Path,
    suggested_filename: &str,
    reserved: &HashSet<PathBuf>,
) -> Result<(String, PathBuf), BrowserError> {
    std::fs::create_dir_all(download_dir).map_err(|_| BrowserError::EngineError {
        detail: "failed to create download directory".to_owned(),
    })?;

    let base_name = sanitize_filename(suggested_filename);
    let (stem, ext) = split_stem_ext(&base_name);

    let first = download_dir.join(&base_name);
    if is_path_available(download_dir, &first, reserved) {
        return Ok((base_name, first));
    }

    for counter in 1..=MAX_COLLISION_ATTEMPTS {
        let candidate_name = if ext.is_empty() {
            format!("{stem} ({counter})")
        } else {
            format!("{stem} ({counter}).{ext}")
        };
        let candidate_path = download_dir.join(&candidate_name);
        if is_path_available(download_dir, &candidate_path, reserved) {
            return Ok((candidate_name, candidate_path));
        }
    }

    Err(BrowserError::ResourceLimit {
        limit: "download_filename_collisions".to_owned(),
    })
}

fn is_path_available(dir: &Path, candidate: &Path, reserved: &HashSet<PathBuf>) -> bool {
    is_direct_child(dir, candidate)
        && !reserved.contains(candidate)
        && candidate.symlink_metadata().is_err()
}

fn split_stem_ext(filename: &str) -> (&str, &str) {
    match filename.rfind('.') {
        Some(idx) if idx > 0 && idx + 1 < filename.len() => {
            (&filename[..idx], &filename[idx + 1..])
        }
        _ => (filename, ""),
    }
}

fn is_direct_child(dir: &Path, candidate: &Path) -> bool {
    if candidate.parent() != Some(dir) {
        return false;
    }
    let Ok(rel) = candidate.strip_prefix(dir) else {
        return false;
    };
    let mut comps = rel.components();
    matches!(comps.next(), Some(Component::Normal(_))) && comps.next().is_none()
}

/// Bounded in-memory store of recent downloads owned by `WryBackend`.
#[derive(Default, Debug)]
pub(crate) struct DownloadStore {
    entries: VecDeque<DownloadInfo>,
}

impl DownloadStore {
    pub(crate) fn upsert(&mut self, info: DownloadInfo) {
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|e| e.download_id == info.download_id)
        {
            *existing = info;
            return;
        }
        if self.entries.len() >= MAX_TRACKED_DOWNLOADS {
            self.entries.pop_front();
        }
        self.entries.push_back(info);
    }

    pub(crate) fn list(&self) -> Vec<DownloadInfo> {
        self.entries.iter().cloned().collect()
    }

    pub(crate) fn get_mut(&mut self, id: DownloadId) -> Option<&mut DownloadInfo> {
        self.entries.iter_mut().find(|e| e.download_id == id)
    }
}

impl WryBackend {
    pub(crate) fn handle_download_updated(&mut self, download: DownloadInfo) {
        self.downloads.upsert(download);
    }

    pub(crate) fn list_downloads(&mut self) -> Result<Vec<DownloadInfo>, BrowserError> {
        if !self.download_policy.is_allowed() {
            return Err(BrowserError::PermissionDenied {
                action: "page_downloads".to_owned(),
            });
        }
        let mut list = self.downloads.list();
        for item in &mut list {
            if item.state == DownloadState::InProgress {
                if let Some(bytes) = platform::active_download_bytes(item.download_id) {
                    item.bytes_received = bytes;
                    if let Some(stored) = self.downloads.get_mut(item.download_id) {
                        stored.bytes_received = bytes;
                    }
                }
            }
        }
        Ok(list)
    }

    pub(crate) fn cancel_download(
        &mut self,
        download_id: DownloadId,
    ) -> Result<DownloadInfo, BrowserError> {
        if !self.download_policy.is_allowed() {
            return Err(BrowserError::PermissionDenied {
                action: "page_downloads".to_owned(),
            });
        }
        let entry =
            self.downloads
                .get_mut(download_id)
                .ok_or_else(|| BrowserError::InvalidArgument {
                    message: format!("download not found: {download_id}"),
                })?;
        match entry.state {
            DownloadState::InProgress => {
                let _ = platform::cancel_native_download(download_id);
                entry.state = DownloadState::Cancelled;
                entry.path = None;
                Ok(entry.clone())
            }
            DownloadState::Cancelled => Ok(entry.clone()),
            DownloadState::Completed | DownloadState::Failed => {
                Err(BrowserError::InvalidArgument {
                    message: format!("download {download_id} is already {}", entry.state),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use browser_domain::DownloadPolicy;

    use super::*;

    #[test]
    fn resolve_unique_download_path_prevents_traversal_and_handles_collisions() {
        let dir = std::env::temp_dir().join(format!("brwsr-dl-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let empty = HashSet::new();

        let (name1, path1) =
            resolve_unique_download_path(&dir, "../../etc/report.pdf", &empty).unwrap();
        assert_eq!(name1, "report.pdf");
        assert_eq!(path1.parent(), Some(dir.as_path()));
        std::fs::write(&path1, b"first").unwrap();

        let (name2, path2) = resolve_unique_download_path(&dir, "report.pdf", &empty).unwrap();
        assert_eq!(name2, "report (1).pdf");
        assert_eq!(path2.parent(), Some(dir.as_path()));
        assert_ne!(path1, path2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_unique_download_path_avoids_reserved_inflight_collisions() {
        let dir = std::env::temp_dir().join(format!("brwsr-dl-reserved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut reserved = HashSet::new();

        let (name1, path1) = resolve_unique_download_path(&dir, "report.pdf", &reserved).unwrap();
        assert_eq!(name1, "report.pdf");
        reserved.insert(path1.clone());

        let (name2, path2) = resolve_unique_download_path(&dir, "report.pdf", &reserved).unwrap();
        assert_eq!(name2, "report (1).pdf");
        assert_ne!(path1, path2);
        reserved.insert(path2.clone());

        let (name3, path3) = resolve_unique_download_path(&dir, "report.pdf", &reserved).unwrap();
        assert_eq!(name3, "report (2).pdf");
        assert_ne!(path2, path3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn resolve_unique_download_path_treats_dangling_symlink_as_occupied() {
        let dir = std::env::temp_dir().join(format!("brwsr-dl-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let dangling = dir.join("report.pdf");
        std::os::unix::fs::symlink("/nonexistent/target/outside", &dangling).unwrap();
        assert!(
            !dangling.exists(),
            "dangling symlink reports exists()==false"
        );

        let empty = HashSet::new();
        let (name, path) = resolve_unique_download_path(&dir, "report.pdf", &empty).unwrap();
        assert_eq!(name, "report (1).pdf");
        assert_ne!(path, dangling);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_urls_allowed_blocks_redirect_to_disallowed_host_and_fails_closed() {
        let policy = DownloadPolicy::AllowHosts(vec!["trusted.example".to_owned()]);

        // Allowlisted host redirecting to disallowed host must be denied.
        assert!(!download_urls_allowed(
            &policy,
            Some("https://trusted.example/download"),
            Some("https://evil.other/payload.bin"),
        ));

        // Disallowed original host redirecting to allowlisted host must be denied.
        assert!(!download_urls_allowed(
            &policy,
            Some("https://evil.other/start"),
            Some("https://trusted.example/file.bin"),
        ));

        // Both on allowlisted host / subdomain -> allowed.
        assert!(download_urls_allowed(
            &policy,
            Some("https://trusted.example/download"),
            Some("https://cdn.trusted.example/file.bin"),
        ));

        // Only response URL present on allowlisted host -> allowed.
        assert!(download_urls_allowed(
            &policy,
            None,
            Some("https://trusted.example/file.bin"),
        ));

        // Neither URL present -> fail closed.
        assert!(!download_urls_allowed(&policy, None, None));
        assert!(!download_urls_allowed(&DownloadPolicy::Allow, None, None));

        // Deny policy rejects even valid URLs.
        assert!(!download_urls_allowed(
            &DownloadPolicy::Deny,
            Some("https://trusted.example/file.bin"),
            Some("https://trusted.example/file.bin"),
        ));
    }
}
