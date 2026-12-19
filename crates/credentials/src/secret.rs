//! Secret value wrapper and the [`SecretStore`] seam.

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;

use browser_domain::EntryId;
use zeroize::Zeroizing;

/// Which secret of an entry is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretKind {
    /// The account password.
    Password,
    /// The base32 TOTP shared secret.
    Totp,
}

/// Errors from a [`SecretStore`]. Messages never contain secret material.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// No secret is stored for the requested entry and kind.
    #[error("secret not found")]
    NotFound,
    /// The backing store (OS keychain) is unavailable or failed.
    #[error("secret store unavailable")]
    Unavailable,
}

/// A secret string with redacted `Debug` that is zeroized on drop.
#[derive(Clone)]
pub struct SecretValue(Zeroizing<String>);

impl SecretValue {
    /// Wraps `value`; the caller's `String` is moved, not copied.
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    /// Borrows the secret. Callers must not log or persist the result.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue(<redacted>)")
    }
}

/// Storage for secrets keyed by credential entry and [`SecretKind`].
pub trait SecretStore: Send + Sync {
    /// Stores `value`, overwriting any existing secret.
    fn set(&self, id: EntryId, kind: SecretKind, value: &SecretValue) -> Result<(), StoreError>;
    /// Loads a secret, or [`StoreError::NotFound`].
    fn get(&self, id: EntryId, kind: SecretKind) -> Result<SecretValue, StoreError>;
    /// Deletes a secret; deleting a missing secret succeeds.
    fn delete(&self, id: EntryId, kind: SecretKind) -> Result<(), StoreError>;
}

/// In-memory [`SecretStore`] for tests and headless runs.
#[derive(Debug, Default)]
pub struct MemoryStore {
    secrets: Mutex<HashMap<(EntryId, SecretKind), SecretValue>>,
}

impl MemoryStore {
    fn with_map<T>(
        &self,
        f: impl FnOnce(&mut HashMap<(EntryId, SecretKind), SecretValue>) -> T,
    ) -> Result<T, StoreError> {
        let mut guard = self.secrets.lock().map_err(|_| StoreError::Unavailable)?;
        Ok(f(&mut guard))
    }
}

impl SecretStore for MemoryStore {
    fn set(&self, id: EntryId, kind: SecretKind, value: &SecretValue) -> Result<(), StoreError> {
        self.with_map(|m| {
            m.insert((id, kind), value.clone());
        })
    }

    fn get(&self, id: EntryId, kind: SecretKind) -> Result<SecretValue, StoreError> {
        self.with_map(|m| m.get(&(id, kind)).cloned())?
            .ok_or(StoreError::NotFound)
    }

    fn delete(&self, id: EntryId, kind: SecretKind) -> Result<(), StoreError> {
        self.with_map(|m| {
            m.remove(&(id, kind));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use browser_domain::EntryId;

    fn id(n: u8) -> EntryId {
        EntryId::parse(&format!("cred_{:016x}", n)).unwrap()
    }

    #[test]
    fn secret_value_debug_is_redacted() {
        let secret = SecretValue::new("hunter2-very-secret".to_owned());
        let shown = format!("{secret:?}");
        assert!(!shown.contains("hunter2"));
        assert!(shown.contains("redacted"));
        assert_eq!(secret.expose(), "hunter2-very-secret");
    }

    #[test]
    fn memory_store_round_trips_per_kind() {
        let store = MemoryStore::default();
        store
            .set(id(1), SecretKind::Password, &SecretValue::new("pw".into()))
            .unwrap();
        store
            .set(
                id(1),
                SecretKind::Totp,
                &SecretValue::new("JBSWY3DP".into()),
            )
            .unwrap();

        assert_eq!(
            store.get(id(1), SecretKind::Password).unwrap().expose(),
            "pw"
        );
        assert_eq!(
            store.get(id(1), SecretKind::Totp).unwrap().expose(),
            "JBSWY3DP"
        );
    }

    #[test]
    fn memory_store_reports_not_found_and_delete_is_idempotent() {
        let store = MemoryStore::default();
        assert_eq!(
            store.get(id(2), SecretKind::Password).unwrap_err(),
            StoreError::NotFound
        );

        store
            .set(id(2), SecretKind::Password, &SecretValue::new("pw".into()))
            .unwrap();
        store.delete(id(2), SecretKind::Password).unwrap();
        assert_eq!(
            store.get(id(2), SecretKind::Password).unwrap_err(),
            StoreError::NotFound
        );
        store.delete(id(2), SecretKind::Password).unwrap();
    }

    #[test]
    fn set_overwrites_existing_secret() {
        let store = MemoryStore::default();
        store
            .set(id(3), SecretKind::Password, &SecretValue::new("old".into()))
            .unwrap();
        store
            .set(id(3), SecretKind::Password, &SecretValue::new("new".into()))
            .unwrap();
        assert_eq!(
            store.get(id(3), SecretKind::Password).unwrap().expose(),
            "new"
        );
    }
}
