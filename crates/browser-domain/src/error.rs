//! Typed errors for the domain crate.

/// Errors raised while parsing or interpreting domain values.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    /// A string was not a valid opaque domain ID.
    ///
    /// Carries the rejected input verbatim so callers can report a precise
    /// cause. IDs are opaque handles, not credentials, so the value carries
    /// no secret material.
    #[error("invalid domain id: {value}")]
    InvalidId {
        /// The rejected input string.
        value: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_id_display_contains_the_value() {
        let err = DomainError::InvalidId {
            value: "not-an-id".to_owned(),
        };
        assert!(err.to_string().contains("not-an-id"));
    }
}
