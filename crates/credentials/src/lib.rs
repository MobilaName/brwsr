//! Credential vault primitives: domain matching, TOTP, password generation,
//! and OS-keychain secret storage.
//!
//! This crate never persists secrets in SQLite and never logs them. Secret
//! values are wrapped in [`SecretValue`] (redacted `Debug`, zeroized on drop).

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod domain;
pub mod keyring_store;
pub mod kind;
pub mod password;
pub mod secret;
pub mod service;
pub mod totp;
pub mod vault_crypto;
pub mod vault_file;

pub use browser_domain::EntryId;
pub use domain::{host_matches, https_host, OriginError};
pub use keyring_store::KeyringStore;
pub use kind::CredentialKind;
pub use password::{generate_password, PasswordError};
pub use secret::{MemoryStore, SecretKind, SecretStore, SecretValue, StoreError};
pub use service::{
    CredentialService, CredentialSummary, MigrationReport, ResolveRequest, ResolvedCredential,
    SaveCredential, UpdateCredential,
};
pub use totp::{Totp, TotpError};
pub use vault_crypto::{VaultCryptoError, VaultKdfParams};
pub use vault_file::{EntrySecrets, PortableVault, VaultEntryMetadata, VaultStatus};
