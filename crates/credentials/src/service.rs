//! [`CredentialService`]: orchestrates SQLite metadata and keychain secrets.
//!
//! Error mapping reuses the stable `BrowserError` codes: bad input, missing
//! entries, ambiguity and missing secret kinds are `INVALID_ARGUMENT`; https
//! or domain violations are `PERMISSION_DENIED`; keychain/SQLite failures are
//! `ENGINE_ERROR`. No error message ever contains secret material.

use std::fmt;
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

/// Credential vault: SQLite metadata plus OS-keychain secrets.
pub struct CredentialService {
    db: Mutex<Db>,
    store: Arc<dyn SecretStore>,
}

impl fmt::Debug for CredentialService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialService").finish_non_exhaustive()
    }
}

impl CredentialService {
    /// Creates a service over `db` (its own connection) and `store`.
    pub fn new(db: Db, store: Arc<dyn SecretStore>) -> Self {
        Self {
            db: Mutex::new(db),
            store,
        }
    }

    /// Creates an entry. Metadata is rolled back if a secret write fails.
    pub fn save(&self, req: SaveCredential) -> Result<EntryId, BrowserError> {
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
        let new = NewCredential {
            id,
            domain,
            allowed_domains: allowed,
            label,
            username,
            has_password: password.is_some(),
            has_totp: req.totp_secret.is_some(),
            now_unix_secs: now_unix_secs(),
        };
        self.with_db(|db| db.credentials().insert(&new).map(drop))?;

        let written = self.write_secrets(id, password.as_ref(), req.totp_secret.as_ref());
        if let Err(err) = written {
            self.rollback(id);
            return Err(err);
        }
        Ok(id)
    }

    /// Lists entry metadata, optionally only entries with primary `domain`.
    pub fn list(&self, domain: Option<&str>) -> Result<Vec<CredentialSummary>, BrowserError> {
        let rows = self.list_by_optional_domain(domain)?;
        Ok(rows.into_iter().map(CredentialSummary::from).collect())
    }

    /// Updates mutable fields (`username`, `label`, `password`, `totp_secret`).
    /// `domain` and `allowed_domains` cannot be changed.
    pub fn update(&self, req: UpdateCredential) -> Result<(), BrowserError> {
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

        let existing = self
            .with_db(|db| db.credentials().get(req.entry_id))?
            .ok_or_else(|| invalid("no matching credential"))?;

        let prev_pw = if existing.has_password && password.is_some() {
            self.store.get(req.entry_id, SecretKind::Password).ok()
        } else {
            None
        };
        let prev_totp = if existing.has_totp && req.totp_secret.is_some() {
            self.store.get(req.entry_id, SecretKind::Totp).ok()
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

    /// Deletes an entry's SQLite metadata and keychain secrets.
    pub fn delete(&self, entry_id: EntryId) -> Result<(), BrowserError> {
        let existed = self.with_db(|db| db.credentials().delete(entry_id))?;
        if !existed {
            return Err(invalid("no matching credential"));
        }
        self.store
            .delete(entry_id, SecretKind::Password)
            .map_err(store_error)?;
        self.store
            .delete(entry_id, SecretKind::Totp)
            .map_err(store_error)?;
        Ok(())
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
        self.with_db(|db| match domain {
            Some(d) => db.credentials().list_by_domain(d),
            None => db.credentials().list(),
        })
    }

    fn not_found_error(&self, entry_id: Option<EntryId>) -> Result<Credential, BrowserError> {
        if let Some(id) = entry_id {
            let exists = self.with_db(|db| db.credentials().get(id))?.is_some();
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
        match value {
            Some(v) => self.store.set(id, kind, v).map_err(store_error),
            None => Ok(()),
        }
    }

    fn read_secret(&self, id: EntryId, kind: SecretKind) -> Result<SecretValue, BrowserError> {
        self.store.get(id, kind).map_err(store_error)
    }

    fn restore_secrets(
        &self,
        id: EntryId,
        wrote_pw: bool,
        prev_pw: Option<&SecretValue>,
        wrote_totp: bool,
        prev_totp: Option<&SecretValue>,
    ) {
        if wrote_pw {
            match prev_pw {
                Some(v) => {
                    let _ = self.store.set(id, SecretKind::Password, v);
                }
                None => {
                    let _ = self.store.delete(id, SecretKind::Password);
                }
            }
        }
        if wrote_totp {
            match prev_totp {
                Some(v) => {
                    let _ = self.store.set(id, SecretKind::Totp, v);
                }
                None => {
                    let _ = self.store.delete(id, SecretKind::Totp);
                }
            }
        }
    }

    fn rollback(&self, id: EntryId) {
        let _ = self.store.delete(id, SecretKind::Password);
        let _ = self.store.delete(id, SecretKind::Totp);
        let _ = self.with_db(|db| db.credentials().delete(id));
    }

    fn with_db<T>(
        &self,
        f: impl FnOnce(&Db) -> Result<T, PersistenceError>,
    ) -> Result<T, BrowserError> {
        let guard: MutexGuard<'_, Db> = self.db.lock().map_err(|_| {
            tracing::error!("credential metadata db mutex poisoned");
            metadata_failure()
        })?;
        f(&guard).map_err(|err| match err {
            PersistenceError::InvalidCredential { reason, .. } => invalid(&reason),
            PersistenceError::CredentialNotFound { .. } => invalid("no matching credential"),
            other => {
                tracing::error!(error = %other, "credential metadata db failure");
                metadata_failure()
            }
        })
    }
}

fn entry_allows_host(entry: &Credential, host: &str) -> bool {
    host_matches(&entry.domain, host) || entry.allowed_domains.iter().any(|d| host_matches(d, host))
}

fn validate_domain(field: &str, raw: &str) -> Result<String, BrowserError> {
    let d = raw.trim().trim_end_matches('.').to_ascii_lowercase();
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
