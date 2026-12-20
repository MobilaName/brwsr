//! SQLite database handle and connection setup.

use std::fs;
use std::path::Path;

use rusqlite::Connection;

use crate::credentials::CredentialsRepo;
use crate::error::PersistenceError;
use crate::mcp_endpoint::McpEndpointRepo;
use crate::migrations::{apply_migrations, read_user_version};
use crate::profiles::ProfilesRepo;
use crate::settings::SettingsRepo;
use crate::transcription::TranscriptionRepo;

/// Owns a configured SQLite connection with schema migrations applied.
#[derive(Debug)]
pub struct Db {
    conn: Connection,
}

impl Db {
    /// Opens (or creates) a SQLite database at `path`, configures pragmas, and
    /// applies any pending schema migrations.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, PersistenceError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let mut conn = Connection::open(path)?;
        configure_connection(&conn, true)?;
        apply_migrations(&mut conn)?;
        Ok(Self { conn })
    }

    /// Opens an in-memory SQLite database with schema migrations applied.
    pub fn open_in_memory() -> Result<Self, PersistenceError> {
        let mut conn = Connection::open_in_memory()?;
        configure_connection(&conn, false)?;
        apply_migrations(&mut conn)?;
        Ok(Self { conn })
    }

    /// Returns the current `PRAGMA user_version` of the database.
    pub fn schema_version(&self) -> Result<u32, PersistenceError> {
        read_user_version(&self.conn)
    }

    /// Returns a repository handle for application settings.
    pub fn settings(&self) -> SettingsRepo<'_> {
        SettingsRepo::new(&self.conn)
    }

    /// Returns a repository handle for MCP endpoint metadata.
    pub fn mcp_endpoint(&self) -> McpEndpointRepo<'_> {
        McpEndpointRepo::new(&self.conn)
    }

    /// Returns a repository handle for browser profiles.
    pub fn profiles(&self) -> ProfilesRepo<'_> {
        ProfilesRepo::new(&self.conn)
    }

    /// Returns a repository handle for credential metadata (never secrets).
    pub fn credentials(&self) -> CredentialsRepo<'_> {
        CredentialsRepo::new(&self.conn)
    }

    /// Returns a repository handle for audio transcription sessions and segments.
    pub fn transcription(&self) -> TranscriptionRepo<'_> {
        TranscriptionRepo::new(&self.conn)
    }
}

fn configure_connection(conn: &Connection, enable_wal: bool) -> Result<(), PersistenceError> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5000_i64)?;
    if enable_wal {
        conn.pragma_update(None, "journal_mode", "WAL")?;
    }
    Ok(())
}
