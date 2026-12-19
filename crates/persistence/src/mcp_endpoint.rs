//! Typed MCP endpoint metadata repository.
//!
//! Stores non-secret endpoint configuration (`enabled`, `port_policy`, and the
//! `token_file` filesystem path only — never the bearer token itself).

use std::path::PathBuf;

use rusqlite::Connection;

use crate::error::PersistenceError;

/// Port selection policy for the local `127.0.0.1` MCP HTTP endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PortPolicy {
    /// Bind an OS-assigned ephemeral loopback port on startup.
    #[default]
    Ephemeral,
    /// Bind a specific non-zero loopback port.
    Fixed(u16),
}

/// Non-secret MCP endpoint metadata persisted in SQLite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpEndpointMetadata {
    /// Whether the local MCP HTTP endpoint is enabled.
    pub enabled: bool,
    /// Port selection policy for `127.0.0.1:<port>`.
    pub port_policy: PortPolicy,
    /// Path to the bearer-token file (path only; never the token secret).
    pub token_file: Option<PathBuf>,
}

impl Default for McpEndpointMetadata {
    fn default() -> Self {
        Self {
            enabled: true,
            port_policy: PortPolicy::Ephemeral,
            token_file: None,
        }
    }
}

/// Repository for reading and updating [`McpEndpointMetadata`].
#[derive(Debug, Clone, Copy)]
pub struct McpEndpointRepo<'db> {
    conn: &'db Connection,
}

impl<'db> McpEndpointRepo<'db> {
    pub(crate) fn new(conn: &'db Connection) -> Self {
        Self { conn }
    }

    /// Loads the persisted [`McpEndpointMetadata`], returning defaults if no row exists.
    pub fn get(&self) -> Result<McpEndpointMetadata, PersistenceError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT enabled, port_policy, fixed_port, token_file
             FROM mcp_endpoint
             WHERE id = 1",
        )?;

        let mut rows = stmt.query([])?;
        let Some(row) = rows.next()? else {
            return Ok(McpEndpointMetadata::default());
        };

        let enabled: bool = row.get(0)?;
        let policy_raw: String = row.get(1)?;
        let fixed_port_raw: Option<i64> = row.get(2)?;
        let token_file_raw: Option<String> = row.get(3)?;

        let port_policy = decode_port_policy(&policy_raw, fixed_port_raw)?;

        Ok(McpEndpointMetadata {
            enabled,
            port_policy,
            token_file: token_file_raw.map(PathBuf::from),
        })
    }

    /// Persists the given [`McpEndpointMetadata`] atomically.
    pub fn save(&self, metadata: &McpEndpointMetadata) -> Result<(), PersistenceError> {
        let (policy_str, fixed_port) = encode_port_policy(metadata.port_policy)?;

        let token_file = metadata
            .token_file
            .as_deref()
            .map(|p| {
                p.to_str()
                    .ok_or_else(|| PersistenceError::InvalidMcpEndpoint {
                        field: "token_file",
                        reason: "path must be valid UTF-8".to_owned(),
                    })
            })
            .transpose()?;

        let mut stmt = self.conn.prepare_cached(
            "INSERT INTO mcp_endpoint (
                 id, enabled, port_policy, fixed_port, token_file
             ) VALUES (1, ?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                 enabled = excluded.enabled,
                 port_policy = excluded.port_policy,
                 fixed_port = excluded.fixed_port,
                 token_file = excluded.token_file",
        )?;

        stmt.execute(rusqlite::params![
            metadata.enabled,
            policy_str,
            fixed_port.map(i64::from),
            token_file,
        ])?;

        Ok(())
    }

    /// Resets MCP endpoint metadata to [`McpEndpointMetadata::default`] and persists it.
    pub fn reset(&self) -> Result<McpEndpointMetadata, PersistenceError> {
        let defaults = McpEndpointMetadata::default();
        self.save(&defaults)?;
        Ok(defaults)
    }
}

fn validate_fixed_port(port: u16) -> Result<u16, PersistenceError> {
    if port == 0 {
        return Err(PersistenceError::InvalidMcpEndpoint {
            field: "port_policy",
            reason: "fixed port 0 is not valid; use PortPolicy::Ephemeral".to_owned(),
        });
    }
    Ok(port)
}

fn encode_port_policy(policy: PortPolicy) -> Result<(&'static str, Option<u16>), PersistenceError> {
    match policy {
        PortPolicy::Ephemeral => Ok(("ephemeral", None)),
        PortPolicy::Fixed(port) => Ok(("fixed", Some(validate_fixed_port(port)?))),
    }
}

fn decode_port_policy(
    policy: &str,
    fixed_port: Option<i64>,
) -> Result<PortPolicy, PersistenceError> {
    match policy {
        "ephemeral" => Ok(PortPolicy::Ephemeral),
        "fixed" => {
            let raw = fixed_port.ok_or_else(|| PersistenceError::InvalidMcpEndpoint {
                field: "port_policy",
                reason: "fixed port policy requires a stored fixed_port".to_owned(),
            })?;
            let port = u16::try_from(raw).map_err(|_| PersistenceError::InvalidMcpEndpoint {
                field: "port_policy",
                reason: format!("stored port {raw} is out of u16 range"),
            })?;
            Ok(PortPolicy::Fixed(validate_fixed_port(port)?))
        }
        other => Err(PersistenceError::InvalidMcpEndpoint {
            field: "port_policy",
            reason: format!("unknown port_policy '{other}'"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migrations::apply_migrations;

    #[test]
    fn get_rejects_corrupt_port_policy_rows() {
        let cases = [
            ("fixed", None),
            ("fixed", Some(0)),
            ("fixed", Some(-1)),
            ("fixed", Some(70_000)),
            ("bogus", None),
        ];

        for (policy, port) in cases {
            let mut conn = Connection::open_in_memory().unwrap();
            apply_migrations(&mut conn).unwrap();
            conn.execute(
                "UPDATE mcp_endpoint SET port_policy = ?1, fixed_port = ?2 WHERE id = 1",
                rusqlite::params![policy, port],
            )
            .unwrap();

            let err = McpEndpointRepo::new(&conn).get().unwrap_err();
            assert!(
                matches!(
                    err,
                    PersistenceError::InvalidMcpEndpoint {
                        field: "port_policy",
                        ..
                    }
                ),
                "expected InvalidMcpEndpoint for ({policy}, {port:?}), got {err:?}"
            );
        }
    }
}
