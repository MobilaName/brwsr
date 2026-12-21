//! Typed errors for the persistence layer.

use browser_domain::{EntryId, ProfileId};

/// Errors returned by SQLite database setup, migrations, and repositories.
#[derive(Debug, thiserror::Error)]
pub enum PersistenceError {
    /// Underlying SQLite error.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// Filesystem error when preparing the database directory.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// The on-disk database has a newer schema version than this binary supports.
    #[error("unsupported schema version {found} (max supported: {max_supported})")]
    UnsupportedSchemaVersion {
        /// Schema version found in `PRAGMA user_version`.
        found: u32,
        /// Highest schema version this binary understands.
        max_supported: u32,
    },

    /// A setting value failed validation before persistence or after reading.
    #[error("invalid setting '{key}': {reason}")]
    InvalidSetting {
        /// Setting field name.
        key: &'static str,
        /// Validation failure reason.
        reason: String,
    },

    /// An MCP endpoint metadata field failed validation.
    #[error("invalid mcp endpoint '{field}': {reason}")]
    InvalidMcpEndpoint {
        /// Metadata field name.
        field: &'static str,
        /// Validation failure reason.
        reason: String,
    },

    /// Attempted to create or rename a profile with a name that already exists.
    #[error("profile name '{name}' already exists")]
    DuplicateProfileName {
        /// Conflicting profile name.
        name: String,
    },

    /// Referenced a profile ID that does not exist in persistence.
    #[error("profile '{id}' not found")]
    ProfileNotFound {
        /// Missing profile identifier.
        id: ProfileId,
    },

    /// A credential field failed validation before persistence or after reading.
    #[error("invalid credential '{field}': {reason}")]
    InvalidCredential {
        /// Credential field name.
        field: &'static str,
        /// Validation failure reason.
        reason: String,
    },

    /// Referenced a credential entry that does not exist in persistence.
    #[error("credential '{id}' not found")]
    CredentialNotFound {
        /// Missing entry identifier.
        id: EntryId,
    },

    /// A profile field failed validation before persistence or after reading.
    #[error("invalid profile '{field}': {reason}")]
    InvalidProfile {
        /// Profile field name.
        field: &'static str,
        /// Validation failure reason.
        reason: String,
    },

    /// A transcription field failed validation before persistence or after reading.
    #[error("invalid transcription '{field}': {reason}")]
    InvalidTranscription {
        /// Transcription field name.
        field: &'static str,
        /// Validation failure reason.
        reason: String,
    },
}
