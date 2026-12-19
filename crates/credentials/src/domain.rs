//! Domain matching and https-only origin checks.

use url::Url;

/// Why a tab URL cannot be used for credential autofill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OriginError {
    /// The URL could not be parsed or has no host.
    #[error("url is not a valid origin")]
    Invalid,
    /// The URL is not `https`.
    #[error("origin is not https")]
    Insecure,
}

/// Returns `true` when `host` equals `entry_domain` or is a subdomain of it
/// (case-insensitive). Look-alikes such as `evilexample.com` never match.
pub fn host_matches(entry_domain: &str, host: &str) -> bool {
    let domain = entry_domain
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if domain.is_empty() || host.is_empty() {
        return false;
    }
    host == domain
        || host
            .strip_suffix(&domain)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

/// Parses `tab_url` and returns its lowercase host if the scheme is `https`.
pub fn https_host(tab_url: &str) -> Result<String, OriginError> {
    let url = Url::parse(tab_url).map_err(|_| OriginError::Invalid)?;
    if url.scheme() != "https" {
        return Err(OriginError::Insecure);
    }
    url.host_str()
        .map(str::to_ascii_lowercase)
        .ok_or(OriginError::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_matches_exact_and_subdomain_only() {
        assert!(host_matches("example.com", "example.com"));
        assert!(host_matches("example.com", "login.example.com"));
        assert!(host_matches("Example.com", "LOGIN.example.COM"));
        assert!(host_matches("example.com", "a.b.example.com"));
        assert!(!host_matches("example.com", "evilexample.com"));
        assert!(!host_matches("example.com", "example.com.evil.io"));
        assert!(!host_matches("example.com", "com"));
        assert!(!host_matches("", "example.com"));
        assert!(!host_matches("example.com", ""));
    }

    #[test]
    fn https_host_returns_host_for_https_only() {
        assert_eq!(
            https_host("https://Login.Example.com/a?b=1").unwrap(),
            "login.example.com"
        );
        assert_eq!(
            https_host("https://example.com:8443/").unwrap(),
            "example.com"
        );
        assert_eq!(
            https_host("http://example.com/"),
            Err(OriginError::Insecure)
        );
        assert_eq!(https_host("file:///etc/passwd"), Err(OriginError::Insecure));
        assert_eq!(https_host("about:blank"), Err(OriginError::Insecure));
        assert_eq!(https_host("not a url"), Err(OriginError::Invalid));
    }
}
