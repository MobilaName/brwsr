//! Public-seam integration tests for `CredentialService` backed by `PortableVault`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use browser_domain::{BrowserError, EntryId, OsRandom};
use credentials::{
    CredentialKind, CredentialService, MemoryStore, MigrationReport, ResolveRequest,
    SaveCredential, SecretKind, SecretStore, SecretValue, UpdateCredential, VaultStatus,
};
use persistence::Db;

fn temp_vault_path(name: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    (dir, path)
}

fn secret(s: &str) -> SecretValue {
    SecretValue::new(s.to_owned())
}

#[test]
fn uninitialized_portable_vault_allows_list_and_rejects_secret_ops_with_vault_locked() {
    let (_dir, path) = temp_vault_path("vault.brwsr");
    let svc = CredentialService::open_portable(&path).unwrap();

    assert_eq!(svc.vault_status(), VaultStatus::Uninitialized);
    assert!(svc.list(None).unwrap().is_empty());

    let save_err = svc
        .save(SaveCredential {
            domain: "example.com".to_owned(),
            password: Some(secret("pw-1")),
            ..SaveCredential::default()
        })
        .unwrap_err();
    assert!(matches!(save_err, BrowserError::VaultLocked));
    assert_eq!(save_err.error_code(), "VAULT_LOCKED");

    let dummy_id = EntryId::generate(&mut OsRandom);
    let update_err = svc
        .update(UpdateCredential {
            entry_id: dummy_id,
            username: Some("alice".to_owned()),
            label: None,
            password: None,
            generate_password: false,
            totp_secret: None,
        })
        .unwrap_err();
    assert!(matches!(update_err, BrowserError::VaultLocked));

    let delete_err = svc.delete(dummy_id).unwrap_err();
    assert!(matches!(delete_err, BrowserError::VaultLocked));

    let resolve_err = svc
        .resolve(&ResolveRequest::new(
            "https://example.com/",
            CredentialKind::Password,
        ))
        .unwrap_err();
    assert!(matches!(resolve_err, BrowserError::VaultLocked));

    let resolve_user_err = svc
        .resolve_at(
            &ResolveRequest::new("https://example.com/", CredentialKind::Username),
            0,
        )
        .unwrap_err();
    assert!(matches!(resolve_user_err, BrowserError::VaultLocked));
}

#[test]
fn session_lifecycle_save_update_lock_unlock_and_delete() {
    let (_dir, path) = temp_vault_path("vault.brwsr");
    let svc = CredentialService::open_portable(&path).unwrap();

    svc.initialize_vault("Alpha#2026").unwrap();
    assert_eq!(svc.vault_status(), VaultStatus::Unlocked);

    let id = svc
        .save(SaveCredential {
            domain: "Example.com".to_owned(),
            allowed_domains: vec!["auth.example.com".to_owned()],
            username: Some("alice@example.com".to_owned()),
            label: Some("primary".to_owned()),
            password: Some(secret("hunter2-pw")),
            generate_password: false,
            totp_secret: Some(secret("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ")),
        })
        .unwrap();

    svc.update(UpdateCredential {
        entry_id: id,
        username: None,
        label: Some("work".to_owned()),
        password: Some(secret("hunter3-pw")),
        generate_password: false,
        totp_secret: None,
    })
    .unwrap();

    svc.lock();
    assert_eq!(svc.vault_status(), VaultStatus::Locked);

    let locked_list = svc.list(Some("example.com")).unwrap();
    assert_eq!(locked_list.len(), 1);
    assert_eq!(locked_list[0].entry_id, id);
    assert_eq!(
        locked_list[0].username.as_deref(),
        Some("alice@example.com")
    );
    assert_eq!(locked_list[0].label.as_deref(), Some("work"));
    assert!(locked_list[0].has_password);
    assert!(locked_list[0].has_totp);

    assert_locked_ops_rejected(&svc, id);

    svc.unlock("Alpha#2026").unwrap();
    assert_eq!(svc.vault_status(), VaultStatus::Unlocked);

    let pw = svc
        .resolve(&ResolveRequest::new(
            "https://auth.example.com/login",
            CredentialKind::Password,
        ))
        .unwrap();
    assert_eq!(pw.entry_id, id);
    assert_eq!(pw.value.expose(), "hunter3-pw");

    let otp = svc
        .resolve_at(
            &ResolveRequest::new("https://example.com/", CredentialKind::Otp),
            59,
        )
        .unwrap();
    assert_eq!(otp.value.expose(), "287082");

    svc.delete(id).unwrap();
    assert!(svc.list(None).unwrap().is_empty());
    assert_eq!(svc.delete(id).unwrap_err().error_code(), "INVALID_ARGUMENT");
}

#[test]
fn change_pin_re_wraps_vault_and_rejects_old_pin() {
    let (_dir, path) = temp_vault_path("vault.brwsr");
    let svc = CredentialService::open_portable(&path).unwrap();

    svc.initialize_vault("Alpha#2026").unwrap();
    svc.save(SaveCredential {
        domain: "example.com".to_owned(),
        password: Some(secret("hunter3-pw")),
        ..SaveCredential::default()
    })
    .unwrap();

    svc.change_pin("Alpha#2026", "Beta!2027").unwrap();
    svc.lock();
    assert_eq!(svc.vault_status(), VaultStatus::Locked);

    let wrong = svc.unlock("Alpha#2026").unwrap_err();
    assert_eq!(wrong.error_code(), "INVALID_ARGUMENT");
    assert_eq!(svc.vault_status(), VaultStatus::Locked);

    svc.unlock("Beta!2027").unwrap();
    assert_eq!(svc.vault_status(), VaultStatus::Unlocked);
    let pw_after = svc
        .resolve(&ResolveRequest::new(
            "https://example.com/",
            CredentialKind::Password,
        ))
        .unwrap();
    assert_eq!(pw_after.value.expose(), "hunter3-pw");
}

fn assert_locked_ops_rejected(svc: &CredentialService, id: EntryId) {
    assert!(matches!(
        svc.resolve(&ResolveRequest::new(
            "https://example.com/",
            CredentialKind::Password
        ))
        .unwrap_err(),
        BrowserError::VaultLocked
    ));
    assert!(matches!(
        svc.save(SaveCredential {
            domain: "other.org".to_owned(),
            password: Some(secret("pw-2")),
            ..SaveCredential::default()
        })
        .unwrap_err(),
        BrowserError::VaultLocked
    ));
    assert!(matches!(
        svc.update(UpdateCredential {
            entry_id: id,
            username: Some("bob".to_owned()),
            label: None,
            password: None,
            generate_password: false,
            totp_secret: None,
        })
        .unwrap_err(),
        BrowserError::VaultLocked
    ));
    assert!(matches!(
        svc.delete(id).unwrap_err(),
        BrowserError::VaultLocked
    ));
}

#[test]
fn reopened_portable_vault_starts_locked_with_metadata_and_unlocks_secrets() {
    let (_dir, path) = temp_vault_path("vault.brwsr");

    let saved_id = {
        let svc = CredentialService::open_portable(&path).unwrap();
        svc.initialize_vault("Gamma#2026").unwrap();
        svc.save(SaveCredential {
            domain: "github.com".to_owned(),
            username: Some("octocat".to_owned()),
            password: Some(secret("gh-secret")),
            ..SaveCredential::default()
        })
        .unwrap()
    };

    let reopened = CredentialService::open_portable(&path).unwrap();
    assert_eq!(reopened.vault_status(), VaultStatus::Locked);

    let list = reopened.list(None).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].entry_id, saved_id);
    assert_eq!(list[0].domain, "github.com");

    reopened.unlock("Gamma#2026").unwrap();
    let pw = reopened
        .resolve(&ResolveRequest::new(
            "https://github.com/login",
            CredentialKind::Password,
        ))
        .unwrap();
    assert_eq!(pw.value.expose(), "gh-secret");
}

#[test]
fn legacy_service_reports_unlocked_and_rejects_portable_vault_controls() {
    let svc = CredentialService::new(
        Db::open_in_memory().unwrap(),
        Arc::new(MemoryStore::default()),
    );
    assert_eq!(svc.vault_status(), VaultStatus::Unlocked);
    assert_eq!(
        svc.initialize_vault("Alpha#2026").unwrap_err().error_code(),
        "INVALID_ARGUMENT"
    );
    assert_eq!(
        svc.unlock("Alpha#2026").unwrap_err().error_code(),
        "INVALID_ARGUMENT"
    );
    assert_eq!(
        svc.change_pin("Alpha#2026", "Beta!2027")
            .unwrap_err()
            .error_code(),
        "INVALID_ARGUMENT"
    );
    // lock() on legacy is a harmless no-op
    svc.lock();
    assert_eq!(svc.vault_status(), VaultStatus::Unlocked);
}

fn populate_legacy(db_path: &std::path::Path, store: &Arc<MemoryStore>) -> (EntryId, EntryId) {
    let legacy_db = Db::open(db_path).unwrap();
    let legacy_svc = CredentialService::new(legacy_db, Arc::clone(store) as Arc<dyn SecretStore>);
    let id1 = legacy_svc
        .save(SaveCredential {
            domain: "example.com".to_owned(),
            allowed_domains: vec!["login.example.com".to_owned()],
            username: Some("alice@example.com".to_owned()),
            label: Some("primary".to_owned()),
            password: Some(secret("legacy-pw-1")),
            generate_password: false,
            totp_secret: Some(secret("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ")),
        })
        .unwrap();
    let id2 = legacy_svc
        .save(SaveCredential {
            domain: "github.com".to_owned(),
            username: Some("octocat".to_owned()),
            password: Some(secret("legacy-pw-2")),
            ..SaveCredential::default()
        })
        .unwrap();
    (id1, id2)
}

#[test]
fn migrate_from_legacy_copies_metadata_and_secrets_and_preserves_legacy_entries() {
    let (dir, vault_path) = temp_vault_path("vault.brwsr");
    let db_path = dir.path().join("legacy.db");
    let store = Arc::new(MemoryStore::default());
    let (id1, id2) = populate_legacy(&db_path, &store);

    let legacy_db = Db::open(&db_path).unwrap();
    let svc = CredentialService::open_portable(&vault_path).unwrap();

    assert_eq!(svc.legacy_entry_count(&legacy_db).unwrap(), 2);

    // Migration requires unlocked portable vault.
    let err = svc
        .migrate_from_legacy(&legacy_db, store.as_ref())
        .unwrap_err();
    assert!(matches!(err, BrowserError::VaultLocked));

    svc.initialize_vault("Alpha#2026").unwrap();

    let report = svc.migrate_from_legacy(&legacy_db, store.as_ref()).unwrap();
    assert_eq!(
        report,
        MigrationReport {
            migrated: 2,
            skipped_existing: 0,
            missing_secrets: 0,
        }
    );

    // Portable vault has both entries with preserved IDs and secrets.
    let entries = svc.list(None).unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().any(|e| e.entry_id == id1));
    assert!(entries.iter().any(|e| e.entry_id == id2));

    let pw1 = svc
        .resolve(&ResolveRequest::new(
            "https://login.example.com/",
            CredentialKind::Password,
        ))
        .unwrap();
    assert_eq!(pw1.entry_id, id1);
    assert_eq!(pw1.value.expose(), "legacy-pw-1");

    let otp1 = svc
        .resolve_at(
            &ResolveRequest::new("https://example.com/", CredentialKind::Otp),
            59,
        )
        .unwrap();
    assert_eq!(otp1.value.expose(), "287082");

    let pw2 = svc
        .resolve(&ResolveRequest::new(
            "https://github.com/login",
            CredentialKind::Password,
        ))
        .unwrap();
    assert_eq!(pw2.entry_id, id2);
    assert_eq!(pw2.value.expose(), "legacy-pw-2");

    // Legacy DB and SecretStore remain intact until clear_legacy is explicitly called.
    assert_eq!(svc.legacy_entry_count(&legacy_db).unwrap(), 2);
    assert_eq!(
        store.get(id1, SecretKind::Password).unwrap().expose(),
        "legacy-pw-1"
    );
    assert_eq!(
        store.get(id2, SecretKind::Password).unwrap().expose(),
        "legacy-pw-2"
    );
}

#[test]
fn migrate_from_legacy_is_idempotent_and_handles_missing_secrets_and_clear_legacy() {
    let (dir, vault_path) = temp_vault_path("vault.brwsr");
    let db_path = dir.path().join("legacy.db");
    let store = Arc::new(MemoryStore::default());
    let (id1, id2) = populate_legacy(&db_path, &store);

    // Simulate a missing secret in the legacy store for id2.
    store.delete(id2, SecretKind::Password).unwrap();

    let legacy_db = Db::open(&db_path).unwrap();
    let svc = CredentialService::open_portable(&vault_path).unwrap();
    svc.initialize_vault("Alpha#2026").unwrap();

    let first = svc.migrate_from_legacy(&legacy_db, store.as_ref()).unwrap();
    assert_eq!(
        first,
        MigrationReport {
            migrated: 2,
            skipped_existing: 0,
            missing_secrets: 1,
        }
    );

    // Re-running migration is idempotent: skips existing entries, no duplicates.
    let second = svc.migrate_from_legacy(&legacy_db, store.as_ref()).unwrap();
    assert_eq!(
        second,
        MigrationReport {
            migrated: 0,
            skipped_existing: 2,
            missing_secrets: 0,
        }
    );
    assert_eq!(svc.list(None).unwrap().len(), 2);

    // clear_legacy requires unlocked vault.
    svc.lock();
    let clear_locked = svc.clear_legacy(&legacy_db, store.as_ref()).unwrap_err();
    assert!(matches!(clear_locked, BrowserError::VaultLocked));

    svc.unlock("Alpha#2026").unwrap();

    // Add a third legacy entry after migration; clear_legacy must only remove migrated entries.
    let unmigrated_id = {
        let legacy_svc = CredentialService::new(
            Db::open(&db_path).unwrap(),
            Arc::clone(&store) as Arc<dyn SecretStore>,
        );
        legacy_svc
            .save(SaveCredential {
                domain: "unmigrated.org".to_owned(),
                password: Some(secret("keep-me")),
                ..SaveCredential::default()
            })
            .unwrap()
    };

    let cleared = svc.clear_legacy(&legacy_db, store.as_ref()).unwrap();
    assert_eq!(cleared, 2);
    assert_eq!(svc.legacy_entry_count(&legacy_db).unwrap(), 1);
    assert!(store.get(id1, SecretKind::Password).is_err());
    assert!(store.get(id1, SecretKind::Totp).is_err());
    assert_eq!(
        store
            .get(unmigrated_id, SecretKind::Password)
            .unwrap()
            .expose(),
        "keep-me"
    );
    // Portable vault still has the migrated entries.
    assert_eq!(svc.list(None).unwrap().len(), 2);

    // Migrate the remaining entry, then clear it, then verify empty migration is a no-op.
    let third = svc.migrate_from_legacy(&legacy_db, store.as_ref()).unwrap();
    assert_eq!(
        third,
        MigrationReport {
            migrated: 1,
            skipped_existing: 0,
            missing_secrets: 0,
        }
    );
    assert_eq!(svc.clear_legacy(&legacy_db, store.as_ref()).unwrap(), 1);
    assert_eq!(svc.legacy_entry_count(&legacy_db).unwrap(), 0);
    assert_eq!(
        svc.migrate_from_legacy(&legacy_db, store.as_ref()).unwrap(),
        MigrationReport::default()
    );
}

struct UnavailableStore;

impl SecretStore for UnavailableStore {
    fn get(
        &self,
        _entry_id: EntryId,
        _kind: SecretKind,
    ) -> Result<SecretValue, credentials::StoreError> {
        Err(credentials::StoreError::Unavailable)
    }

    fn set(
        &self,
        _entry_id: EntryId,
        _kind: SecretKind,
        _value: &SecretValue,
    ) -> Result<(), credentials::StoreError> {
        Err(credentials::StoreError::Unavailable)
    }

    fn delete(&self, _entry_id: EntryId, _kind: SecretKind) -> Result<(), credentials::StoreError> {
        Err(credentials::StoreError::Unavailable)
    }
}

#[test]
fn migrate_from_legacy_reports_unavailable_store_without_mutating_vault_or_legacy() {
    let (dir, vault_path) = temp_vault_path("vault.brwsr");
    let db_path = dir.path().join("legacy.db");
    let store = Arc::new(MemoryStore::default());
    let _ = populate_legacy(&db_path, &store);

    let legacy_db = Db::open(&db_path).unwrap();
    let svc = CredentialService::open_portable(&vault_path).unwrap();
    svc.initialize_vault("Alpha#2026").unwrap();

    let err = svc
        .migrate_from_legacy(&legacy_db, &UnavailableStore)
        .unwrap_err();
    assert_eq!(err.error_code(), "ENGINE_ERROR");
    assert!(svc.list(None).unwrap().is_empty());
    assert_eq!(svc.legacy_entry_count(&legacy_db).unwrap(), 2);
}
