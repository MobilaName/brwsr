//! SQLite persistence: repositories and migrations.
//!
//! Owns the on-disk database schema and typed repositories; it never talks to
//! the engine, the bridge, or the MCP transport, and it stores metadata only —
//! never secrets such as MCP tokens.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod credentials;
pub mod db;
pub mod error;
pub mod mcp_endpoint;
pub mod migrations;
pub mod profiles;
pub mod settings;
pub mod transcription;

pub use credentials::{Credential, CredentialUpdate, CredentialsRepo, NewCredential};
pub use db::Db;
pub use error::PersistenceError;
pub use mcp_endpoint::{McpEndpointMetadata, McpEndpointRepo, PortPolicy};
pub use migrations::LATEST_SCHEMA_VERSION;
pub use profiles::{NewProfile, Profile, ProfilesRepo};
pub use settings::{Settings, SettingsRepo};
pub use transcription::{
    NewTranscriptionSegment, NewTranscriptionSession, TranscriptionRepo, TranscriptionSegment,
    TranscriptionSegmentPage, TranscriptionSegmentQuery, TranscriptionSession,
};
