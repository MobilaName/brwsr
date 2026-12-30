//! Portable PIN-protected credential vault (`vault.brwsr`) file format,
//! atomic `.bak` persistence, and [`PortableVault`] session state machine.

use std::collections::HashMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use browser_domain::{BrowserError, EntryId};
use persistence::Credential;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::secret::{SecretKind, SecretValue};
use crate::vault_crypto::{
    decrypt_secrets, derive_kek, encrypt_secrets, generate_dek, generate_nonce, generate_salt,
    unwrap_dek, validate_pin, wrap_dek, VaultCryptoError, VaultKdfParams,
};

const VAULT_MAGIC: &str = "BRWSR_VAULT";
const VAULT_VERSION: u32 = 1;

type SecretMap = HashMap<EntryId, EntrySecrets>;
type UnlockedData = (Zeroizing<[u8; 32]>, SecretMap);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KdfSection {
    params: VaultKdfParams,
    salt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CipherBlob {
    nonce: String,
    ciphertext: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VaultFileV1 {
    magic: String,
    version: u32,
    kdf: KdfSection,
    dek_wrap: CipherBlob,
    metadata: Vec<VaultEntryMetadata>,
    secrets_payload: CipherBlob,
}

/// Current lock state of a [`PortableVault`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultStatus {
    /// No `vault.brwsr` file exists yet.
    Uninitialized,
    /// Vault file exists, but key material is not loaded in memory.
    Locked,
    /// Vault is unlocked with DEK and decrypted secrets in memory.
    Unlocked,
}

/// Non-secret credential metadata stored in the unencrypted envelope section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultEntryMetadata {
    /// Opaque entry identifier.
    pub id: EntryId,
    /// Primary domain, lowercase.
    pub domain: String,
    /// Extra allowed domains, lowercase.
    pub allowed_domains: Vec<String>,
    /// Optional human label.
    pub label: Option<String>,
    /// Optional login name or email.
    pub username: Option<String>,
    /// Whether a password secret is stored.
    pub has_password: bool,
    /// Whether a TOTP secret is stored.
    pub has_totp: bool,
    /// Creation timestamp (Unix seconds).
    pub created_at: i64,
    /// Last-updated timestamp (Unix seconds).
    pub updated_at: i64,
}

impl From<Credential> for VaultEntryMetadata {
    fn from(c: Credential) -> Self {
        Self {
            id: c.id,
            domain: c.domain,
            allowed_domains: c.allowed_domains,
            label: c.label,
            username: c.username,
            has_password: c.has_password,
            has_totp: c.has_totp,
            created_at: c.created_at,
            updated_at: c.updated_at,
        }
    }
}

impl From<&VaultEntryMetadata> for Credential {
    fn from(m: &VaultEntryMetadata) -> Self {
        Self {
            id: m.id,
            domain: m.domain.clone(),
            allowed_domains: m.allowed_domains.clone(),
            label: m.label.clone(),
            username: m.username.clone(),
            has_password: m.has_password,
            has_totp: m.has_totp,
            created_at: m.created_at,
            updated_at: m.updated_at,
        }
    }
}

/// Secret material for a single credential entry, zeroized on drop.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct EntrySecrets {
    /// Account password.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// Base32 TOTP shared secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totp: Option<String>,
}

impl fmt::Debug for EntrySecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EntrySecrets")
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("totp", &self.totp.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl Drop for EntrySecrets {
    fn drop(&mut self) {
        self.password.zeroize();
        self.totp.zeroize();
    }
}

/// Session state machine and persistence manager for `vault.brwsr`.
pub struct PortableVault {
    path: PathBuf,
    status: VaultStatus,
    kdf_params: VaultKdfParams,
    envelope: Option<VaultFileV1>,
    metadata: Vec<VaultEntryMetadata>,
    dek: Option<Zeroizing<[u8; 32]>>,
    secrets: HashMap<EntryId, EntrySecrets>,
}

impl fmt::Debug for PortableVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PortableVault")
            .field("path", &self.path)
            .field("status", &self.status)
            .field("metadata_len", &self.metadata.len())
            .field("dek", &self.dek.as_ref().map(|_| "<redacted>"))
            .field("secrets_len", &self.secrets.len())
            .finish()
    }
}

impl Drop for PortableVault {
    fn drop(&mut self) {
        self.lock();
    }
}

impl PortableVault {
    /// Opens an existing `vault.brwsr` (in `Locked` state) or prepares an `Uninitialized` vault.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, BrowserError> {
        let path = path.into();
        if !path.exists() {
            return Ok(Self {
                path,
                status: VaultStatus::Uninitialized,
                kdf_params: VaultKdfParams::default(),
                envelope: None,
                metadata: Vec::new(),
                dek: None,
                secrets: HashMap::new(),
            });
        }

        let bytes =
            fs::read(&path).map_err(|e| engine_err(format!("failed to read vault: {e}")))?;
        let envelope: VaultFileV1 = serde_json::from_slice(&bytes)
            .map_err(|e| engine_err(format!("invalid vault format: {e}")))?;
        if envelope.magic != VAULT_MAGIC || envelope.version != VAULT_VERSION {
            return Err(engine_err("unsupported vault magic or version"));
        }

        let metadata = envelope.metadata.clone();
        let kdf_params = envelope.kdf.params;
        Ok(Self {
            path,
            status: VaultStatus::Locked,
            kdf_params,
            envelope: Some(envelope),
            metadata,
            dek: None,
            secrets: HashMap::new(),
        })
    }

    /// Current lock status.
    pub fn status(&self) -> VaultStatus {
        self.status
    }

    /// Path to `vault.brwsr`.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Overrides Argon2id parameters for fast unit tests.
    #[cfg(test)]
    pub(crate) fn set_kdf_params_for_test(&mut self, params: VaultKdfParams) {
        self.kdf_params = params;
    }

    /// Initializes a new `vault.brwsr` protected by `pin`, leaving the vault `Unlocked`.
    pub fn initialize(&mut self, pin: &str) -> Result<(), BrowserError> {
        if self.status != VaultStatus::Uninitialized {
            return Err(BrowserError::InvalidArgument {
                message: "vault is already initialized".into(),
            });
        }
        validate_pin(pin)?;

        let salt = generate_salt()?;
        let wrap_nonce = generate_nonce()?;
        let payload_nonce = generate_nonce()?;
        let dek = generate_dek()?;
        let (kdf, dek_wrap) = wrap_dek_section(pin, &salt, &wrap_nonce, self.kdf_params, &dek)?;

        let empty_secrets = SecretMap::new();
        let envelope = seal_envelope(
            kdf,
            dek_wrap,
            Vec::new(),
            &payload_nonce,
            &dek,
            &empty_secrets,
        )?;
        write_vault_atomic(&self.path, &envelope)?;

        self.envelope = Some(envelope);
        self.metadata.clear();
        self.secrets.clear();
        self.dek = Some(dek);
        self.status = VaultStatus::Unlocked;
        Ok(())
    }

    /// Unlocks an existing vault using `pin`.
    pub fn unlock(&mut self, pin: &str) -> Result<(), BrowserError> {
        match self.status {
            VaultStatus::Uninitialized => {
                return Err(BrowserError::InvalidArgument {
                    message: "vault is not initialized".into(),
                });
            }
            VaultStatus::Unlocked => return Ok(()),
            VaultStatus::Locked => {}
        }

        let envelope = self
            .envelope
            .as_ref()
            .ok_or_else(|| engine_err("vault envelope missing"))?;
        let (dek, secrets) = decrypt_envelope(envelope, pin)?;

        self.dek = Some(dek);
        self.secrets = secrets;
        self.status = VaultStatus::Unlocked;
        Ok(())
    }

    /// Locks the vault and explicitly zeroizes in-memory DEK and secrets.
    pub fn lock(&mut self) {
        if let Some(mut dek) = self.dek.take() {
            dek.zeroize();
        }
        self.secrets.clear();
        if self.status == VaultStatus::Unlocked {
            self.status = VaultStatus::Locked;
        }
    }

    /// Changes the vault PIN, re-wrapping the existing DEK with a fresh salt and nonce.
    pub fn change_pin(&mut self, old_pin: &str, new_pin: &str) -> Result<(), BrowserError> {
        if self.status == VaultStatus::Uninitialized {
            return Err(BrowserError::InvalidArgument {
                message: "vault is not initialized".into(),
            });
        }
        let envelope = self
            .envelope
            .as_ref()
            .ok_or_else(|| engine_err("vault envelope missing"))?;

        let dek = unwrap_envelope_dek(envelope, old_pin)?;
        validate_pin(new_pin)?;

        let new_salt = generate_salt()?;
        let new_wrap_nonce = generate_nonce()?;
        let (kdf, dek_wrap) =
            wrap_dek_section(new_pin, &new_salt, &new_wrap_nonce, self.kdf_params, &dek)?;

        let mut updated = envelope.clone();
        updated.kdf = kdf;
        updated.dek_wrap = dek_wrap;

        write_vault_atomic(&self.path, &updated)?;
        self.envelope = Some(updated);
        Ok(())
    }

    /// Lists non-secret metadata records (succeeds even when `Locked` or `Uninitialized`).
    pub fn list_metadata(&self) -> Vec<Credential> {
        self.metadata.iter().map(Credential::from).collect()
    }

    /// Reads a single secret while `Unlocked`; returns `VaultLocked` otherwise.
    pub fn get_secret(
        &self,
        id: EntryId,
        kind: SecretKind,
    ) -> Result<Option<SecretValue>, BrowserError> {
        if self.status != VaultStatus::Unlocked {
            return Err(BrowserError::VaultLocked);
        }
        let value = self.secrets.get(&id).and_then(|entry| match kind {
            SecretKind::Password => entry.password.as_ref(),
            SecretKind::Totp => entry.totp.as_ref(),
        });
        Ok(value.cloned().map(SecretValue::new))
    }

    /// Atomically mutates metadata and secrets while `Unlocked`, writing `vault.brwsr` + `.bak`.
    pub fn mutate<R>(
        &mut self,
        f: impl FnOnce(
            &mut Vec<VaultEntryMetadata>,
            &mut HashMap<EntryId, EntrySecrets>,
        ) -> Result<R, BrowserError>,
    ) -> Result<R, BrowserError> {
        if self.status != VaultStatus::Unlocked {
            return Err(BrowserError::VaultLocked);
        }
        let dek = self.dek.as_ref().ok_or(BrowserError::VaultLocked)?;
        let current_env = self
            .envelope
            .as_ref()
            .ok_or_else(|| engine_err("vault envelope missing"))?;

        let mut next_meta = self.metadata.clone();
        let mut next_secrets = self.secrets.clone();
        let result = f(&mut next_meta, &mut next_secrets)?;

        let payload_nonce = generate_nonce()?;
        let new_env = seal_envelope(
            current_env.kdf.clone(),
            current_env.dek_wrap.clone(),
            next_meta.clone(),
            &payload_nonce,
            dek,
            &next_secrets,
        )?;
        write_vault_atomic(&self.path, &new_env)?;

        self.envelope = Some(new_env);
        self.metadata = next_meta;
        self.secrets = next_secrets;
        Ok(result)
    }
}

fn decode_fixed<const N: usize>(encoded: &str, label: &str) -> Result<[u8; N], BrowserError> {
    let bytes = B64
        .decode(encoded)
        .map_err(|e| engine_err(format!("invalid base64 for {label}: {e}")))?;
    bytes
        .try_into()
        .map_err(|_| engine_err(format!("invalid length for {label}")))
}

fn decode_vec(encoded: &str, label: &str) -> Result<Vec<u8>, BrowserError> {
    B64.decode(encoded)
        .map_err(|e| engine_err(format!("invalid base64 for {label}: {e}")))
}

fn unwrap_envelope_dek(
    envelope: &VaultFileV1,
    pin: &str,
) -> Result<Zeroizing<[u8; 32]>, BrowserError> {
    let salt: [u8; 16] = decode_fixed(&envelope.kdf.salt, "kdf.salt")?;
    let wrap_nonce: [u8; 24] = decode_fixed(&envelope.dek_wrap.nonce, "dek_wrap.nonce")?;
    let wrapped_dek = decode_vec(&envelope.dek_wrap.ciphertext, "dek_wrap.ciphertext")?;
    let kek = derive_kek(pin, &salt, envelope.kdf.params)?;
    unwrap_dek(&kek, &wrapped_dek, &wrap_nonce).map_err(map_decrypt_err)
}

fn decrypt_envelope(envelope: &VaultFileV1, pin: &str) -> Result<UnlockedData, BrowserError> {
    let dek = unwrap_envelope_dek(envelope, pin)?;
    let payload_nonce: [u8; 24] =
        decode_fixed(&envelope.secrets_payload.nonce, "secrets_payload.nonce")?;
    let ciphertext = decode_vec(
        &envelope.secrets_payload.ciphertext,
        "secrets_payload.ciphertext",
    )?;
    let aad = compute_aad(&envelope.magic, envelope.version, &envelope.metadata)?;
    let plain_secrets =
        decrypt_secrets(&dek, &payload_nonce, &ciphertext, &aad).map_err(map_decrypt_err)?;
    let secrets: SecretMap = serde_json::from_slice(&plain_secrets)
        .map_err(|e| engine_err(format!("corrupted vault secrets payload: {e}")))?;

    Ok((dek, secrets))
}

fn map_decrypt_err(err: VaultCryptoError) -> BrowserError {
    match err {
        VaultCryptoError::DecryptFailed => BrowserError::InvalidArgument {
            message: "invalid PIN or corrupted vault".into(),
        },
        other => other.into(),
    }
}

fn engine_err(detail: impl Into<String>) -> BrowserError {
    BrowserError::EngineError {
        detail: detail.into(),
    }
}

fn compute_aad(
    magic: &str,
    version: u32,
    metadata: &[VaultEntryMetadata],
) -> Result<Vec<u8>, BrowserError> {
    serde_json::to_vec(&(magic, version, metadata))
        .map_err(|e| engine_err(format!("failed to serialize vault AAD: {e}")))
}

fn wrap_dek_section(
    pin: &str,
    salt: &[u8; 16],
    wrap_nonce: &[u8; 24],
    kdf_params: VaultKdfParams,
    dek: &[u8; 32],
) -> Result<(KdfSection, CipherBlob), BrowserError> {
    let kek = derive_kek(pin, salt, kdf_params)?;
    let wrapped_dek = wrap_dek(&kek, dek, wrap_nonce)?;
    Ok((
        KdfSection {
            params: kdf_params,
            salt: B64.encode(salt),
        },
        CipherBlob {
            nonce: B64.encode(wrap_nonce),
            ciphertext: B64.encode(wrapped_dek),
        },
    ))
}

fn seal_envelope(
    kdf: KdfSection,
    dek_wrap: CipherBlob,
    metadata: Vec<VaultEntryMetadata>,
    payload_nonce: &[u8; 24],
    dek: &[u8; 32],
    secrets: &SecretMap,
) -> Result<VaultFileV1, BrowserError> {
    let aad = compute_aad(VAULT_MAGIC, VAULT_VERSION, &metadata)?;
    let plain_secrets = Zeroizing::new(
        serde_json::to_vec(secrets)
            .map_err(|e| engine_err(format!("failed to serialize vault secrets: {e}")))?,
    );
    let ciphertext = encrypt_secrets(dek, payload_nonce, &plain_secrets, &aad)?;

    Ok(VaultFileV1 {
        magic: VAULT_MAGIC.to_owned(),
        version: VAULT_VERSION,
        kdf,
        dek_wrap,
        metadata,
        secrets_payload: CipherBlob {
            nonce: B64.encode(payload_nonce),
            ciphertext: B64.encode(ciphertext),
        },
    })
}

fn sibling_path(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn set_owner_only_permissions(path: &Path) -> Result<(), BrowserError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|e| engine_err(format!("failed to set vault permissions: {e}")))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn open_private_write_file(path: &Path) -> Result<fs::File, BrowserError> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
        .map_err(|e| engine_err(format!("failed to open temp vault file: {e}")))
}

fn write_vault_atomic(path: &Path, envelope: &VaultFileV1) -> Result<(), BrowserError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| engine_err(format!("failed to create vault directory: {e}")))?;
        }
    }

    let json = serde_json::to_vec_pretty(envelope)
        .map_err(|e| engine_err(format!("failed to serialize vault: {e}")))?;

    let tmp_path = sibling_path(path, ".tmp");
    {
        let mut file = open_private_write_file(&tmp_path)?;
        file.write_all(&json)
            .map_err(|e| engine_err(format!("failed to write temp vault: {e}")))?;
        file.sync_all()
            .map_err(|e| engine_err(format!("failed to sync temp vault: {e}")))?;
    }
    set_owner_only_permissions(&tmp_path)?;

    if path.exists() {
        let bak_path = sibling_path(path, ".bak");
        fs::copy(path, &bak_path)
            .map_err(|e| engine_err(format!("failed to write vault backup: {e}")))?;
        set_owner_only_permissions(&bak_path)?;
    }

    fs::rename(&tmp_path, path)
        .map_err(|e| engine_err(format!("failed to replace vault file: {e}")))?;
    set_owner_only_permissions(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fast_params() -> VaultKdfParams {
        VaultKdfParams {
            m_cost: 1024,
            t_cost: 1,
            p_cost: 1,
        }
    }

    #[test]
    fn open_nonexistent_is_uninitialized_and_initialize_creates_0600_vault_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.brwsr");

        let mut vault = PortableVault::open(&path).unwrap();
        assert_eq!(vault.status(), VaultStatus::Uninitialized);
        assert_eq!(vault.path(), path.as_path());
        vault.set_kdf_params_for_test(fast_params());

        vault.initialize("MyVault#2026").unwrap();
        assert_eq!(vault.status(), VaultStatus::Unlocked);
        assert!(path.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        vault.lock();
        assert_eq!(vault.status(), VaultStatus::Locked);

        let reopened = PortableVault::open(&path).unwrap();
        assert_eq!(reopened.status(), VaultStatus::Locked);
    }

    fn sample_meta(id: EntryId) -> VaultEntryMetadata {
        VaultEntryMetadata {
            id,
            domain: "example.com".into(),
            allowed_domains: vec!["login.example.com".into()],
            label: Some("Work".into()),
            username: Some("alice@example.com".into()),
            has_password: true,
            has_totp: true,
            created_at: 100,
            updated_at: 100,
        }
    }

    #[test]
    fn unlock_with_correct_pin_and_reject_wrong_pin_and_list_metadata_while_locked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.brwsr");
        let id = EntryId::parse("cred_0000000000000001").unwrap();

        let mut vault = PortableVault::open(&path).unwrap();
        vault.set_kdf_params_for_test(fast_params());

        // Uninitialized rejects get_secret and mutate with VaultLocked.
        assert_eq!(
            vault.get_secret(id, SecretKind::Password).unwrap_err(),
            BrowserError::VaultLocked
        );
        assert_eq!(
            vault.mutate(|_, _| Ok(())).unwrap_err(),
            BrowserError::VaultLocked
        );

        vault.initialize("MyVault#2026").unwrap();
        vault
            .mutate(|meta, secrets| {
                meta.push(sample_meta(id));
                secrets.insert(
                    id,
                    EntrySecrets {
                        password: Some("s3cr3t-pw".into()),
                        totp: Some("JBSWY3DPEHPK3PXP".into()),
                    },
                );
                Ok(())
            })
            .unwrap();

        // Lock clears secrets in memory, but list_metadata still works.
        vault.lock();
        assert_eq!(vault.status(), VaultStatus::Locked);
        let listed = vault.list_metadata();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].domain, "example.com");
        assert_eq!(listed[0].username.as_deref(), Some("alice@example.com"));
        assert!(listed[0].has_password);

        assert_eq!(
            vault.get_secret(id, SecretKind::Password).unwrap_err(),
            BrowserError::VaultLocked
        );
        assert_eq!(
            vault.mutate(|_, _| Ok(())).unwrap_err(),
            BrowserError::VaultLocked
        );

        // Wrong PIN fails and remains Locked.
        assert!(vault.unlock("WrongPin#2026").is_err());
        assert_eq!(vault.status(), VaultStatus::Locked);

        // Right PIN unlocks and restores secrets.
        vault.unlock("MyVault#2026").unwrap();
        assert_eq!(vault.status(), VaultStatus::Unlocked);
        assert_eq!(
            vault
                .get_secret(id, SecretKind::Password)
                .unwrap()
                .unwrap()
                .expose(),
            "s3cr3t-pw"
        );
        assert_eq!(
            vault
                .get_secret(id, SecretKind::Totp)
                .unwrap()
                .unwrap()
                .expose(),
            "JBSWY3DPEHPK3PXP"
        );
    }

    #[test]
    fn subsequent_writes_create_0600_bak_and_tampered_metadata_fails_unlock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.brwsr");
        let bak_path = dir.path().join("vault.brwsr.bak");
        let tmp_path = dir.path().join("vault.brwsr.tmp");
        let id = EntryId::parse("cred_0000000000000002").unwrap();

        let mut vault = PortableVault::open(&path).unwrap();
        vault.set_kdf_params_for_test(fast_params());
        vault.initialize("MyVault#2026").unwrap();
        assert!(!bak_path.exists());

        // Second write creates .bak containing the previous empty metadata state.
        vault
            .mutate(|meta, secrets| {
                meta.push(sample_meta(id));
                secrets.insert(
                    id,
                    EntrySecrets {
                        password: Some("pw-1".into()),
                        totp: None,
                    },
                );
                Ok(())
            })
            .unwrap();

        assert!(bak_path.exists());
        assert!(!tmp_path.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&bak_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let bak_vault = PortableVault::open(&bak_path).unwrap();
        assert!(bak_vault.list_metadata().is_empty());

        // Tamper with metadata on disk -> unlock must fail AAD verification.
        let raw = std::fs::read(&path).unwrap();
        let mut env: VaultFileV1 = serde_json::from_slice(&raw).unwrap();
        env.metadata[0].domain = "evil.com".into();
        std::fs::write(&path, serde_json::to_vec_pretty(&env).unwrap()).unwrap();

        let mut tampered = PortableVault::open(&path).unwrap();
        assert!(tampered.unlock("MyVault#2026").is_err());
        assert_eq!(tampered.status(), VaultStatus::Locked);
    }

    #[test]
    fn change_pin_uses_fresh_salt_and_nonce_and_preserves_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.brwsr");
        let id = EntryId::parse("cred_0000000000000003").unwrap();

        let mut vault = PortableVault::open(&path).unwrap();
        vault.set_kdf_params_for_test(fast_params());
        vault.initialize("OldPin#2026").unwrap();
        vault
            .mutate(|meta, secrets| {
                meta.push(sample_meta(id));
                secrets.insert(
                    id,
                    EntrySecrets {
                        password: Some("keep-me-secret".into()),
                        totp: Some("JBSWY3DPEHPK3PXP".into()),
                    },
                );
                Ok(())
            })
            .unwrap();

        let before: VaultFileV1 = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();

        // Wrong old_pin fails without changing anything.
        assert!(vault.change_pin("WrongOld#1", "NewPin#2026").is_err());
        // Weak new_pin fails without changing anything.
        assert!(vault.change_pin("OldPin#2026", "123456").is_err());

        vault.change_pin("OldPin#2026", "NewPin#2026").unwrap();

        let after: VaultFileV1 = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_ne!(before.kdf.salt, after.kdf.salt);
        assert_ne!(before.dek_wrap.nonce, after.dek_wrap.nonce);
        assert_ne!(before.dek_wrap.ciphertext, after.dek_wrap.ciphertext);

        vault.lock();
        assert!(vault.unlock("OldPin#2026").is_err());
        vault.unlock("NewPin#2026").unwrap();
        assert_eq!(
            vault
                .get_secret(id, SecretKind::Password)
                .unwrap()
                .unwrap()
                .expose(),
            "keep-me-secret"
        );
        assert_eq!(
            vault
                .get_secret(id, SecretKind::Totp)
                .unwrap()
                .unwrap()
                .expose(),
            "JBSWY3DPEHPK3PXP"
        );
    }

    #[test]
    fn debug_output_redacts_secrets_and_dek() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.brwsr");
        let id = EntryId::parse("cred_0000000000000004").unwrap();

        let mut vault = PortableVault::open(&path).unwrap();
        vault.set_kdf_params_for_test(fast_params());
        vault.initialize("MyVault#2026").unwrap();
        let entry = EntrySecrets {
            password: Some("ultra-secret-pw".into()),
            totp: Some("SECRETBASE32TOTP".into()),
        };
        let entry_dbg = format!("{entry:?}");
        assert!(!entry_dbg.contains("ultra-secret-pw"));
        assert!(!entry_dbg.contains("SECRETBASE32TOTP"));

        vault
            .mutate(|meta, secrets| {
                meta.push(sample_meta(id));
                secrets.insert(id, entry);
                Ok(())
            })
            .unwrap();

        let vault_dbg = format!("{vault:?}");
        assert!(!vault_dbg.contains("ultra-secret-pw"));
        assert!(!vault_dbg.contains("SECRETBASE32TOTP"));
        assert!(vault_dbg.contains("<redacted>"));
    }
}
