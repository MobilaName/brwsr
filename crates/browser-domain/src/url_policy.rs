//! URL navigation policy (SECURITY.md §4).
//!
//! [`UrlPolicy`] validates agent-supplied URLs at the domain boundary.
//! Default policy: `http` and `https` on any host and port are allowed;
//! `file:`, `javascript:`, `data:`, and custom schemes are rejected.
//! `file:` can be explicitly enabled via the `allow_file` flag for local
//! fixture workflows, and is off by default.

use url::Url;

use crate::error::BrowserError;

/// Policy deciding which URLs a navigation request may target.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct UrlPolicy {
    /// When `true`, `file:` URLs are allowed. Default: `false`.
    pub allow_file: bool,
}

impl UrlPolicy {
    /// The default policy: http/https only, `file:` denied.
    pub const fn new() -> Self {
        Self { allow_file: false }
    }

    /// Returns a copy of this policy with `file:` navigation enabled.
    pub const fn with_allow_file(self) -> Self {
        Self { allow_file: true }
    }

    /// Validates `input` and returns the parsed URL if the policy allows it.
    ///
    /// Empty or unparseable input, and any scheme other than the allowed
    /// set, return a typed [`BrowserError::InvalidArgument`] (the scheme
    /// name is echoed for actionable diagnostics; schemes are not secret).
    pub fn validate(&self, input: &str) -> Result<Url, BrowserError> {
        let trimmed = input.trim();
        let reject = |message: String| BrowserError::InvalidArgument { message };

        if trimmed.is_empty() {
            return Err(reject("url must not be empty".to_owned()));
        }

        let parsed =
            Url::parse(trimmed).map_err(|_| reject(format!("url is not valid: {input}")))?;

        match parsed.scheme() {
            "http" | "https" => Ok(parsed),
            "file" if self.allow_file => Ok(parsed),
            "file" => Err(reject(
                "file scheme is not allowed by the url policy".to_owned(),
            )),
            other => Err(reject(format!(
                "url scheme {other:?} is not allowed by the url policy"
            ))),
        }
    }
}

impl Default for UrlPolicy {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> UrlPolicy {
        UrlPolicy::default()
    }

    #[test]
    fn default_policy_is_http_https_only() {
        assert!(!policy().allow_file);
        assert_eq!(policy(), UrlPolicy::new());
    }

    #[test]
    fn accepts_http_and_https_on_any_host_and_port() {
        for url in [
            "http://example.com/",
            "https://example.com/",
            "https://example.com/path?query=1#frag",
            "http://localhost:8080/",
            "https://127.0.0.1:43127/mcp",
            "http://user:pass@example.com/", // credentials are a host detail, not a scheme
            "http://sub.domain.example.co.uk/a/b/c",
        ] {
            let validated = policy().validate(url).expect("should be allowed");
            assert_eq!(validated.as_str(), url, "parsed URL must round-trip");
        }
        // Default ports are normalized away by `Url`; scheme and host must
        // still match the input.
        let canonical = policy()
            .validate("https://example.com:443/")
            .expect("default https port allowed");
        assert_eq!(canonical.scheme(), "https");
        assert_eq!(canonical.host_str(), Some("example.com"));
    }

    #[test]
    fn rejects_file_javascript_data_and_custom_schemes_by_default() {
        for url in [
            "file:///etc/passwd",
            "file://localhost/tmp/fixture.html",
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "about:blank",
            "chrome://settings",
            "ftp://example.com/file",
            "mailto:someone@example.com",
            "ws://example.com/socket",
            "agentbrowser://internal",
        ] {
            let err = policy().validate(url).expect_err("should be rejected");
            assert_eq!(err.error_code(), "INVALID_ARGUMENT", "{url}: {err}");
        }
    }

    #[test]
    fn allow_file_flag_permits_file_urls() {
        let allowing = policy().with_allow_file();
        let validated = allowing.validate("file:///tmp/fixture.html");
        assert!(
            validated.is_ok(),
            "file must be allowed with the flag: {:?}",
            validated.err()
        );
        // The flag is scoped: javascript and data stay rejected even with
        // allow_file, and the original policy object is unchanged.
        assert!(allowing.validate("javascript:alert(1)").is_err());
        assert!(allowing.validate("data:text/plain,x").is_err());
        assert!(
            !policy().allow_file,
            "with_allow_file must not mutate the source"
        );
    }

    #[test]
    fn file_denied_by_default_even_when_the_flag_exists() {
        // SECURITY.md §4: local file URLs are denied unless explicitly enabled.
        for url in ["file:///etc/hosts", "file://var/log/system.log"] {
            assert!(
                policy().validate(url).is_err(),
                "file must be denied by default: {url}"
            );
        }
    }

    #[test]
    fn rejects_empty_and_whitespace_input() {
        for bad in ["", "   ", "\t\n "] {
            let err = policy().validate(bad).expect_err("must fail");
            assert_eq!(err.error_code(), "INVALID_ARGUMENT");
            assert!(err.to_string().contains("empty"));
        }
    }

    #[test]
    fn rejects_garbage_input() {
        for bad in [
            "not a url",
            "http//missing-colon.example.com/",
            "://example.com",
            "https://",
            "example.com/no-scheme",
            "\u{7f}control chars",
        ] {
            let err = policy().validate(bad).expect_err("must fail");
            assert_eq!(err.error_code(), "INVALID_ARGUMENT", "{bad:?}: {err}");
        }
    }

    #[test]
    fn scheme_is_case_insensitive_but_still_validated() {
        // `Url::parse` lowercases schemes; HTTP/HTTPS in any case is fine,
        // and mixed-case FILE is still the file scheme and still denied.
        assert!(policy().validate("HTTPS://EXAMPLE.COM/").is_ok());
        assert!(policy().validate("Http://example.com/").is_ok());
        assert!(policy().validate("FILE:///tmp/x").is_err());
        assert!(policy().with_allow_file().validate("FILE:///tmp/x").is_ok());
    }

    #[test]
    fn rejection_message_names_the_scheme() {
        let err = policy()
            .validate("javascript:alert(1)")
            .expect_err("must fail");
        assert!(err.to_string().contains("javascript"), "{err}");
        let err = policy()
            .validate("file:///etc/passwd")
            .expect_err("must fail");
        assert!(err.to_string().contains("file"), "{err}");
    }
}
