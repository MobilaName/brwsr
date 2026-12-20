//! Typed credential metadata repository. Secrets (passwords, TOTP seeds) are
//! never stored here; they live in the OS keychain (`credentials` crate).

use browser_domain::EntryId;
use rusqlite::{Connection, OptionalExtension, Row};

use crate::error::PersistenceError;

const COLUMNS: &str = "id, domain, allowed_domains, label, username, has_password, has_totp, \
                       created_at, updated_at";

/// Persisted, non-secret metadata for a credential entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credential {
    /// Opaque entry identifier (also the keychain account prefix).
    pub id: EntryId,
    /// Primary domain, lowercase.
    pub domain: String,
    /// Extra domains where this entry may be filled, lowercase.
    pub allowed_domains: Vec<String>,
    /// Optional human label (e.g. "work").
    pub label: Option<String>,
    /// Optional login name or email.
    pub username: Option<String>,
    /// Whether a password secret exists in the keychain.
    pub has_password: bool,
    /// Whether a TOTP secret exists in the keychain.
    pub has_totp: bool,
    /// Creation timestamp (Unix seconds).
    pub created_at: i64,
    /// Last-updated timestamp (Unix seconds).
    pub updated_at: i64,
}

/// Input parameters for [`CredentialsRepo::insert`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCredential {
    /// Opaque entry identifier.
    pub id: EntryId,
    /// Primary domain (normalized to lowercase).
    pub domain: String,
    /// Extra allowed domains (normalized to lowercase).
    pub allowed_domains: Vec<String>,
    /// Optional human label.
    pub label: Option<String>,
    /// Optional login name or email.
    pub username: Option<String>,
    /// Whether a password secret is stored.
    pub has_password: bool,
    /// Whether a TOTP secret is stored.
    pub has_totp: bool,
    /// Current timestamp (Unix seconds) for `created_at` and `updated_at`.
    pub now_unix_secs: i64,
}

/// Mutable fields for [`CredentialsRepo::update`]. `domain` and
/// `allowed_domains` are deliberately immutable after insert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialUpdate {
    /// Entry to update.
    pub id: EntryId,
    /// New label (replaces the stored value, `None` clears it).
    pub label: Option<String>,
    /// New username (replaces the stored value, `None` clears it).
    pub username: Option<String>,
    /// Whether a password secret is stored.
    pub has_password: bool,
    /// Whether a TOTP secret is stored.
    pub has_totp: bool,
    /// Current timestamp (Unix seconds) for `updated_at`.
    pub now_unix_secs: i64,
}

/// Repository for [`Credential`] metadata records.
#[derive(Debug, Clone, Copy)]
pub struct CredentialsRepo<'db> {
    conn: &'db Connection,
}

impl<'db> CredentialsRepo<'db> {
    pub(crate) fn new(conn: &'db Connection) -> Self {
        Self { conn }
    }

    /// Inserts a new entry and returns the stored record.
    pub fn insert(&self, new: &NewCredential) -> Result<Credential, PersistenceError> {
        let domain = normalize_domain("domain", &new.domain)?;
        let allowed = new
            .allowed_domains
            .iter()
            .map(|d| normalize_domain("allowed_domains", d))
            .collect::<Result<Vec<_>, _>>()?;

        self.conn.execute(
            "INSERT INTO credentials (
                 id, domain, allowed_domains, label, username,
                 has_password, has_totp, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            rusqlite::params![
                new.id.as_str(),
                domain,
                allowed.join("\n"),
                new.label,
                new.username,
                new.has_password,
                new.has_totp,
                new.now_unix_secs,
            ],
        )?;

        Ok(Credential {
            id: new.id,
            domain,
            allowed_domains: allowed,
            label: new.label.clone(),
            username: new.username.clone(),
            has_password: new.has_password,
            has_totp: new.has_totp,
            created_at: new.now_unix_secs,
            updated_at: new.now_unix_secs,
        })
    }

    /// Updates label, username and secret-presence flags of an entry.
    pub fn update(&self, update: &CredentialUpdate) -> Result<Credential, PersistenceError> {
        let changed = self.conn.execute(
            "UPDATE credentials
             SET label = ?2, username = ?3, has_password = ?4, has_totp = ?5, updated_at = ?6
             WHERE id = ?1",
            rusqlite::params![
                update.id.as_str(),
                update.label,
                update.username,
                update.has_password,
                update.has_totp,
                update.now_unix_secs,
            ],
        )?;
        if changed == 0 {
            return Err(PersistenceError::CredentialNotFound { id: update.id });
        }
        self.get(update.id)?
            .ok_or(PersistenceError::CredentialNotFound { id: update.id })
    }

    /// Deletes an entry, returning whether it existed.
    pub fn delete(&self, id: EntryId) -> Result<bool, PersistenceError> {
        let removed = self
            .conn
            .execute("DELETE FROM credentials WHERE id = ?1", [id.as_str()])?;
        Ok(removed > 0)
    }

    /// Loads an entry by id.
    pub fn get(&self, id: EntryId) -> Result<Option<Credential>, PersistenceError> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!("SELECT {COLUMNS} FROM credentials WHERE id = ?1"))?;
        stmt.query_row([id.as_str()], row_to_credential)
            .optional()?
            .transpose()
    }

    /// Lists all entries ordered by creation time, then id.
    pub fn list(&self) -> Result<Vec<Credential>, PersistenceError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM credentials ORDER BY created_at, id"
        ))?;
        let rows = stmt.query_map([], row_to_credential)?;
        rows.map(|r| r?).collect()
    }

    /// Lists entries whose primary `domain` equals `domain` (case-insensitive).
    pub fn list_by_domain(&self, domain: &str) -> Result<Vec<Credential>, PersistenceError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM credentials WHERE domain = ?1 ORDER BY created_at, id"
        ))?;
        let normalized = domain.trim().trim_end_matches('.').to_ascii_lowercase();
        let rows = stmt.query_map([normalized], row_to_credential)?;
        rows.map(|r| r?).collect()
    }
}

fn normalize_domain(field: &'static str, raw: &str) -> Result<String, PersistenceError> {
    let domain = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    if domain.is_empty() || domain.chars().any(char::is_whitespace) {
        return Err(PersistenceError::InvalidCredential {
            field,
            reason: "domain must be non-empty and contain no whitespace".to_owned(),
        });
    }
    Ok(domain)
}

fn row_to_credential(row: &Row<'_>) -> rusqlite::Result<Result<Credential, PersistenceError>> {
    let id_raw: String = row.get(0)?;
    let allowed_raw: String = row.get(2)?;
    let credential = EntryId::parse(&id_raw)
        .map_err(|e| PersistenceError::InvalidCredential {
            field: "id",
            reason: e.to_string(),
        })
        .and_then(|id| {
            Ok(Credential {
                id,
                domain: row.get(1)?,
                allowed_domains: allowed_raw
                    .lines()
                    .filter(|d| !d.is_empty())
                    .map(str::to_owned)
                    .collect(),
                label: row.get(3)?,
                username: row.get(4)?,
                has_password: row.get(5)?,
                has_totp: row.get(6)?,
                created_at: row.get(7)?,
                updated_at: row.get(8)?,
            })
        });
    Ok(credential)
}
