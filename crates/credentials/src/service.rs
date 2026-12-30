//! [`CredentialService`]: orchestrates SQLite metadata and keychain secrets.
//!
//! Error mapping reuses the stable `BrowserError` codes: bad input, missing
//! entries, ambiguity and missing secret kinds are `INVALID_ARGUMENT`; https
//! or domain violations are `PERMISSION_DENIED`; keychain/SQLite failures are
//! `ENGINE_ERROR`. No error message ever contains secret material.

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use browser_domain::{BrowserError, EntryId, OsRandom};
use persistence::{Credential, CredentialUpdate, Db, NewCredential, PersistenceError};
use serde::{Deserialize, Serialize};

use crate::domain::{host_matches, https_host, OriginError};
use crate::kind::CredentialKind;
use crate::password::generate_password;
use crate::secret::{SecretKind, SecretStore, SecretValue, StoreError};
use crate::totp::Totp;
use crate::vault_file::{EntrySecrets, PortableVault, VaultEntryMetadata, VaultStatus};

/// Maximum length of a domain or alias (RFC 1035 host name limit).
pub const MAX_DOMAIN_LEN: usize = 253;
/// Maximum number of `allowed_domains` aliases per entry.
pub const MAX_ALLOWED_DOMAINS: usize = 16;
/// Maximum length of a username (email addresses allow 254).
pub const MAX_USERNAME_LEN: usize = 254;
/// Maximum length of a label.
pub const MAX_LABEL_LEN: usize = 128;
/// Maximum length of a password.
pub const MAX_PASSWORD_LEN: usize = 1024;
/// Maximum length of a base32 TOTP secret.
pub const MAX_TOTP_SECRET_LEN: usize = 256;

const FILL_ACTION: &str = "credential_fill";

/// Non-secret entry metadata returned to agents and the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialSummary {
    /// Opaque entry identifier.
    pub entry_id: EntryId,
    /// Primary domain.
    pub domain: String,
    /// Extra domains on which the entry may be used.
    pub allowed_domains: Vec<String>,
    /// Optional human label.
    pub label: Option<String>,
    /// Optional login name or email.
    pub username: Option<String>,
    /// Whether a password is stored.
    pub has_password: bool,
    /// Whether a TOTP secret is stored.
    pub has_totp: bool,
}

impl From<Credential> for CredentialSummary {
    fn from(c: Credential) -> Self {
        Self {
            entry_id: c.id,
            domain: c.domain,
            allowed_domains: c.allowed_domains,
            label: c.label,
            username: c.username,
            has_password: c.has_password,
            has_totp: c.has_totp,
        }
    }
}

/// Summary of a legacy-to-portable vault migration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationReport {
    /// Number of legacy entries newly migrated into the portable vault.
    pub migrated: usize,
    /// Number of legacy entries skipped because their `EntryId` already existed.
    pub skipped_existing: usize,
    /// Number of expected secrets that were missing (`NotFound`) in the legacy store.
    pub missing_secrets: usize,
}

/// Input of [`CredentialService::save`].
#[derive(Debug, Default)]
pub struct SaveCredential {
    /// Primary domain (host name, no scheme or path).
    pub domain: String,
    /// Extra domains on which the entry may be used.
    pub allowed_domains: Vec<String>,
    /// Optional login name or email.
    pub username: Option<String>,
    /// Optional human label.
    pub label: Option<String>,
    /// Password to store. Mutually exclusive with `generate_password`.
    pub password: Option<SecretValue>,
    /// Generate and store a random password.
    pub generate_password: bool,
    /// Base32 TOTP secret to store.
    pub totp_secret: Option<SecretValue>,
}

/// Input of [`CredentialService::update`]. `None` leaves a field unchanged;
/// an empty `username`/`label` clears it. `domain` and `allowed_domains` are
/// immutable.
#[derive(Debug)]
pub struct UpdateCredential {
    /// Entry to update.
    pub entry_id: EntryId,
    /// New username.
    pub username: Option<String>,
    /// New label.
    pub label: Option<String>,
    /// New password. Mutually exclusive with `generate_password`.
    pub password: Option<SecretValue>,
    /// Replace the password with a generated one.
    pub generate_password: bool,
    /// New base32 TOTP secret.
    pub totp_secret: Option<SecretValue>,
}

/// Input of [`CredentialService::resolve`].
#[derive(Debug, Clone)]
pub struct ResolveRequest {
    /// Current URL of the tab being filled.
    pub tab_url: String,
    /// Which value to resolve.
    pub kind: CredentialKind,
    /// Look entries up by this domain instead of the tab host.
    pub domain: Option<String>,
    /// Select among several entries by username (case-insensitive).
    pub username: Option<String>,
    /// Select a specific entry.
    pub entry_id: Option<EntryId>,
}

impl ResolveRequest {
    /// Request without domain override or selectors.
    pub fn new(tab_url: &str, kind: CredentialKind) -> Self {
        Self {
            tab_url: tab_url.to_owned(),
            kind,
            domain: None,
            username: None,
            entry_id: None,
        }
    }
}

/// A resolved secret (or generated OTP) for one entry.
#[derive(Debug)]
pub struct ResolvedCredential {
    /// The entry the value came from.
    pub entry_id: EntryId,
    /// The value to type; redacted in `Debug`, zeroized on drop.
    pub value: SecretValue,
}

enum VaultBackend {
    Legacy {
        db: Mutex<Db>,
        store: Arc<dyn SecretStore>,
    },
    Portable(Box<Mutex<PortableVault>>),
}

/// Credential vault: either a portable PIN-protected `vault.brwsr` file or
/// legacy SQLite metadata plus OS-keychain secrets.
pub struct CredentialService {
    backend: VaultBackend,
}

impl fmt::Debug for CredentialService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialService").finish_non_exhaustive()
    }
}

impl CredentialService {
    /// Creates a legacy service over `db` (its own connection) and `store`.
    pub fn new(db: Db, store: Arc<dyn SecretStore>) -> Self {
        Self {
            backend: VaultBackend::Legacy {
                db: Mutex::new(db),
                store,
            },
        }
    }

    /// Opens a portable PIN-protected credential vault at `path`.
    pub fn open_portable(path: impl Into<PathBuf>) -> Result<Self, BrowserError> {
        let vault = PortableVault::open(path)?;
        Ok(Self {
            backend: VaultBackend::Portable(Box::new(Mutex::new(vault))),
        })
    }

    /// Returns the current vault lock status (`Unlocked` for legacy backends).
    pub fn vault_status(&self) -> VaultStatus {
        match &self.backend {
            VaultBackend::Legacy { .. } => VaultStatus::Unlocked,
            VaultBackend::Portable(vault) => vault
                .lock()
                .map(|v| v.status())
                .unwrap_or(VaultStatus::Locked),
        }
    }

    /// Initializes a new portable vault with `pin` and leaves it unlocked.
    pub fn initialize_vault(&self, pin: &str) -> Result<(), BrowserError> {
        self.with_portable_vault(|v| v.initialize(pin))
    }

    /// Unlocks a portable vault with `pin`.
    pub fn unlock(&self, pin: &str) -> Result<(), BrowserError> {
        self.with_portable_vault(|v| v.unlock(pin))
    }

    /// Locks a portable vault and zeroizes in-memory keys and secrets.
    pub fn lock(&self) {
        if let VaultBackend::Portable(vault) = &self.backend {
            if let Ok(mut guard) = vault.lock() {
                guard.lock();
            }
        }
    }

    /// Changes the PIN of a portable vault, re-wrapping its DEK with a fresh salt and nonce.
    pub fn change_pin(&self, old_pin: &str, new_pin: &str) -> Result<(), BrowserError> {
        self.with_portable_vault(|v| v.change_pin(old_pin, new_pin))
    }

    /// Returns the number of legacy credential entries stored in `db`.
    pub fn legacy_entry_count(&self, db: &Db) -> Result<usize, BrowserError> {
        let rows = db.credentials().list().map_err(map_persistence_error)?;
        Ok(rows.len())
    }

    /// Migrates all legacy entries from `db` + `store` into the unlocked portable vault.
    ///
    /// Preserves `EntryId` and timestamps, skips already-migrated IDs idempotently,
    /// and leaves legacy entries intact until [`clear_legacy`](Self::clear_legacy) is called.
    pub fn migrate_from_legacy(
        &self,
        db: &Db,
        store: &dyn SecretStore,
    ) -> Result<MigrationReport, BrowserError> {
        let vault = self.portable_vault_unlocked()?;
        let legacy_rows = db.credentials().list().map_err(map_persistence_error)?;
        if legacy_rows.is_empty() {
            return Ok(MigrationReport::default());
        }

        let existing_ids = portable_entry_ids(vault)?;
        let mut report = MigrationReport::default();
        let mut to_insert = Vec::new();

        for row in legacy_rows {
            if existing_ids.contains(&row.id) {
                report.skipped_existing += 1;
                continue;
            }
            to_insert.push(read_legacy_entry(row, store, &mut report.missing_secrets)?);
        }

        if !to_insert.is_empty() {
            let mut guard = lock_portable(vault)?;
            guard.mutate(|meta, secrets| {
                for (entry_meta, entry_secrets) in to_insert {
                    let id = entry_meta.id;
                    meta.push(entry_meta);
                    if let Some(s) = entry_secrets {
                        secrets.insert(id, s);
                    }
                    report.migrated += 1;
                }
                Ok(())
            })?;
        }

        Ok(report)
    }

    /// Removes legacy entries that have been migrated into the portable vault
    /// from both `db` and `store`, returning the number of removed entries.
    pub fn clear_legacy(&self, db: &Db, store: &dyn SecretStore) -> Result<usize, BrowserError> {
        let vault = self.portable_vault_unlocked()?;
        let migrated_ids = portable_entry_ids(vault)?;
        let legacy_rows = db.credentials().list().map_err(map_persistence_error)?;

        let mut removed = 0;
        for row in legacy_rows {
            if !migrated_ids.contains(&row.id) {
                continue;
            }
            store
                .delete(row.id, SecretKind::Password)
                .map_err(store_error)?;
            store
                .delete(row.id, SecretKind::Totp)
                .map_err(store_error)?;
            if db
                .credentials()
                .delete(row.id)
                .map_err(map_persistence_error)?
            {
                removed += 1;
            }
        }

        Ok(removed)
    }

    /// Creates an entry. Metadata is rolled back if a secret write fails.
    pub fn save(&self, req: SaveCredential) -> Result<EntryId, BrowserError> {
        self.ensure_unlocked()?;
        let domain = validate_domain("domain", &req.domain)?;
        if req.allowed_domains.len() > MAX_ALLOWED_DOMAINS {
            return Err(invalid("too many allowed_domains"));
        }
        let allowed = req
            .allowed_domains
            .iter()
            .map(|d| validate_domain("allowed_domains", d))
            .collect::<Result<Vec<_>, _>>()?;
        let username = clean_text("username", req.username, MAX_USERNAME_LEN)?;
        let label = clean_text("label", req.label, MAX_LABEL_LEN)?;
        let password = self.resolve_new_password(req.password, req.generate_password)?;
        validate_totp(req.totp_secret.as_ref())?;

        let id = EntryId::generate(&mut OsRandom);
        let now = now_unix_secs();

        match &self.backend {
            VaultBackend::Legacy { .. } => {
                let new = NewCredential {
                    id,
                    domain,
                    allowed_domains: allowed,
                    label,
                    username,
                    has_password: password.is_some(),
                    has_totp: req.totp_secret.is_some(),
                    now_unix_secs: now,
                };
                self.with_db(|db| db.credentials().insert(&new).map(drop))?;

                let written = self.write_secrets(id, password.as_ref(), req.totp_secret.as_ref());
                if let Err(err) = written {
                    self.rollback(id);
                    return Err(err);
                }
                Ok(id)
            }
            VaultBackend::Portable(vault) => {
                let mut guard = lock_portable(vault)?;
                guard.mutate(|meta, secrets| {
                    meta.push(VaultEntryMetadata {
                        id,
                        domain,
                        allowed_domains: allowed,
                        label,
                        username,
                        has_password: password.is_some(),
                        has_totp: req.totp_secret.is_some(),
                        created_at: now,
                        updated_at: now,
                    });
                    if password.is_some() || req.totp_secret.is_some() {
                        secrets.insert(
                            id,
                            EntrySecrets {
                                password: password.map(|p| p.expose().to_owned()),
                                totp: req.totp_secret.map(|t| t.expose().to_owned()),
                            },
                        );
                    }
                    Ok(id)
                })
            }
        }
    }

    /// Lists entry metadata, optionally only entries with primary `domain`.
    pub fn list(&self, domain: Option<&str>) -> Result<Vec<CredentialSummary>, BrowserError> {
        let rows = self.list_by_optional_domain(domain)?;
        Ok(rows.into_iter().map(CredentialSummary::from).collect())
    }

    /// Updates mutable fields (`username`, `label`, `password`, `totp_secret`).
    /// `domain` and `allowed_domains` cannot be changed.
    pub fn update(&self, req: UpdateCredential) -> Result<(), BrowserError> {
        self.ensure_unlocked()?;
        let password = self.resolve_new_password(req.password, req.generate_password)?;
        validate_totp(req.totp_secret.as_ref())?;
        let new_username = req
            .username
            .map(|u| clean_text("username", Some(u), MAX_USERNAME_LEN))
            .transpose()?;
        let new_label = req
            .label
            .map(|l| clean_text("label", Some(l), MAX_LABEL_LEN))
            .transpose()?;

        match &self.backend {
            VaultBackend::Legacy { store, .. } => {
                let existing = self
                    .with_db(|db| db.credentials().get(req.entry_id))?
                    .ok_or_else(|| invalid("no matching credential"))?;

                let prev_pw = if existing.has_password && password.is_some() {
                    store.get(req.entry_id, SecretKind::Password).ok()
                } else {
                    None
                };
                let prev_totp = if existing.has_totp && req.totp_secret.is_some() {
                    store.get(req.entry_id, SecretKind::Totp).ok()
                } else {
                    None
                };

                if let Err(err) =
                    self.write_secrets(req.entry_id, password.as_ref(), req.totp_secret.as_ref())
                {
                    self.restore_secrets(
                        req.entry_id,
                        password.is_some(),
                        prev_pw.as_ref(),
                        req.totp_secret.is_some(),
                        prev_totp.as_ref(),
                    );
                    return Err(err);
                }

                let update = CredentialUpdate {
                    id: req.entry_id,
                    label: new_label.unwrap_or(existing.label),
                    username: new_username.unwrap_or(existing.username),
                    has_password: existing.has_password || password.is_some(),
                    has_totp: existing.has_totp || req.totp_secret.is_some(),
                    now_unix_secs: now_unix_secs(),
                };
                if let Err(err) = self.with_db(|db| db.credentials().update(&update).map(drop)) {
                    self.restore_secrets(
                        req.entry_id,
                        password.is_some(),
                        prev_pw.as_ref(),
                        req.totp_secret.is_some(),
                        prev_totp.as_ref(),
                    );
                    return Err(err);
                }
                Ok(())
            }
            VaultBackend::Portable(vault) => {
                let mut guard = lock_portable(vault)?;
                guard.mutate(|meta, secrets| {
                    let entry = meta
                        .iter_mut()
                        .find(|m| m.id == req.entry_id)
                        .ok_or_else(|| invalid("no matching credential"))?;
                    if let Some(label) = new_label {
                        entry.label = label;
                    }
                    if let Some(username) = new_username {
                        entry.username = username;
                    }
                    if password.is_some() {
                        entry.has_password = true;
                    }
                    if req.totp_secret.is_some() {
                        entry.has_totp = true;
                    }
                    entry.updated_at = now_unix_secs();

                    if password.is_some() || req.totp_secret.is_some() {
                        let entry_secrets = secrets.entry(req.entry_id).or_default();
                        if let Some(pw) = password {
                            entry_secrets.password = Some(pw.expose().to_owned());
                        }
                        if let Some(totp) = req.totp_secret {
                            entry_secrets.totp = Some(totp.expose().to_owned());
                        }
                    }
                    Ok(())
                })
            }
        }
    }

    /// Deletes an entry's metadata and secrets.
    pub fn delete(&self, entry_id: EntryId) -> Result<(), BrowserError> {
        self.ensure_unlocked()?;
        match &self.backend {
            VaultBackend::Legacy { store, .. } => {
                let existed = self.with_db(|db| db.credentials().delete(entry_id))?;
                if !existed {
                    return Err(invalid("no matching credential"));
                }
                store
                    .delete(entry_id, SecretKind::Password)
                    .map_err(store_error)?;
                store
                    .delete(entry_id, SecretKind::Totp)
                    .map_err(store_error)?;
                Ok(())
            }
            VaultBackend::Portable(vault) => {
                let mut guard = lock_portable(vault)?;
                guard.mutate(|meta, secrets| {
                    let pos = meta
                        .iter()
                        .position(|m| m.id == entry_id)
                        .ok_or_else(|| invalid("no matching credential"))?;
                    meta.remove(pos);
                    secrets.remove(&entry_id);
                    Ok(())
                })
            }
        }
    }

    /// Resolves the value to type for `req`, using the current clock for OTPs.
    pub fn resolve(&self, req: &ResolveRequest) -> Result<ResolvedCredential, BrowserError> {
        self.resolve_at(req, now_unix_secs().unsigned_abs())
    }

    /// Like [`resolve`](Self::resolve) with an explicit Unix time for OTPs.
    pub fn resolve_at(
        &self,
        req: &ResolveRequest,
        unix_time: u64,
    ) -> Result<ResolvedCredential, BrowserError> {
        self.ensure_unlocked()?;
        let entry = self.select_entry(req)?;
        let value = match req.kind {
            CredentialKind::Username => {
                let name = entry.username.clone().ok_or_else(|| missing("username"))?;
                SecretValue::new(name)
            }
            CredentialKind::Password => {
                require(entry.has_password, "password")?;
                self.read_secret(entry.id, SecretKind::Password)?
            }
            CredentialKind::Otp => {
                require(entry.has_totp, "totp secret")?;
                let seed = self.read_secret(entry.id, SecretKind::Totp)?;
                let code = Totp::code(seed.expose(), unix_time)
                    .map_err(|_| invalid("stored totp secret is invalid"))?;
                SecretValue::new(code)
            }
        };
        Ok(ResolvedCredential {
            entry_id: entry.id,
            value,
        })
    }

    fn select_entry(&self, req: &ResolveRequest) -> Result<Credential, BrowserError> {
        let host = https_host(&req.tab_url).map_err(|e| match e {
            OriginError::Insecure => denied("tab is not https"),
            OriginError::Invalid => invalid("tab url is not a valid origin"),
        })?;
        let permitted = self.permitted_entries(&host, req.domain.as_deref())?;
        let mut matches: Vec<Credential> = permitted
            .into_iter()
            .filter(|c| req.entry_id.is_none_or(|id| c.id == id))
            .filter(|c| {
                req.username.as_deref().is_none_or(|u| {
                    c.username
                        .as_deref()
                        .is_some_and(|n| n.eq_ignore_ascii_case(u.trim()))
                })
            })
            .collect();
        match matches.len() {
            1 => Ok(matches.remove(0)),
            0 => self.not_found_error(req.entry_id),
            _ => Err(ambiguous(&matches)),
        }
    }

    /// Entries usable on `host`, honoring the optional domain override.
    fn permitted_entries(
        &self,
        host: &str,
        override_domain: Option<&str>,
    ) -> Result<Vec<Credential>, BrowserError> {
        let candidates = self.list_by_optional_domain(override_domain)?;
        let had_candidates = !candidates.is_empty();
        let permitted: Vec<Credential> = candidates
            .into_iter()
            .filter(|c| entry_allows_host(c, host))
            .collect();
        if override_domain.is_some() && had_candidates && permitted.is_empty() {
            return Err(denied("tab host is not allowed for this domain"));
        }
        Ok(permitted)
    }

    fn list_by_optional_domain(
        &self,
        domain: Option<&str>,
    ) -> Result<Vec<Credential>, BrowserError> {
        match &self.backend {
            VaultBackend::Legacy { .. } => self.with_db(|db| match domain {
                Some(d) => db.credentials().list_by_domain(d),
                None => db.credentials().list(),
            }),
            VaultBackend::Portable(vault) => {
                let guard = lock_portable(vault)?;
                let normalized = domain.map(normalize_domain);
                let mut rows = guard.list_metadata();
                if let Some(ref target) = normalized {
                    rows.retain(|c| c.domain == *target);
                }
                rows.sort_by(|a, b| {
                    a.created_at
                        .cmp(&b.created_at)
                        .then_with(|| a.id.as_str().cmp(b.id.as_str()))
                });
                Ok(rows)
            }
        }
    }

    fn not_found_error(&self, entry_id: Option<EntryId>) -> Result<Credential, BrowserError> {
        if let Some(id) = entry_id {
            let exists = match &self.backend {
                VaultBackend::Legacy { .. } => {
                    self.with_db(|db| db.credentials().get(id))?.is_some()
                }
                VaultBackend::Portable(vault) => {
                    let guard = lock_portable(vault)?;
                    guard.list_metadata().iter().any(|c| c.id == id)
                }
            };
            if exists {
                return Err(denied("entry is not allowed for this tab host"));
            }
        }
        Err(invalid("no matching credential"))
    }

    fn resolve_new_password(
        &self,
        password: Option<SecretValue>,
        generate: bool,
    ) -> Result<Option<SecretValue>, BrowserError> {
        match (password, generate) {
            (Some(_), true) => Err(invalid("password and generate_password are exclusive")),
            (Some(p), false) => {
                validate_password(&p)?;
                Ok(Some(p))
            }
            (None, true) => generate_password()
                .map(Some)
                .map_err(|_| BrowserError::EngineError {
                    detail: "password generation failed".to_owned(),
                }),
            (None, false) => Ok(None),
        }
    }

    fn write_secrets(
        &self,
        id: EntryId,
        password: Option<&SecretValue>,
        totp: Option<&SecretValue>,
    ) -> Result<(), BrowserError> {
        self.write_secret(id, SecretKind::Password, password)?;
        self.write_secret(id, SecretKind::Totp, totp)
    }

    fn write_secret(
        &self,
        id: EntryId,
        kind: SecretKind,
        value: Option<&SecretValue>,
    ) -> Result<(), BrowserError> {
        let VaultBackend::Legacy { store, .. } = &self.backend else {
            return Err(metadata_failure());
        };
        match value {
            Some(v) => store.set(id, kind, v).map_err(store_error),
            None => Ok(()),
        }
    }

    fn read_secret(&self, id: EntryId, kind: SecretKind) -> Result<SecretValue, BrowserError> {
        match &self.backend {
            VaultBackend::Legacy { store, .. } => store.get(id, kind).map_err(store_error),
            VaultBackend::Portable(vault) => {
                let guard = lock_portable(vault)?;
                guard
                    .get_secret(id, kind)?
                    .ok_or_else(|| invalid("credential secret not found"))
            }
        }
    }

    fn restore_secrets(
        &self,
        id: EntryId,
        wrote_pw: bool,
        prev_pw: Option<&SecretValue>,
        wrote_totp: bool,
        prev_totp: Option<&SecretValue>,
    ) {
        let VaultBackend::Legacy { store, .. } = &self.backend else {
            return;
        };
        if wrote_pw {
            match prev_pw {
                Some(v) => {
                    let _ = store.set(id, SecretKind::Password, v);
                }
                None => {
                    let _ = store.delete(id, SecretKind::Password);
                }
            }
        }
        if wrote_totp {
            match prev_totp {
                Some(v) => {
                    let _ = store.set(id, SecretKind::Totp, v);
                }
                None => {
                    let _ = store.delete(id, SecretKind::Totp);
                }
            }
        }
    }

    fn rollback(&self, id: EntryId) {
        if let VaultBackend::Legacy { store, .. } = &self.backend {
            let _ = store.delete(id, SecretKind::Password);
            let _ = store.delete(id, SecretKind::Totp);
            let _ = self.with_db(|db| db.credentials().delete(id));
        }
    }

    fn portable_vault_unlocked(&self) -> Result<&Mutex<PortableVault>, BrowserError> {
        let VaultBackend::Portable(vault) = &self.backend else {
            return Err(invalid(
                "vault management is only supported for portable vaults",
            ));
        };
        self.ensure_unlocked()?;
        Ok(vault)
    }

    fn ensure_unlocked(&self) -> Result<(), BrowserError> {
        if self.vault_status() != VaultStatus::Unlocked {
            return Err(BrowserError::VaultLocked);
        }
        Ok(())
    }

    fn with_portable_vault<T>(
        &self,
        f: impl FnOnce(&mut PortableVault) -> Result<T, BrowserError>,
    ) -> Result<T, BrowserError> {
        match &self.backend {
            VaultBackend::Legacy { .. } => Err(invalid(
                "vault management is only supported for portable vaults",
            )),
            VaultBackend::Portable(vault) => {
                let mut guard = lock_portable(vault)?;
                f(&mut guard)
            }
        }
    }

    fn with_db<T>(
        &self,
        f: impl FnOnce(&Db) -> Result<T, PersistenceError>,
    ) -> Result<T, BrowserError> {
        let VaultBackend::Legacy { db, .. } = &self.backend else {
            return Err(metadata_failure());
        };
        let guard: MutexGuard<'_, Db> = db.lock().map_err(|_| {
            tracing::error!("credential metadata db mutex poisoned");
            metadata_failure()
        })?;
        f(&guard).map_err(map_persistence_error)
    }
}

fn portable_entry_ids(
    vault: &Mutex<PortableVault>,
) -> Result<std::collections::HashSet<EntryId>, BrowserError> {
    let guard = lock_portable(vault)?;
    Ok(guard.list_metadata().into_iter().map(|m| m.id).collect())
}

fn read_legacy_entry(
    row: Credential,
    store: &dyn SecretStore,
    missing_secrets: &mut usize,
) -> Result<(VaultEntryMetadata, Option<EntrySecrets>), BrowserError> {
    let password = read_legacy_secret(
        store,
        row.id,
        SecretKind::Password,
        row.has_password,
        missing_secrets,
    )?;
    let totp = read_legacy_secret(
        store,
        row.id,
        SecretKind::Totp,
        row.has_totp,
        missing_secrets,
    )?;
    let meta = VaultEntryMetadata {
        id: row.id,
        domain: row.domain,
        allowed_domains: row.allowed_domains,
        label: row.label,
        username: row.username,
        has_password: password.is_some(),
        has_totp: totp.is_some(),
        created_at: row.created_at,
        updated_at: row.updated_at,
    };
    let secrets = (password.is_some() || totp.is_some()).then(|| EntrySecrets {
        password: password.map(|s| s.expose().to_owned()),
        totp: totp.map(|s| s.expose().to_owned()),
    });
    Ok((meta, secrets))
}

fn read_legacy_secret(
    store: &dyn SecretStore,
    id: EntryId,
    kind: SecretKind,
    expected: bool,
    missing_secrets: &mut usize,
) -> Result<Option<SecretValue>, BrowserError> {
    if !expected {
        return Ok(None);
    }
    match store.get(id, kind) {
        Ok(val) => Ok(Some(val)),
        Err(StoreError::NotFound) => {
            *missing_secrets += 1;
            Ok(None)
        }
        Err(StoreError::Unavailable) => Err(store_error(StoreError::Unavailable)),
    }
}

fn map_persistence_error(err: PersistenceError) -> BrowserError {
    match err {
        PersistenceError::InvalidCredential { reason, .. } => invalid(&reason),
        PersistenceError::CredentialNotFound { .. } => invalid("no matching credential"),
        other => {
            tracing::error!(error = %other, "credential metadata db failure");
            metadata_failure()
        }
    }
}

fn lock_portable(
    vault: &Mutex<PortableVault>,
) -> Result<MutexGuard<'_, PortableVault>, BrowserError> {
    vault.lock().map_err(|_| {
        tracing::error!("portable vault mutex poisoned");
        metadata_failure()
    })
}

fn entry_allows_host(entry: &Credential, host: &str) -> bool {
    host_matches(&entry.domain, host) || entry.allowed_domains.iter().any(|d| host_matches(d, host))
}

fn normalize_domain(raw: &str) -> String {
    raw.trim().trim_end_matches('.').to_ascii_lowercase()
}

fn validate_domain(field: &str, raw: &str) -> Result<String, BrowserError> {
    let d = normalize_domain(raw);
    let host_chars = d
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.');
    if d.is_empty() || d.len() > MAX_DOMAIN_LEN || !host_chars || d.starts_with('.') {
        return Err(invalid(&format!("{field} must be a host name")));
    }
    Ok(d)
}

fn clean_text(
    field: &str,
    value: Option<String>,
    max: usize,
) -> Result<Option<String>, BrowserError> {
    let Some(v) = value else { return Ok(None) };
    let v = v.trim().to_owned();
    if v.chars().count() > max || v.chars().any(char::is_control) {
        return Err(invalid(&format!(
            "{field} is too long or has control characters"
        )));
    }
    Ok(if v.is_empty() { None } else { Some(v) })
}

fn validate_password(p: &SecretValue) -> Result<(), BrowserError> {
    if p.expose().is_empty() || p.expose().len() > MAX_PASSWORD_LEN {
        return Err(invalid("password length out of bounds"));
    }
    Ok(())
}

fn validate_totp(secret: Option<&SecretValue>) -> Result<(), BrowserError> {
    let Some(s) = secret else { return Ok(()) };
    if s.expose().len() > MAX_TOTP_SECRET_LEN || Totp::code(s.expose(), 0).is_err() {
        return Err(invalid("totp_secret must be a valid base32 secret"));
    }
    Ok(())
}

fn ambiguous(matches: &[Credential]) -> BrowserError {
    let names: Vec<&str> = matches
        .iter()
        .map(|c| c.username.as_deref().unwrap_or("(no username)"))
        .collect();
    invalid(&format!(
        "multiple credentials match; select one by username or entry_id: {}",
        names.join(", ")
    ))
}

fn require(present: bool, what: &str) -> Result<(), BrowserError> {
    if present {
        Ok(())
    } else {
        Err(missing(what))
    }
}

fn missing(what: &str) -> BrowserError {
    invalid(&format!("credential has no {what}"))
}

fn invalid(message: &str) -> BrowserError {
    BrowserError::InvalidArgument {
        message: message.to_owned(),
    }
}

fn denied(reason: &str) -> BrowserError {
    BrowserError::PermissionDenied {
        action: format!("{FILL_ACTION} ({reason})"),
    }
}

fn store_error(err: StoreError) -> BrowserError {
    match err {
        StoreError::NotFound => invalid("credential secret not found"),
        StoreError::Unavailable => BrowserError::EngineError {
            detail: "secret store unavailable".to_owned(),
        },
    }
}

fn metadata_failure() -> BrowserError {
    BrowserError::EngineError {
        detail: "credential metadata store failed".to_owned(),
    }
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
