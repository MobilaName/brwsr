//! Typed errors for the browser domain.
//!
//! [`BrowserError`] is the single domain error vocabulary: every variant
//! maps 1:1 to one of the thirteen stable MCP error codes from
//! MCP_SPEC.md §5 via [`BrowserError::error_code`].
//!
//! `Display` output is contractually safe for MCP responses: typed context
//! only (IDs, capability names, operation names), never stack traces or
//! filesystem paths.

use crate::capability::Capability;
use crate::ids::{ElementId, TabId};

/// The single domain error type.
///
/// Variants carry typed context instead of source errors or paths, so
/// `Display` output can be surfaced to MCP clients directly. Engines or
/// upper layers that need detail beyond the code log it internally, never
/// in the client-facing message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BrowserError {
    /// An argument failed validation or could not be parsed.
    ///
    /// Invalid opaque IDs map here; the message keeps the rejected input
    /// verbatim (IDs are opaque handles, not credentials).
    #[error("invalid argument: {message}")]
    InvalidArgument {
        /// Human-readable, path-free description of the rejected argument.
        message: String,
    },

    /// The request lacked valid authentication.
    #[error("unauthorized")]
    Unauthorized,

    /// The request `Origin` failed validation.
    #[error("origin rejected: {origin}")]
    OriginRejected {
        /// The rejected origin value, or `null` if absent.
        origin: String,
    },

    /// The referenced tab does not exist.
    #[error("tab not found: {tab_id}")]
    TabNotFound {
        /// The tab that was addressed.
        tab_id: TabId,
    },

    /// The referenced element was not found in the current document.
    #[error("element not found: {element_id} in tab {tab_id}")]
    ElementNotFound {
        /// The tab whose document was searched.
        tab_id: TabId,
        /// The element that was not present.
        element_id: ElementId,
    },

    /// The element ID is bound to an older document revision.
    #[error("stale element: {element_id} in tab {tab_id}")]
    StaleElement {
        /// The tab whose revision moved past the element.
        tab_id: TabId,
        /// The stale element ID.
        element_id: ElementId,
    },

    /// A navigation is already in progress for the tab.
    #[error("navigation in progress: {tab_id}")]
    NavigationInProgress {
        /// The busy tab.
        tab_id: TabId,
    },

    /// A sensitive action was not allowed by the permission policy.
    #[error("permission denied: {action}")]
    PermissionDenied {
        /// The denied action name (an MCP tool name).
        action: String,
    },

    /// The engine does not support the requested capability.
    #[error("unsupported capability: {capability}")]
    UnsupportedCapability {
        /// The capability that was requested.
        capability: Capability,
    },

    /// A bounded wait elapsed before the condition was met.
    #[error("timeout: {operation} exceeded {timeout_ms} ms")]
    Timeout {
        /// The operation that timed out (an MCP tool or engine op name).
        operation: String,
        /// The bounded timeout that elapsed, in milliseconds.
        timeout_ms: u64,
    },

    /// The native engine failed to perform an operation.
    ///
    /// `detail` is engine-provided text and must already be path-free;
    /// adapters sanitize engine diagnostics into this field.
    #[error("engine error: {detail}")]
    EngineError {
        /// Sanitized, path-free engine diagnostic.
        detail: String,
    },

    /// A resource limit (body size, snapshot nodes, registry size) was hit.
    #[error("resource limit: {limit}")]
    ResourceLimit {
        /// Name of the limit that was exceeded.
        limit: String,
    },

    /// The credential vault is locked or uninitialized.
    #[error("vault is locked")]
    VaultLocked,
}

impl BrowserError {
    /// The stable MCP error code for this error (MCP_SPEC.md §5).
    pub const fn error_code(&self) -> &'static str {
        match self {
            Self::InvalidArgument { .. } => "INVALID_ARGUMENT",
            Self::Unauthorized => "UNAUTHORIZED",
            Self::OriginRejected { .. } => "ORIGIN_REJECTED",
            Self::TabNotFound { .. } => "TAB_NOT_FOUND",
            Self::ElementNotFound { .. } => "ELEMENT_NOT_FOUND",
            Self::StaleElement { .. } => "STALE_ELEMENT",
            Self::NavigationInProgress { .. } => "NAVIGATION_IN_PROGRESS",
            Self::PermissionDenied { .. } => "PERMISSION_DENIED",
            Self::UnsupportedCapability { .. } => "UNSUPPORTED_CAPABILITY",
            Self::Timeout { .. } => "TIMEOUT",
            Self::EngineError { .. } => "ENGINE_ERROR",
            Self::ResourceLimit { .. } => "RESOURCE_LIMIT",
            Self::VaultLocked => "VAULT_LOCKED",
        }
    }

    /// Builds an `INVALID_ARGUMENT` error from a rejected opaque ID input.
    ///
    /// The rejected input is quoted verbatim; opaque IDs carry no secret
    /// material (see [`crate::ids`]).
    pub(crate) fn invalid_id(value: &str) -> Self {
        Self::InvalidArgument {
            message: format!("invalid domain id: {value}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab() -> TabId {
        TabId::parse("tab_0123456789abcdef").expect("valid tab literal")
    }

    fn el() -> ElementId {
        ElementId::parse("el_ffffffffffffffff").expect("valid element literal")
    }

    /// One instance per variant, with slash-free context samples so the
    /// no-path Display test checks our own format strings.
    fn samples() -> Vec<BrowserError> {
        vec![
            BrowserError::InvalidArgument {
                message: "invalid domain id: tab_nothex".to_owned(),
            },
            BrowserError::Unauthorized,
            BrowserError::OriginRejected {
                origin: "null".to_owned(),
            },
            BrowserError::TabNotFound { tab_id: tab() },
            BrowserError::ElementNotFound {
                tab_id: tab(),
                element_id: el(),
            },
            BrowserError::StaleElement {
                tab_id: tab(),
                element_id: el(),
            },
            BrowserError::NavigationInProgress { tab_id: tab() },
            BrowserError::PermissionDenied {
                action: "page_screenshot".to_owned(),
            },
            BrowserError::UnsupportedCapability {
                capability: Capability::Cookies,
            },
            BrowserError::Timeout {
                operation: "page_wait".to_owned(),
                timeout_ms: 10_000,
            },
            BrowserError::EngineError {
                detail: "webview render process terminated".to_owned(),
            },
            BrowserError::ResourceLimit {
                limit: "max snapshot elements".to_owned(),
            },
            BrowserError::VaultLocked,
        ]
    }

    /// Independent source of truth: MCP_SPEC.md §5 error contract.
    const SPEC_CODES: [&str; 13] = [
        "INVALID_ARGUMENT",
        "UNAUTHORIZED",
        "ORIGIN_REJECTED",
        "TAB_NOT_FOUND",
        "ELEMENT_NOT_FOUND",
        "STALE_ELEMENT",
        "NAVIGATION_IN_PROGRESS",
        "PERMISSION_DENIED",
        "UNSUPPORTED_CAPABILITY",
        "TIMEOUT",
        "ENGINE_ERROR",
        "RESOURCE_LIMIT",
        "VAULT_LOCKED",
    ];

    #[test]
    fn every_variant_maps_1to1_to_the_spec_code_table() {
        let errors = samples();
        let mut codes: Vec<&str> = errors.iter().map(|e| e.error_code()).collect();
        assert_eq!(codes.len(), SPEC_CODES.len(), "one sample per variant");

        let mut unique = codes.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(
            unique.len(),
            codes.len(),
            "error codes must be unique per variant"
        );

        codes.sort_unstable();
        let mut expected = SPEC_CODES;
        expected.sort_unstable();
        assert_eq!(codes, expected);
    }

    #[test]
    fn display_never_embeds_paths_or_separators() {
        for err in samples() {
            let text = err.to_string();
            assert!(!text.is_empty(), "Display must not be empty");
            assert!(!text.contains('/'), "path separator in {text:?}");
            assert!(!text.contains('\\'), "path separator in {text:?}");
        }
    }

    #[test]
    fn spot_checks_pin_specific_code_literals() {
        assert_eq!(BrowserError::Unauthorized.error_code(), "UNAUTHORIZED");
        let stale = BrowserError::StaleElement {
            tab_id: tab(),
            element_id: el(),
        };
        assert_eq!(stale.error_code(), "STALE_ELEMENT");
        assert_eq!(
            BrowserError::ResourceLimit {
                limit: "snapshot nodes".to_owned()
            }
            .error_code(),
            "RESOURCE_LIMIT"
        );
        assert_eq!(BrowserError::VaultLocked.error_code(), "VAULT_LOCKED");
        assert_eq!(BrowserError::VaultLocked.to_string(), "vault is locked");
    }

    #[test]
    fn invalid_id_folds_into_invalid_argument() {
        let err = TabId::parse("nope").expect_err("must fail");
        assert_eq!(err.error_code(), "INVALID_ARGUMENT");
        assert!(err.to_string().contains("nope"));
    }
}
