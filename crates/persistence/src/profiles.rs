//! Typed browser profiles repository.

use std::path::PathBuf;

use browser_domain::{ProfileId, TabId};
use rusqlite::{Connection, ErrorCode, OptionalExtension, Row};

use crate::error::PersistenceError;

/// Persisted metadata for a browser profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// Opaque profile identifier.
    pub id: ProfileId,
    /// Unique human-readable profile name.
    pub name: String,
    /// Native WebView data directory path for this profile.
    pub data_dir: PathBuf,
    /// Whether this profile is the default profile.
    pub is_default: bool,
    /// Last active tab identifier persisted for session restore.
    pub last_active_tab_id: Option<TabId>,
    /// Creation timestamp (Unix seconds).
    pub created_at: i64,
    /// Last-updated timestamp (Unix seconds).
    pub updated_at: i64,
}

/// Input parameters for creating a new [`Profile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewProfile {
    /// Opaque profile identifier.
    pub id: ProfileId,
    /// Unique human-readable profile name.
    pub name: String,
    /// Native WebView data directory path for this profile.
    pub data_dir: PathBuf,
    /// Whether this profile should become the default profile.
    pub is_default: bool,
    /// Current timestamp (Unix seconds) used for `created_at` and `updated_at`.
    pub now_unix_secs: i64,
}

/// Repository for managing [`Profile`] records.
#[derive(Debug, Clone, Copy)]
pub struct ProfilesRepo<'db> {
    conn: &'db Connection,
}

impl<'db> ProfilesRepo<'db> {
    pub(crate) fn new(conn: &'db Connection) -> Self {
        Self { conn }
    }

    /// Creates a new profile, returning [`PersistenceError::DuplicateProfileName`]
    /// if `new.name` is already in use.
    pub fn create(&self, new: &NewProfile) -> Result<Profile, PersistenceError> {
        let name = validate_profile_name(&new.name)?;
        let data_dir = new
            .data_dir
            .to_str()
            .ok_or_else(|| PersistenceError::InvalidProfile {
                field: "data_dir",
                reason: "path must be valid UTF-8".to_owned(),
            })?;

        let tx = self.conn.unchecked_transaction()?;
        if new.is_default {
            tx.execute(
                "UPDATE profiles SET is_default = 0 WHERE is_default != 0",
                [],
            )?;
        }

        let insert_res = tx.execute(
            "INSERT INTO profiles (
                 id, name, data_dir, is_default, last_active_tab_id, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?5)",
            rusqlite::params![
                new.id.as_str(),
                name,
                data_dir,
                new.is_default,
                new.now_unix_secs,
            ],
        );

        if let Err(err) = insert_res {
            return Err(map_profile_write_error(err, name));
        }

        tx.commit()?;

        Ok(Profile {
            id: new.id,
            name: name.to_owned(),
            data_dir: new.data_dir.clone(),
            is_default: new.is_default,
            last_active_tab_id: None,
            created_at: new.now_unix_secs,
            updated_at: new.now_unix_secs,
        })
    }

    /// Loads a profile by its [`ProfileId`].
    pub fn get(&self, id: ProfileId) -> Result<Option<Profile>, PersistenceError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, name, data_dir, is_default, last_active_tab_id, created_at, updated_at
             FROM profiles
             WHERE id = ?1",
        )?;
        stmt.query_row([id.as_str()], row_to_profile)
            .optional()
            .map_err(PersistenceError::from)?
            .transpose()
    }

    /// Loads a profile by its unique name.
    pub fn get_by_name(&self, name: &str) -> Result<Option<Profile>, PersistenceError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, name, data_dir, is_default, last_active_tab_id, created_at, updated_at
             FROM profiles
             WHERE name = ?1",
        )?;
        stmt.query_row([name], row_to_profile)
            .optional()
            .map_err(PersistenceError::from)?
            .transpose()
    }

    /// Loads the profile currently marked `is_default = true`, if any.
    pub fn get_default(&self) -> Result<Option<Profile>, PersistenceError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, name, data_dir, is_default, last_active_tab_id, created_at, updated_at
             FROM profiles
             WHERE is_default = 1
             LIMIT 1",
        )?;
        stmt.query_row([], row_to_profile)
            .optional()
            .map_err(PersistenceError::from)?
            .transpose()
    }

    /// Lists all profiles ordered by creation timestamp, then ID.
    pub fn list(&self) -> Result<Vec<Profile>, PersistenceError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, name, data_dir, is_default, last_active_tab_id, created_at, updated_at
             FROM profiles
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map([], row_to_profile)?;
        let mut profiles = Vec::new();
        for row in rows {
            profiles.push(row??);
        }
        Ok(profiles)
    }

    /// Renames a profile, returning [`PersistenceError::DuplicateProfileName`] on
    /// conflict or [`PersistenceError::ProfileNotFound`] if `id` does not exist.
    pub fn rename(
        &self,
        id: ProfileId,
        new_name: &str,
        now_unix_secs: i64,
    ) -> Result<Profile, PersistenceError> {
        let name = validate_profile_name(new_name)?;
        let mut stmt = self.conn.prepare_cached(
            "UPDATE profiles
             SET name = ?1, updated_at = ?2
             WHERE id = ?3",
        )?;

        let affected = stmt
            .execute(rusqlite::params![name, now_unix_secs, id.as_str()])
            .map_err(|err| map_profile_write_error(err, name))?;

        if affected == 0 {
            return Err(PersistenceError::ProfileNotFound { id });
        }

        self.get(id)?
            .ok_or(PersistenceError::ProfileNotFound { id })
    }

    /// Marks `id` as the sole default profile.
    pub fn set_default(&self, id: ProfileId, now_unix_secs: i64) -> Result<(), PersistenceError> {
        let tx = self.conn.unchecked_transaction()?;
        let exists: Option<String> = tx
            .query_row(
                "SELECT id FROM profiles WHERE id = ?1",
                [id.as_str()],
                |row| row.get(0),
            )
            .optional()?;

        if exists.is_none() {
            return Err(PersistenceError::ProfileNotFound { id });
        }

        tx.execute(
            "UPDATE profiles SET is_default = 0 WHERE is_default != 0",
            [],
        )?;
        tx.execute(
            "UPDATE profiles SET is_default = 1, updated_at = ?1 WHERE id = ?2",
            rusqlite::params![now_unix_secs, id.as_str()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Updates the persisted `last_active_tab_id` for a profile.
    pub fn set_last_active_tab(
        &self,
        id: ProfileId,
        tab_id: Option<TabId>,
        now_unix_secs: i64,
    ) -> Result<(), PersistenceError> {
        let mut stmt = self.conn.prepare_cached(
            "UPDATE profiles
             SET last_active_tab_id = ?1, updated_at = ?2
             WHERE id = ?3",
        )?;
        let affected = stmt.execute(rusqlite::params![
            tab_id.as_ref().map(TabId::as_str),
            now_unix_secs,
            id.as_str(),
        ])?;

        if affected == 0 {
            return Err(PersistenceError::ProfileNotFound { id });
        }
        Ok(())
    }

    /// Deletes a profile by ID, returning `true` if a row was removed.
    pub fn delete(&self, id: ProfileId) -> Result<bool, PersistenceError> {
        let mut stmt = self
            .conn
            .prepare_cached("DELETE FROM profiles WHERE id = ?1")?;
        let affected = stmt.execute([id.as_str()])?;
        Ok(affected > 0)
    }
}

fn validate_profile_name(name: &str) -> Result<&str, PersistenceError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(PersistenceError::InvalidProfile {
            field: "name",
            reason: "profile name must not be empty".to_owned(),
        });
    }
    Ok(trimmed)
}

fn map_profile_write_error(err: rusqlite::Error, name: &str) -> PersistenceError {
    if let rusqlite::Error::SqliteFailure(sqlite_err, ref msg) = err {
        let is_unique_name = sqlite_err.extended_code.get()
            == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
            || (sqlite_err.code == ErrorCode::ConstraintViolation
                && msg.as_deref().is_some_and(|m| m.contains("profiles.name")));
        if is_unique_name {
            return PersistenceError::DuplicateProfileName {
                name: name.to_owned(),
            };
        }
    }
    PersistenceError::Sqlite(err)
}

fn row_to_profile(row: &Row<'_>) -> rusqlite::Result<Result<Profile, PersistenceError>> {
    let id_raw: String = row.get(0)?;
    let name: String = row.get(1)?;
    let data_dir_raw: String = row.get(2)?;
    let is_default: bool = row.get(3)?;
    let last_tab_raw: Option<String> = row.get(4)?;
    let created_at: i64 = row.get(5)?;
    let updated_at: i64 = row.get(6)?;

    let parsed = (|| -> Result<Profile, PersistenceError> {
        let id = ProfileId::parse(&id_raw).map_err(|e| PersistenceError::InvalidProfile {
            field: "id",
            reason: e.to_string(),
        })?;
        let last_active_tab_id = last_tab_raw
            .map(|raw| {
                TabId::parse(&raw).map_err(|e| PersistenceError::InvalidProfile {
                    field: "last_active_tab_id",
                    reason: e.to_string(),
                })
            })
            .transpose()?;

        Ok(Profile {
            id,
            name,
            data_dir: PathBuf::from(data_dir_raw),
            is_default,
            last_active_tab_id,
            created_at,
            updated_at,
        })
    })();

    Ok(parsed)
}
