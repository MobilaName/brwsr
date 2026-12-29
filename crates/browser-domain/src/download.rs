//! Managed download domain types, permission policy, and filename sanitization.

use std::fmt;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::ids::{DownloadId, TabId};

/// Fallback filename used when a suggested filename is empty or reduces to nothing
/// after sanitization.
pub const DEFAULT_DOWNLOAD_FILENAME: &str = "download";

/// Maximum UTF-8 byte length allowed for a sanitized download filename.
pub const MAX_DOWNLOAD_FILENAME_LEN: usize = 200;

/// Lifecycle state of a managed browser download.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    /// Download is currently transferring.
    InProgress,
    /// Download finished and the file is available at `path`.
    Completed,
    /// Download failed due to a network, I/O, or engine error.
    Failed,
    /// Download was cancelled by the user, agent, or permission policy.
    Cancelled,
}

impl DownloadState {
    /// Returns the stable wire name for this download state.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Returns `true` when the download will no longer make progress.
    pub const fn is_terminal(self) -> bool {
        !matches!(self, Self::InProgress)
    }
}

impl fmt::Display for DownloadState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// User permission policy governing managed browser downloads (`SECURITY.md` §4).
#[derive(Clone, PartialEq, Eq, Default, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadPolicy {
    /// Deny all downloads (`PERMISSION_DENIED` on `page_downloads` and cancelled in WebView).
    #[default]
    Deny,
    /// Allow downloads into the configured download directory.
    Allow,
    /// Allow downloads only from HTTP/HTTPS hosts matching the explicit allowlist
    /// (exact host or subdomain match, case-insensitive).
    AllowHosts(Vec<String>),
}

impl DownloadPolicy {
    /// Whether `page_downloads` management is permitted under this policy.
    pub fn is_allowed(&self) -> bool {
        !matches!(self, Self::Deny)
    }

    /// Whether a download initiated from `source_url` is permitted by this policy.
    pub fn allows_url(&self, source_url: &str) -> bool {
        match self {
            Self::Deny => false,
            Self::Allow => true,
            Self::AllowHosts(allowed_hosts) => {
                let Ok(parsed) = Url::parse(source_url) else {
                    return false;
                };
                if !matches!(parsed.scheme(), "http" | "https") {
                    return false;
                }
                let Some(host) = parsed.host_str() else {
                    return false;
                };
                let host_lower = host.to_ascii_lowercase();
                allowed_hosts
                    .iter()
                    .any(|pattern| host_matches_pattern(&host_lower, pattern))
            }
        }
    }
}

fn host_matches_pattern(host_lower: &str, pattern: &str) -> bool {
    let normalized = pattern.trim().trim_start_matches('.').to_ascii_lowercase();
    if normalized.is_empty() {
        return false;
    }
    host_lower == normalized
        || host_lower
            .strip_suffix(&normalized)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

/// Observable metadata and progress snapshot for a managed download.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DownloadInfo {
    /// Opaque download identifier (`dl_...`).
    pub download_id: DownloadId,
    /// Tab that initiated the download, if known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<TabId>,
    /// Sanitized basename written inside the configured download directory.
    pub filename: String,
    /// MIME type reported by the response, if available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Current download lifecycle state.
    pub state: DownloadState,
    /// Bytes received so far (or final file size on completion).
    pub bytes_received: u64,
    /// Destination file path on disk (present only when `state == DownloadState::Completed`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// Sanitizes an untrusted suggested download filename into a safe single-segment
/// basename preventing path traversal, hidden dotfiles, control characters,
/// reserved OS device names, and unbounded lengths.
#[must_use]
pub fn sanitize_filename(suggested: &str) -> String {
    let raw_segment = suggested
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or_default();

    let mut cleaned = String::with_capacity(raw_segment.len());
    for ch in raw_segment.chars() {
        if ch.is_control() {
            continue;
        }
        if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }

    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        return DEFAULT_DOWNLOAD_FILENAME.to_owned();
    }

    let guarded = if is_windows_reserved_name(trimmed) {
        format!("_{trimmed}")
    } else {
        trimmed.to_owned()
    };

    bound_filename_len(&guarded, MAX_DOWNLOAD_FILENAME_LEN)
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn bound_filename_len(name: &str, max_bytes: usize) -> String {
    if name.len() <= max_bytes {
        return name.to_owned();
    }
    if let Some(dot_idx) = name.rfind('.') {
        let ext = &name[dot_idx..];
        if ext.len() > 1 && ext.len() < max_bytes {
            let stem_budget = max_bytes - ext.len();
            let stem = truncate_utf8(&name[..dot_idx], stem_budget).trim_end_matches('.');
            if !stem.is_empty() {
                return format!("{stem}{ext}");
            }
        }
    }
    let truncated = truncate_utf8(name, max_bytes).trim_matches('.');
    if truncated.is_empty() {
        DEFAULT_DOWNLOAD_FILENAME.to_owned()
    } else {
        truncated.to_owned()
    }
}

fn truncate_utf8(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DeterministicRandom;

    #[test]
    fn download_id_parses_and_rejects_other_prefixes() {
        let mut rng = DeterministicRandom::new(11);
        let id = DownloadId::generate(&mut rng);
        assert!(id.as_str().starts_with("dl_"));
        assert_eq!(DownloadId::parse(id.as_str()).unwrap(), id);
        assert!(DownloadId::parse("tab_0123456789abcdef").is_err());
    }

    #[test]
    fn download_state_serializes_expected_wire_names() {
        assert_eq!(
            serde_json::to_string(&DownloadState::InProgress).unwrap(),
            "\"in_progress\""
        );
        assert_eq!(
            serde_json::to_string(&DownloadState::Completed).unwrap(),
            "\"completed\""
        );
        assert_eq!(
            serde_json::to_string(&DownloadState::Failed).unwrap(),
            "\"failed\""
        );
        assert_eq!(
            serde_json::to_string(&DownloadState::Cancelled).unwrap(),
            "\"cancelled\""
        );
        assert!(!DownloadState::InProgress.is_terminal());
        assert!(DownloadState::Completed.is_terminal());
        assert!(DownloadState::Failed.is_terminal());
        assert!(DownloadState::Cancelled.is_terminal());
    }

    #[test]
    fn sanitize_filename_strips_unix_and_windows_path_traversal() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("..\\..\\Windows\\evil.exe"), "evil.exe");
        assert_eq!(sanitize_filename("/var/tmp/report.pdf"), "report.pdf");
        assert_eq!(sanitize_filename("C:\\Users\\alice\\data.csv"), "data.csv");
        assert_eq!(sanitize_filename(".."), DEFAULT_DOWNLOAD_FILENAME);
        assert_eq!(sanitize_filename("."), DEFAULT_DOWNLOAD_FILENAME);
        assert_eq!(sanitize_filename("../../../"), DEFAULT_DOWNLOAD_FILENAME);
    }

    #[test]
    fn sanitize_filename_removes_control_chars_hazards_and_leading_dots() {
        assert_eq!(sanitize_filename(".bashrc"), "bashrc");
        assert_eq!(sanitize_filename("...secret.txt"), "secret.txt");
        assert_eq!(sanitize_filename("hello\0world.txt"), "helloworld.txt");
        assert_eq!(
            sanitize_filename("a<b>c:d\"e|f?g*h.txt"),
            "a_b_c_d_e_f_g_h.txt"
        );
        assert_eq!(sanitize_filename("   "), DEFAULT_DOWNLOAD_FILENAME);
        assert_eq!(sanitize_filename(""), DEFAULT_DOWNLOAD_FILENAME);
    }

    #[test]
    fn sanitize_filename_guards_windows_reserved_device_names() {
        assert_eq!(sanitize_filename("CON"), "_CON");
        assert_eq!(sanitize_filename("nul.txt"), "_nul.txt");
        assert_eq!(sanitize_filename("Com1.log"), "_Com1.log");
        assert_eq!(sanitize_filename("LPT9"), "_LPT9");
        assert_eq!(sanitize_filename("console.txt"), "console.txt");
    }

    #[test]
    fn sanitize_filename_bounds_length_while_preserving_extension() {
        let long = format!("{}.tar.gz", "a".repeat(300));
        let sanitized = sanitize_filename(&long);
        assert!(sanitized.len() <= MAX_DOWNLOAD_FILENAME_LEN);
        assert!(sanitized.ends_with(".gz"));
        assert!(sanitized.is_char_boundary(sanitized.len()));
    }

    #[test]
    fn download_policy_enforces_deny_allow_and_host_allowlist() {
        assert!(!DownloadPolicy::Deny.is_allowed());
        assert!(!DownloadPolicy::Deny.allows_url("https://example.com/file.pdf"));

        assert!(DownloadPolicy::Allow.is_allowed());
        assert!(DownloadPolicy::Allow.allows_url("https://example.com/file.pdf"));
        assert!(DownloadPolicy::Allow.allows_url("http://127.0.0.1:8080/a.txt"));

        let policy = DownloadPolicy::AllowHosts(vec!["example.com".to_owned()]);
        assert!(policy.is_allowed());
        assert!(policy.allows_url("https://example.com/file.pdf"));
        assert!(policy.allows_url("https://cdn.example.com/file.pdf"));
        assert!(policy.allows_url("HTTP://EXAMPLE.COM/file.pdf"));
        assert!(!policy.allows_url("https://evil-example.com/file.pdf"));
        assert!(!policy.allows_url("https://other.org/file.pdf"));
        assert!(!policy.allows_url("file:///etc/passwd"));
        assert!(!policy.allows_url("not a url"));
    }

    #[test]
    fn download_info_omits_path_when_not_completed() {
        let mut rng = DeterministicRandom::new(3);
        let info = DownloadInfo {
            download_id: DownloadId::generate(&mut rng),
            tab_id: None,
            filename: "report.pdf".to_owned(),
            mime_type: Some("application/pdf".to_owned()),
            state: DownloadState::InProgress,
            bytes_received: 512,
            path: None,
        };
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["state"], "in_progress");
        assert_eq!(json["filename"], "report.pdf");
        assert_eq!(json["mime_type"], "application/pdf");
        assert_eq!(json["bytes_received"], 512);
        assert!(json.get("path").is_none());
    }
}
