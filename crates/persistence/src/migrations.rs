//! Versioned SQLite schema migrations driven by `PRAGMA user_version`.

use rusqlite::Connection;

use crate::error::PersistenceError;

/// Highest schema version known to this build of `persistence`.
pub const LATEST_SCHEMA_VERSION: u32 = 5;

struct Migration {
    version: u32,
    sql: &'static str,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: r#"
CREATE TABLE IF NOT EXISTS settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    mcp_enabled INTEGER NOT NULL DEFAULT 1,
    mcp_port INTEGER,
    profile_root TEXT,
    session_restore INTEGER NOT NULL DEFAULT 0,
    allow_sensitive_typing INTEGER NOT NULL DEFAULT 0
);
INSERT OR IGNORE INTO settings (id) VALUES (1);
"#,
    },
    Migration {
        version: 2,
        sql: r#"
CREATE TABLE IF NOT EXISTS profiles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    data_dir TEXT NOT NULL,
    is_default INTEGER NOT NULL DEFAULT 0,
    last_active_tab_id TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS mcp_endpoint (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    enabled INTEGER NOT NULL DEFAULT 1,
    port_policy TEXT NOT NULL DEFAULT 'ephemeral',
    fixed_port INTEGER,
    token_file TEXT
);
INSERT OR IGNORE INTO mcp_endpoint (id) VALUES (1);
"#,
    },
    Migration {
        version: 3,
        sql: r#"
UPDATE settings SET mcp_port = 51214 WHERE id = 1 AND mcp_port IS NULL;
"#,
    },
    Migration {
        version: 4,
        sql: r#"
CREATE TABLE IF NOT EXISTS credentials (
    id TEXT PRIMARY KEY,
    domain TEXT NOT NULL,
    allowed_domains TEXT NOT NULL DEFAULT '',
    label TEXT,
    username TEXT,
    has_password INTEGER NOT NULL DEFAULT 0,
    has_totp INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_credentials_domain ON credentials (domain);
"#,
    },
    Migration {
        version: 5,
        sql: r#"
CREATE TABLE IF NOT EXISTS transcription_sessions (
    session_id TEXT PRIMARY KEY,
    state TEXT NOT NULL,
    source TEXT NOT NULL,
    language TEXT,
    tab_id TEXT,
    started_at INTEGER NOT NULL,
    stopped_at INTEGER,
    dropped_samples INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS transcription_segments (
    session_id TEXT NOT NULL REFERENCES transcription_sessions(session_id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    start_ms INTEGER NOT NULL,
    end_ms INTEGER NOT NULL,
    source TEXT NOT NULL,
    text TEXT NOT NULL,
    PRIMARY KEY (session_id, seq)
);

CREATE INDEX IF NOT EXISTS idx_transcription_segments_session_time
    ON transcription_segments (session_id, start_ms, end_ms);
"#,
    },
];

pub(crate) fn read_user_version(conn: &Connection) -> Result<u32, PersistenceError> {
    let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    Ok(version)
}

pub(crate) fn apply_migrations(conn: &mut Connection) -> Result<(), PersistenceError> {
    let current = read_user_version(conn)?;
    if current > LATEST_SCHEMA_VERSION {
        return Err(PersistenceError::UnsupportedSchemaVersion {
            found: current,
            max_supported: LATEST_SCHEMA_VERSION,
        });
    }

    for migration in MIGRATIONS {
        if migration.version > current {
            let tx = conn.transaction()?;
            tx.execute_batch(migration.sql)?;
            tx.pragma_update(None, "user_version", migration.version)?;
            tx.commit()?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_newer_schema_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        let future_version = LATEST_SCHEMA_VERSION + 1;
        conn.pragma_update(None, "user_version", future_version)
            .unwrap();

        let err = apply_migrations(&mut conn).unwrap_err();
        assert!(matches!(
            err,
            PersistenceError::UnsupportedSchemaVersion {
                found,
                max_supported,
            } if found == future_version && max_supported == LATEST_SCHEMA_VERSION
        ));
    }

    #[test]
    fn schema_contains_no_secret_columns() {
        let mut conn = Connection::open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();

        let mut tables_stmt = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            )
            .unwrap();
        let tables: Vec<String> = tables_stmt
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();

        assert!(tables.contains(&"settings".to_owned()));
        assert!(tables.contains(&"profiles".to_owned()));
        assert!(tables.contains(&"mcp_endpoint".to_owned()));
        assert!(tables.contains(&"credentials".to_owned()));
        assert!(tables.contains(&"transcription_sessions".to_owned()));
        assert!(tables.contains(&"transcription_segments".to_owned()));

        const FORBIDDEN_SUBSTRINGS: &[&str] = &[
            "token",
            "secret",
            "password",
            "api_key",
            "cookie",
            "auth",
            "credential",
        ];

        for table in tables {
            let pragma = format!("PRAGMA table_info(\"{table}\")");
            let mut cols_stmt = conn.prepare(&pragma).unwrap();
            let cols: Vec<String> = cols_stmt
                .query_map([], |row| row.get(1))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();

            assert!(
                !cols.iter().any(|c| c.eq_ignore_ascii_case("token")),
                "table '{table}' must not have a 'token' column"
            );

            for col in cols {
                let lower = col.to_ascii_lowercase();
                // `mcp_endpoint.token_file` stores a filesystem path only, never a token secret.
                if table == "mcp_endpoint" && lower == "token_file" {
                    continue;
                }
                // `credentials.has_*` are boolean presence flags; the secrets live in the OS keychain.
                if table == "credentials" && matches!(lower.as_str(), "has_password" | "has_totp") {
                    continue;
                }
                for forbidden in FORBIDDEN_SUBSTRINGS {
                    assert!(
                        !lower.contains(forbidden),
                        "table '{table}' has forbidden secret-like column '{col}'"
                    );
                }
            }
        }
    }
}
