//! Browser profile lifecycle, per-profile native data directory layout,
//! cross-process lock refusal, and last-active-tab persistence.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use browser_domain::{OsRandom, ProfileId, TabId};
use persistence::{Db, NewProfile, PersistenceError, Profile};

/// Typed errors returned by [`ProfileManager`].
#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    /// Another process (or active handle) already holds the lock for this profile.
    #[error("profile '{id}' is already locked by another process")]
    ProfileLocked {
        /// The locked profile identifier.
        id: ProfileId,
    },

    /// Referenced profile ID does not exist in persistence.
    #[error("profile '{id}' not found")]
    ProfileNotFound {
        /// The missing profile identifier.
        id: ProfileId,
    },

    /// Attempted to create or rename a profile with a name that already exists.
    #[error("profile name '{name}' already exists")]
    DuplicateProfileName {
        /// The conflicting profile name.
        name: String,
    },

    /// Profile metadata or directory path failed validation.
    #[error("invalid profile '{field}': {reason}")]
    InvalidProfile {
        /// Field that failed validation.
        field: &'static str,
        /// Validation failure reason.
        reason: String,
    },

    /// Underlying persistence error.
    #[error("persistence error: {0}")]
    Persistence(PersistenceError),

    /// Filesystem I/O error while managing profile directories or lock files.
    #[error("profile io error: {0}")]
    Io(#[from] std::io::Error),
}

impl From<PersistenceError> for ProfileError {
    fn from(err: PersistenceError) -> Self {
        match err {
            PersistenceError::DuplicateProfileName { name } => Self::DuplicateProfileName { name },
            PersistenceError::ProfileNotFound { id } => Self::ProfileNotFound { id },
            PersistenceError::InvalidProfile { field, reason } => {
                Self::InvalidProfile { field, reason }
            }
            other => Self::Persistence(other),
        }
    }
}

/// An opened browser profile holding an exclusive cross-process lock.
#[derive(Debug)]
pub struct ActiveProfile {
    profile: Profile,
    _lock_file: File,
    lock_path: PathBuf,
}

impl ActiveProfile {
    /// Returns the persisted profile metadata.
    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// Returns the profile identifier.
    pub fn id(&self) -> ProfileId {
        self.profile.id
    }

    /// Returns the native WebView data directory for this profile.
    pub fn data_dir(&self) -> &Path {
        &self.profile.data_dir
    }

    /// Returns the lock-file marker path held by this handle.
    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }

    /// Returns the persisted last active tab identifier, if any.
    pub fn last_active_tab_id(&self) -> Option<TabId> {
        self.profile.last_active_tab_id
    }
}

impl Drop for ActiveProfile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}

/// Manages browser profiles, their native data directories, cross-process locks,
/// and last-active-tab persistence.
#[derive(Debug)]
pub struct ProfileManager {
    db: Db,
    profile_root: PathBuf,
}

impl ProfileManager {
    /// Creates a [`ProfileManager`] backed by `db` and storing profile
    /// directories under `profile_root`.
    pub fn new(db: Db, profile_root: impl Into<PathBuf>) -> Result<Self, ProfileError> {
        let profile_root = profile_root.into();
        fs::create_dir_all(&profile_root)?;
        Ok(Self { db, profile_root })
    }

    /// Returns a reference to the underlying persistence [`Db`].
    pub fn db(&self) -> &Db {
        &self.db
    }

    /// Creates a new profile with a distinct native data directory.
    pub fn create_profile(&self, name: &str, is_default: bool) -> Result<Profile, ProfileError> {
        let id = ProfileId::generate(&mut OsRandom);
        let profile_dir = self.profile_dir(id);
        let data_dir = profile_dir.join("webview");
        fs::create_dir_all(&data_dir)?;

        let new = NewProfile {
            id,
            name: name.to_owned(),
            data_dir,
            is_default,
            now_unix_secs: now_unix_secs(),
        };

        match self.db.profiles().create(&new) {
            Ok(profile) => Ok(profile),
            Err(err) => {
                let _ = fs::remove_dir_all(&profile_dir);
                Err(err.into())
            }
        }
    }

    /// Returns the current default profile, or creates one named `default_name`
    /// if no default profile exists yet.
    pub fn ensure_default_profile(&self, default_name: &str) -> Result<Profile, ProfileError> {
        if let Some(existing) = self.db.profiles().get_default()? {
            return Ok(existing);
        }
        self.create_profile(default_name, true)
    }

    /// Loads a profile by ID.
    pub fn get_profile(&self, id: ProfileId) -> Result<Option<Profile>, ProfileError> {
        Ok(self.db.profiles().get(id)?)
    }

    /// Loads a profile by unique name.
    pub fn get_profile_by_name(&self, name: &str) -> Result<Option<Profile>, ProfileError> {
        Ok(self.db.profiles().get_by_name(name)?)
    }

    /// Lists all persisted profiles.
    pub fn list_profiles(&self) -> Result<Vec<Profile>, ProfileError> {
        Ok(self.db.profiles().list()?)
    }

    /// Opens a profile for active use, acquiring an exclusive cross-process
    /// lock-file marker. Fails closed with [`ProfileError::ProfileLocked`] if
    /// another process already holds the lock.
    pub fn open_profile(&self, id: ProfileId) -> Result<ActiveProfile, ProfileError> {
        let profile = self
            .db
            .profiles()
            .get(id)?
            .ok_or(ProfileError::ProfileNotFound { id })?;

        fs::create_dir_all(&profile.data_dir)?;
        let (lock_file, lock_path) = self.acquire_lock(id)?;

        Ok(ActiveProfile {
            profile,
            _lock_file: lock_file,
            lock_path,
        })
    }

    /// Persists the last active tab identifier for `id`.
    pub fn set_last_active_tab(
        &self,
        id: ProfileId,
        tab_id: Option<TabId>,
    ) -> Result<(), ProfileError> {
        self.db
            .profiles()
            .set_last_active_tab(id, tab_id, now_unix_secs())?;
        Ok(())
    }

    /// Reads the persisted last active tab identifier for `id`.
    pub fn last_active_tab(&self, id: ProfileId) -> Result<Option<TabId>, ProfileError> {
        let profile = self
            .db
            .profiles()
            .get(id)?
            .ok_or(ProfileError::ProfileNotFound { id })?;
        Ok(profile.last_active_tab_id)
    }

    /// Deletes a profile and its native data directory, failing closed with
    /// [`ProfileError::ProfileLocked`] if the profile is currently open.
    pub fn delete_profile(&self, id: ProfileId) -> Result<bool, ProfileError> {
        if self.db.profiles().get(id)?.is_none() {
            return Ok(false);
        }

        let (lock_file, lock_path) = self.acquire_lock(id)?;
        let deleted = self.db.profiles().delete(id)?;
        let _ = fs::remove_file(&lock_path);
        drop(lock_file);

        if deleted {
            let profile_dir = self.profile_dir(id);
            if profile_dir.exists() {
                fs::remove_dir_all(profile_dir)?;
            }
        }
        Ok(deleted)
    }

    fn profile_dir(&self, id: ProfileId) -> PathBuf {
        self.profile_root.join(id.as_str())
    }

    fn acquire_lock(&self, id: ProfileId) -> Result<(File, PathBuf), ProfileError> {
        let profile_dir = self.profile_dir(id);
        fs::create_dir_all(&profile_dir)?;
        let lock_path = profile_dir.join("profile.lock");

        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;

        match file.try_lock() {
            Ok(()) => {
                file.set_len(0)?;
                file.seek(SeekFrom::Start(0))?;
                writeln!(file, "pid={}", std::process::id())?;
                Ok((file, lock_path))
            }
            Err(TryLockError::WouldBlock) => Err(ProfileError::ProfileLocked { id }),
            Err(TryLockError::Error(err)) => Err(ProfileError::Io(err)),
        }
    }
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
