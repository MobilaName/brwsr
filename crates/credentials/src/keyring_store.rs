//! OS keychain [`SecretStore`] (macOS Keychain, Windows Credential Manager,
//! Linux Secret Service). Service `brwsr`, account `<entry_id>:<kind>`.

use browser_domain::EntryId;

use crate::secret::{SecretKind, SecretStore, SecretValue, StoreError};

const SERVICE: &str = "brwsr";

/// [`SecretStore`] backed by the platform keychain via the `keyring` crate.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyringStore;

fn account(id: EntryId, kind: SecretKind) -> String {
    let suffix = match kind {
        SecretKind::Password => "password",
        SecretKind::Totp => "totp",
    };
    format!("{id}:{suffix}")
}

fn entry(id: EntryId, kind: SecretKind) -> Result<keyring::Entry, StoreError> {
    keyring::Entry::new(SERVICE, &account(id, kind)).map_err(map_err)
}

fn map_err(err: keyring::Error) -> StoreError {
    match err {
        keyring::Error::NoEntry => StoreError::NotFound,
        _ => StoreError::Unavailable,
    }
}

impl SecretStore for KeyringStore {
    fn set(&self, id: EntryId, kind: SecretKind, value: &SecretValue) -> Result<(), StoreError> {
        entry(id, kind)?
            .set_password(value.expose())
            .map_err(map_err)
    }

    fn get(&self, id: EntryId, kind: SecretKind) -> Result<SecretValue, StoreError> {
        entry(id, kind)?
            .get_password()
            .map(SecretValue::new)
            .map_err(map_err)
    }

    fn delete(&self, id: EntryId, kind: SecretKind) -> Result<(), StoreError> {
        match entry(id, kind)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(map_err(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Touches the real OS keychain; run with `cargo test -- --ignored`.
    #[test]
    #[ignore = "requires an unlocked OS keychain"]
    fn keychain_round_trip() {
        let store = KeyringStore;
        let id = EntryId::parse("cred_00000000deadbeef").unwrap();
        store
            .set(id, SecretKind::Password, &SecretValue::new("pw-1".into()))
            .unwrap();
        assert_eq!(
            store.get(id, SecretKind::Password).unwrap().expose(),
            "pw-1"
        );
        store.delete(id, SecretKind::Password).unwrap();
        assert_eq!(
            store.get(id, SecretKind::Password).unwrap_err(),
            StoreError::NotFound
        );
    }

    #[test]
    fn account_layout_is_stable() {
        let id = EntryId::parse("cred_0000000000000042").unwrap();
        assert_eq!(
            account(id, SecretKind::Password),
            "cred_0000000000000042:password"
        );
        assert_eq!(account(id, SecretKind::Totp), "cred_0000000000000042:totp");
    }
}
