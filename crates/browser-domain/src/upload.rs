//! Permission-gated file upload policy and canonical path validation (`SECURITY.md` §4).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::BrowserError;

/// Maximum number of file paths allowed in a single `page_upload_file` call.
pub const MAX_UPLOAD_FILES: usize = 10;

/// Maximum size in bytes allowed for any single uploaded file (25 MiB).
pub const MAX_UPLOAD_FILE_BYTES: u64 = 25 * 1024 * 1024;

/// Maximum combined size in bytes allowed across all files in a single upload (50 MiB).
pub const MAX_UPLOAD_TOTAL_BYTES: u64 = 50 * 1024 * 1024;

/// Human-approval callback invoked when [`UploadPolicy::prompt_if_outside`] is enabled
/// and one or more requested files lie outside configured allowed directories.
///
/// Receives the canonicalized paths that require explicit user confirmation and returns
/// `true` only if the user explicitly approves the upload.
pub type UploadApprover = Arc<dyn Fn(&[PathBuf]) -> bool + Send + Sync>;

/// User permission policy governing `page_upload_file` (`SECURITY.md` §4).
///
/// Defaults to denying all uploads (`allowed_dirs` empty, `prompt_if_outside: false`).
#[derive(Clone, PartialEq, Eq, Default, Debug, Serialize, Deserialize)]
pub struct UploadPolicy {
    /// Directories from which files may be uploaded without an interactive prompt.
    pub allowed_dirs: Vec<PathBuf>,
    /// When `true`, files outside `allowed_dirs` trigger an explicit human approval prompt
    /// rather than immediate denial. Without a configured approver or if declined, returns
    /// [`BrowserError::PermissionDenied`].
    pub prompt_if_outside: bool,
}

impl UploadPolicy {
    /// Denies all file uploads (`PERMISSION_DENIED`).
    #[must_use]
    pub fn deny() -> Self {
        Self::default()
    }

    /// Allows uploads strictly from files inside `allowed_dirs` (rejecting all others).
    #[must_use]
    pub fn allow_dirs(allowed_dirs: Vec<PathBuf>) -> Self {
        Self {
            allowed_dirs,
            prompt_if_outside: false,
        }
    }

    /// Requires explicit per-request human confirmation for every upload.
    #[must_use]
    pub fn prompt() -> Self {
        Self {
            allowed_dirs: Vec::new(),
            prompt_if_outside: true,
        }
    }

    /// Allows files inside `allowed_dirs` automatically and prompts for explicit
    /// human confirmation for any file outside those directories.
    #[must_use]
    pub fn allow_dirs_or_prompt(allowed_dirs: Vec<PathBuf>) -> Self {
        Self {
            allowed_dirs,
            prompt_if_outside: true,
        }
    }

    /// Validates, canonicalizes, and authorizes `raw_paths` against this policy.
    ///
    /// Error messages never include raw or canonical filesystem paths.
    pub fn resolve_and_authorize(
        &self,
        raw_paths: &[String],
        approver: Option<&UploadApprover>,
    ) -> Result<Vec<PathBuf>, BrowserError> {
        validate_upload_paths(raw_paths)?;

        if self.allowed_dirs.is_empty() && !self.prompt_if_outside {
            return Err(permission_denied());
        }

        let canonical_roots = canonicalize_allowed_roots(&self.allowed_dirs);
        let mut resolved = Vec::with_capacity(raw_paths.len());
        let mut outside = Vec::new();
        let mut total_bytes: u64 = 0;

        for raw in raw_paths {
            let (canon, size, inside) =
                canonicalize_and_stat_file(raw, &canonical_roots, self.prompt_if_outside)?;
            total_bytes = check_upload_size(size, total_bytes)?;
            if !inside {
                outside.push(canon.clone());
            }
            resolved.push(canon);
        }

        if !outside.is_empty() {
            authorize_outside_paths(self.prompt_if_outside, &outside, approver)?;
        }

        Ok(resolved)
    }
}

fn permission_denied() -> BrowserError {
    BrowserError::PermissionDenied {
        action: "page_upload_file".to_owned(),
    }
}

/// Validates the raw upload path list count (`1..=10`) and rejects empty or NUL-containing entries.
pub fn validate_upload_paths(raw_paths: &[String]) -> Result<(), BrowserError> {
    if raw_paths.is_empty() || raw_paths.len() > MAX_UPLOAD_FILES {
        return Err(BrowserError::InvalidArgument {
            message: format!("paths must contain between 1 and {MAX_UPLOAD_FILES} entries"),
        });
    }
    for raw in raw_paths {
        if raw.trim().is_empty() || raw.contains('\0') {
            return Err(BrowserError::InvalidArgument {
                message: "upload path must be a non-empty string without NUL bytes".to_owned(),
            });
        }
    }
    Ok(())
}

fn canonicalize_allowed_roots(dirs: &[PathBuf]) -> Vec<PathBuf> {
    dirs.iter()
        .filter_map(|dir| std::fs::canonicalize(dir).ok())
        .filter(|dir| dir.is_dir())
        .collect()
}

fn canonicalize_and_stat_file(
    raw: &str,
    canonical_roots: &[PathBuf],
    prompt_if_outside: bool,
) -> Result<(PathBuf, u64, bool), BrowserError> {
    let raw_path = Path::new(raw);
    let has_parent_dir = raw_path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir));

    let canon = std::fs::canonicalize(raw_path).map_err(|_| {
        let parent_inside_allowed = !has_parent_dir
            && raw_path
                .parent()
                .and_then(|p| std::fs::canonicalize(p).ok())
                .is_some_and(|p| canonical_roots.iter().any(|root| p.starts_with(root)));
        if parent_inside_allowed {
            BrowserError::InvalidArgument {
                message: "upload file does not exist or is not readable".to_owned(),
            }
        } else {
            permission_denied()
        }
    })?;

    let inside = canonical_roots.iter().any(|root| canon.starts_with(root));
    if !inside && !prompt_if_outside {
        return Err(permission_denied());
    }

    let meta = std::fs::metadata(&canon).map_err(|_| BrowserError::InvalidArgument {
        message: "upload file metadata is not readable".to_owned(),
    })?;
    if !meta.is_file() {
        return Err(BrowserError::InvalidArgument {
            message: "upload path must refer to a regular file".to_owned(),
        });
    }
    Ok((canon, meta.len(), inside))
}

fn check_upload_size(file_bytes: u64, running_total: u64) -> Result<u64, BrowserError> {
    if file_bytes > MAX_UPLOAD_FILE_BYTES {
        return Err(BrowserError::ResourceLimit {
            limit: format!("upload file exceeds {MAX_UPLOAD_FILE_BYTES} bytes"),
        });
    }
    let next_total = running_total.saturating_add(file_bytes);
    if next_total > MAX_UPLOAD_TOTAL_BYTES {
        return Err(BrowserError::ResourceLimit {
            limit: format!("combined upload exceeds {MAX_UPLOAD_TOTAL_BYTES} bytes"),
        });
    }
    Ok(next_total)
}

fn authorize_outside_paths(
    prompt_if_outside: bool,
    outside: &[PathBuf],
    approver: Option<&UploadApprover>,
) -> Result<(), BrowserError> {
    if !prompt_if_outside {
        return Err(permission_denied());
    }
    match approver {
        Some(approve) if approve(outside) => Ok(()),
        _ => Err(permission_denied()),
    }
}

/// Infers a standard MIME type from a file's extension, defaulting to
/// `application/octet-stream`.
#[must_use]
pub fn infer_mime_type(path: &Path) -> &'static str {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return "application/octet-stream";
    };
    match ext.to_ascii_lowercase().as_str() {
        "txt" | "log" | "md" => "text/plain",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "csv" => "text/csv",
        "xml" => "application/xml",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "zip" => "application/zip",
        "gz" | "gzip" => "application/gzip",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn default_policy_denies_all_uploads_without_probing_paths() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("doc.txt");
        fs::write(&file, b"hello").unwrap();

        let err = UploadPolicy::default()
            .resolve_and_authorize(&[file.to_string_lossy().into_owned()], None)
            .unwrap_err();
        assert_eq!(err.error_code(), "PERMISSION_DENIED");
        assert!(!err.to_string().contains("doc.txt"));
    }

    #[test]
    fn rejects_empty_and_over_limit_path_lists() {
        let dir = tempdir().unwrap();
        let policy = UploadPolicy::allow_dirs(vec![dir.path().to_path_buf()]);

        let empty_err = policy.resolve_and_authorize(&[], None).unwrap_err();
        assert_eq!(empty_err.error_code(), "INVALID_ARGUMENT");

        let too_many: Vec<String> = (0..=MAX_UPLOAD_FILES)
            .map(|i| {
                dir.path()
                    .join(format!("f{i}.txt"))
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        let limit_err = policy.resolve_and_authorize(&too_many, None).unwrap_err();
        assert_eq!(limit_err.error_code(), "INVALID_ARGUMENT");
    }

    #[test]
    fn allows_canonical_files_inside_allowed_directory() {
        let dir = tempdir().unwrap();
        let sub = dir.path().join("nested");
        fs::create_dir(&sub).unwrap();
        let f1 = dir.path().join("a.txt");
        let f2 = sub.join("b.png");
        fs::write(&f1, b"alpha").unwrap();
        fs::write(&f2, b"pngdata").unwrap();

        let policy = UploadPolicy::allow_dirs(vec![dir.path().to_path_buf()]);
        let resolved = policy
            .resolve_and_authorize(
                &[
                    f1.to_string_lossy().into_owned(),
                    f2.to_string_lossy().into_owned(),
                ],
                None,
            )
            .unwrap();

        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0], fs::canonicalize(&f1).unwrap());
        assert_eq!(resolved[1], fs::canonicalize(&f2).unwrap());
    }

    #[test]
    fn rejects_path_traversal_escaping_allowed_directory() {
        let root = tempdir().unwrap();
        let allowed = root.path().join("uploads");
        fs::create_dir(&allowed).unwrap();
        let secret = root.path().join("secret.txt");
        fs::write(&secret, b"top-secret").unwrap();

        let traversal = allowed.join("..").join("secret.txt");
        let policy = UploadPolicy::allow_dirs(vec![allowed]);

        let err = policy
            .resolve_and_authorize(&[traversal.to_string_lossy().into_owned()], None)
            .unwrap_err();
        assert_eq!(err.error_code(), "PERMISSION_DENIED");
        assert!(!err.to_string().contains("secret.txt"));
    }

    #[test]
    fn rejects_prefix_sibling_directory_bypass() {
        let root = tempdir().unwrap();
        let allowed = root.path().join("uploads");
        let sibling = root.path().join("uploads_evil");
        fs::create_dir(&allowed).unwrap();
        fs::create_dir(&sibling).unwrap();
        let evil_file = sibling.join("steal.txt");
        fs::write(&evil_file, b"nope").unwrap();

        let policy = UploadPolicy::allow_dirs(vec![allowed]);
        let err = policy
            .resolve_and_authorize(&[evil_file.to_string_lossy().into_owned()], None)
            .unwrap_err();
        assert_eq!(err.error_code(), "PERMISSION_DENIED");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escaping_allowed_directory() {
        use std::os::unix::fs::symlink;

        let root = tempdir().unwrap();
        let allowed = root.path().join("uploads");
        fs::create_dir(&allowed).unwrap();
        let outside = root.path().join("outside.txt");
        fs::write(&outside, b"outside-secret").unwrap();

        let link = allowed.join("escape_link.txt");
        symlink(&outside, &link).unwrap();

        let policy = UploadPolicy::allow_dirs(vec![allowed]);
        let err = policy
            .resolve_and_authorize(&[link.to_string_lossy().into_owned()], None)
            .unwrap_err();
        assert_eq!(err.error_code(), "PERMISSION_DENIED");
        assert!(!err.to_string().contains("outside.txt"));
    }

    #[test]
    fn rejects_nonexistent_out_of_root_path_with_permission_denied_no_oracle() {
        let root = tempdir().unwrap();
        let allowed = root.path().join("uploads");
        fs::create_dir(&allowed).unwrap();
        let policy = UploadPolicy::allow_dirs(vec![allowed.clone()]);

        // Nonexistent path outside allowed_dirs returns PERMISSION_DENIED (same as existing out-of-root)
        let outside_missing = root.path().join("does-not-exist.txt");
        let outside_err = policy
            .resolve_and_authorize(&[outside_missing.to_string_lossy().into_owned()], None)
            .unwrap_err();
        assert_eq!(outside_err.error_code(), "PERMISSION_DENIED");

        // Existing directory outside allowed_dirs returns PERMISSION_DENIED (no directory oracle)
        let outside_dir = root.path().join("other_dir");
        fs::create_dir(&outside_dir).unwrap();
        let outside_dir_err = policy
            .resolve_and_authorize(&[outside_dir.to_string_lossy().into_owned()], None)
            .unwrap_err();
        assert_eq!(outside_dir_err.error_code(), "PERMISSION_DENIED");

        // Nonexistent path inside allowed_dirs returns INVALID_ARGUMENT
        let inside_missing = allowed.join("typo.txt");
        let inside_err = policy
            .resolve_and_authorize(&[inside_missing.to_string_lossy().into_owned()], None)
            .unwrap_err();
        assert_eq!(inside_err.error_code(), "INVALID_ARGUMENT");
    }

    #[test]
    fn rejects_directory_path_as_invalid_argument() {
        let root = tempdir().unwrap();
        let sub = root.path().join("subdir");
        fs::create_dir(&sub).unwrap();

        let policy = UploadPolicy::allow_dirs(vec![root.path().to_path_buf()]);
        let err = policy
            .resolve_and_authorize(&[sub.to_string_lossy().into_owned()], None)
            .unwrap_err();
        assert_eq!(err.error_code(), "INVALID_ARGUMENT");
    }

    #[test]
    fn prompt_policy_invokes_human_approver_and_respects_decision() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("report.pdf");
        fs::write(&file, b"%PDF-1.4").unwrap();
        let raw = vec![file.to_string_lossy().into_owned()];

        let policy = UploadPolicy::prompt();

        // No approver -> fail closed
        let no_approver_err = policy.resolve_and_authorize(&raw, None).unwrap_err();
        assert_eq!(no_approver_err.error_code(), "PERMISSION_DENIED");

        // Declined -> PERMISSION_DENIED
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_deny = Arc::clone(&calls);
        let deny_cb: UploadApprover = Arc::new(move |_| {
            calls_deny.fetch_add(1, Ordering::SeqCst);
            false
        });
        let denied_err = policy
            .resolve_and_authorize(&raw, Some(&deny_cb))
            .unwrap_err();
        assert_eq!(denied_err.error_code(), "PERMISSION_DENIED");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Approved -> returns canonical path
        let approve_cb: UploadApprover = Arc::new(|paths| paths.len() == 1);
        let approved = policy
            .resolve_and_authorize(&raw, Some(&approve_cb))
            .unwrap();
        assert_eq!(approved, vec![fs::canonicalize(&file).unwrap()]);
    }

    #[test]
    fn infer_mime_type_maps_common_extensions() {
        assert_eq!(infer_mime_type(Path::new("notes.txt")), "text/plain");
        assert_eq!(infer_mime_type(Path::new("photo.PNG")), "image/png");
        assert_eq!(infer_mime_type(Path::new("photo.jpeg")), "image/jpeg");
        assert_eq!(infer_mime_type(Path::new("report.pdf")), "application/pdf");
        assert_eq!(infer_mime_type(Path::new("data.json")), "application/json");
        assert_eq!(infer_mime_type(Path::new("table.csv")), "text/csv");
        assert_eq!(
            infer_mime_type(Path::new("blob.unknown")),
            "application/octet-stream"
        );
    }
}
