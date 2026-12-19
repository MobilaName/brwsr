//! Typed application settings repository.

use std::path::PathBuf;

use rusqlite::Connection;

use crate::error::PersistenceError;

/// Default fixed loopback port for the local MCP server.
pub const DEFAULT_MCP_PORT: u16 = 51214;

/// Non-secret application settings persisted in SQLite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Whether the local MCP HTTP server starts automatically.
    pub mcp_enabled: bool,
    /// Optional fixed loopback port; `None` selects an ephemeral port.
    pub mcp_port: Option<u16>,
    /// Optional custom root directory for browser profiles.
    pub profile_root: Option<PathBuf>,
    /// Whether recent tabs are restored across launches.
    pub session_restore: bool,
    /// Whether agents may type into password/payment fields.
    pub allow_sensitive_typing: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mcp_enabled: true,
            mcp_port: Some(DEFAULT_MCP_PORT),
            profile_root: None,
            session_restore: false,
            allow_sensitive_typing: false,
        }
    }
}

/// Repository for reading and updating [`Settings`].
#[derive(Debug, Clone, Copy)]
pub struct SettingsRepo<'db> {
    conn: &'db Connection,
}

impl<'db> SettingsRepo<'db> {
    pub(crate) fn new(conn: &'db Connection) -> Self {
        Self { conn }
    }

    /// Loads the persisted [`Settings`], returning defaults if no row exists.
    pub fn get(&self) -> Result<Settings, PersistenceError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT mcp_enabled, mcp_port, profile_root, session_restore, allow_sensitive_typing
             FROM settings
             WHERE id = 1",
        )?;

        let mut rows = stmt.query([])?;
        let Some(row) = rows.next()? else {
            return Ok(Settings::default());
        };

        let mcp_port_raw: Option<i64> = row.get(1)?;
        let mcp_port = mcp_port_raw
            .map(|p| {
                let port = u16::try_from(p).map_err(|_| PersistenceError::InvalidSetting {
                    key: "mcp_port",
                    reason: format!("stored port {p} is out of u16 range"),
                })?;
                validate_mcp_port(port)?;
                Ok::<u16, PersistenceError>(port)
            })
            .transpose()?;

        let profile_root_raw: Option<String> = row.get(2)?;

        Ok(Settings {
            mcp_enabled: row.get(0)?,
            mcp_port,
            profile_root: profile_root_raw.map(PathBuf::from),
            session_restore: row.get(3)?,
            allow_sensitive_typing: row.get(4)?,
        })
    }

    /// Persists the given [`Settings`] atomically.
    pub fn save(&self, settings: &Settings) -> Result<(), PersistenceError> {
        if let Some(port) = settings.mcp_port {
            validate_mcp_port(port)?;
        }

        let profile_root = settings
            .profile_root
            .as_deref()
            .map(|p| {
                p.to_str().ok_or_else(|| PersistenceError::InvalidSetting {
                    key: "profile_root",
                    reason: "path must be valid UTF-8".to_owned(),
                })
            })
            .transpose()?;

        let mut stmt = self.conn.prepare_cached(
            "INSERT INTO settings (
                 id, mcp_enabled, mcp_port, profile_root, session_restore, allow_sensitive_typing
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
                 mcp_enabled = excluded.mcp_enabled,
                 mcp_port = excluded.mcp_port,
                 profile_root = excluded.profile_root,
                 session_restore = excluded.session_restore,
                 allow_sensitive_typing = excluded.allow_sensitive_typing",
        )?;

        stmt.execute(rusqlite::params![
            settings.mcp_enabled,
            settings.mcp_port.map(i64::from),
            profile_root,
            settings.session_restore,
            settings.allow_sensitive_typing,
        ])?;

        Ok(())
    }

    /// Resets settings to [`Settings::default`] and persists them.
    pub fn reset(&self) -> Result<Settings, PersistenceError> {
        let defaults = Settings::default();
        self.save(&defaults)?;
        Ok(defaults)
    }
}

fn validate_mcp_port(port: u16) -> Result<(), PersistenceError> {
    if port == 0 {
        return Err(PersistenceError::InvalidSetting {
            key: "mcp_port",
            reason: "port 0 is not valid; use None for an ephemeral port".to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migrations::apply_migrations;

    #[test]
    fn get_rejects_stored_port_zero() {
        let mut conn = Connection::open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();
        conn.execute("UPDATE settings SET mcp_port = 0 WHERE id = 1", [])
            .unwrap();

        let err = SettingsRepo::new(&conn).get().unwrap_err();
        assert!(matches!(
            err,
            PersistenceError::InvalidSetting {
                key: "mcp_port",
                ..
            }
        ));
    }
}
