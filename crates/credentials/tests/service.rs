//! Public-seam tests for `CredentialService` using `MemoryStore`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use browser_domain::BrowserError;
use credentials::{
    CredentialKind, CredentialService, MemoryStore, ResolveRequest, SaveCredential, SecretKind,
    SecretStore, SecretValue, UpdateCredential,
};
use persistence::Db;

fn service() -> (CredentialService, Arc<MemoryStore>) {
    let store = Arc::new(MemoryStore::default());
    let db = Db::open_in_memory().unwrap();
    (CredentialService::new(db, store.clone()), store)
}

fn secret(s: &str) -> SecretValue {
    SecretValue::new(s.to_owned())
}

fn save_req(domain: &str) -> SaveCredential {
    SaveCredential {
        domain: domain.to_owned(),
        ..SaveCredential::default()
    }
}

#[test]
fn save_then_list_returns_metadata_without_secrets() {
    let (svc, store) = service();
    let id = svc
        .save(SaveCredential {
            username: Some("alice@example.com".to_owned()),
            label: Some("work".to_owned()),
            password: Some(secret("hunter2-pw")),
            ..save_req("Example.com")
        })
        .unwrap();

    let all = svc.list(None).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].entry_id, id);
    assert_eq!(all[0].domain, "example.com");
    assert_eq!(all[0].username.as_deref(), Some("alice@example.com"));
    assert!(all[0].has_password);
    assert!(!all[0].has_totp);
    assert!(!format!("{all:?}").contains("hunter2-pw"));
    assert_eq!(
        store.get(id, SecretKind::Password).unwrap().expose(),
        "hunter2-pw"
    );

    assert_eq!(svc.list(Some("example.com")).unwrap().len(), 1);
    assert!(svc.list(Some("other.org")).unwrap().is_empty());
}

#[test]
fn resolve_returns_password_for_matching_https_tab() {
    let (svc, _) = service();
    let id = svc
        .save(SaveCredential {
            password: Some(secret("pw-1")),
            ..save_req("example.com")
        })
        .unwrap();
    let got = svc
        .resolve(&ResolveRequest::new(
            "https://login.example.com/x",
            CredentialKind::Password,
        ))
        .unwrap();
    assert_eq!(got.entry_id, id);
    assert_eq!(got.value.expose(), "pw-1");
}

#[test]
fn resolve_rejects_http_and_unmatched_tabs() {
    let (svc, _) = service();
    svc.save(SaveCredential {
        password: Some(secret("pw-1")),
        ..save_req("example.com")
    })
    .unwrap();
    let http = svc
        .resolve(&ResolveRequest::new(
            "http://example.com/",
            CredentialKind::Password,
        ))
        .unwrap_err();
    assert_eq!(http.error_code(), "PERMISSION_DENIED");
    let other = svc
        .resolve(&ResolveRequest::new(
            "https://evilexample.com/",
            CredentialKind::Password,
        ))
        .unwrap_err();
    assert_eq!(other.error_code(), "INVALID_ARGUMENT");
}

#[test]
fn resolve_username_and_missing_kind() {
    let (svc, _) = service();
    svc.save(SaveCredential {
        username: Some("bob".to_owned()),
        password: Some(secret("pw")),
        ..save_req("example.com")
    })
    .unwrap();
    let user = svc
        .resolve(&ResolveRequest::new(
            "https://example.com/",
            CredentialKind::Username,
        ))
        .unwrap();
    assert_eq!(user.value.expose(), "bob");
    let otp = svc
        .resolve(&ResolveRequest::new(
            "https://example.com/",
            CredentialKind::Otp,
        ))
        .unwrap_err();
    assert_eq!(otp.error_code(), "INVALID_ARGUMENT");
}

#[test]
fn resolve_otp_uses_totp_secret() {
    let (svc, _) = service();
    svc.save(SaveCredential {
        totp_secret: Some(secret("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ")),
        ..save_req("example.com")
    })
    .unwrap();
    let got = svc
        .resolve_at(
            &ResolveRequest::new("https://example.com/", CredentialKind::Otp),
            59,
        )
        .unwrap();
    // RFC 6238 test vector (T=59, SHA-1), truncated to 6 digits.
    assert_eq!(got.value.expose(), "287082");
}

#[test]
fn resolve_with_multiple_matches_requires_selector_and_lists_usernames_only() {
    let (svc, _) = service();
    let work = svc
        .save(SaveCredential {
            username: Some("alice".to_owned()),
            password: Some(secret("pw-alice")),
            ..save_req("example.com")
        })
        .unwrap();
    svc.save(SaveCredential {
        username: Some("bob".to_owned()),
        password: Some(secret("pw-bob")),
        ..save_req("example.com")
    })
    .unwrap();

    let url = "https://example.com/";
    let err = svc
        .resolve(&ResolveRequest::new(url, CredentialKind::Password))
        .unwrap_err();
    let BrowserError::InvalidArgument { message } = &err else {
        panic!("expected INVALID_ARGUMENT, got {err:?}");
    };
    assert!(message.contains("alice") && message.contains("bob"));
    assert!(!message.contains("pw-"));

    let by_name = ResolveRequest {
        username: Some("BOB".to_owned()),
        ..ResolveRequest::new(url, CredentialKind::Password)
    };
    assert_eq!(svc.resolve(&by_name).unwrap().value.expose(), "pw-bob");
    let by_id = ResolveRequest {
        entry_id: Some(work),
        ..ResolveRequest::new(url, CredentialKind::Password)
    };
    assert_eq!(svc.resolve(&by_id).unwrap().value.expose(), "pw-alice");
}

#[test]
fn domain_override_requires_tab_host_in_allowed_domains() {
    let (svc, _) = service();
    svc.save(SaveCredential {
        allowed_domains: vec!["sso.example.net".to_owned()],
        password: Some(secret("pw-sso")),
        ..save_req("example.com")
    })
    .unwrap();

    let allowed = ResolveRequest {
        domain: Some("example.com".to_owned()),
        ..ResolveRequest::new("https://sso.example.net/login", CredentialKind::Password)
    };
    assert_eq!(svc.resolve(&allowed).unwrap().value.expose(), "pw-sso");

    let denied = ResolveRequest {
        domain: Some("example.com".to_owned()),
        ..ResolveRequest::new("https://evil.io/", CredentialKind::Password)
    };
    assert_eq!(
        svc.resolve(&denied).unwrap_err().error_code(),
        "PERMISSION_DENIED"
    );

    // Without override an alias host also matches directly.
    let alias = ResolveRequest::new("https://sso.example.net/", CredentialKind::Password);
    assert_eq!(svc.resolve(&alias).unwrap().value.expose(), "pw-sso");
}

#[test]
fn entry_id_for_other_site_is_permission_denied() {
    let (svc, _) = service();
    let id = svc
        .save(SaveCredential {
            password: Some(secret("pw")),
            ..save_req("example.com")
        })
        .unwrap();
    let req = ResolveRequest {
        entry_id: Some(id),
        ..ResolveRequest::new("https://evil.io/", CredentialKind::Password)
    };
    assert_eq!(
        svc.resolve(&req).unwrap_err().error_code(),
        "PERMISSION_DENIED"
    );
}

#[test]
fn generate_password_stores_secret_without_returning_it() {
    let (svc, store) = service();
    let id = svc
        .save(SaveCredential {
            generate_password: true,
            ..save_req("example.com")
        })
        .unwrap();
    let pw = store.get(id, SecretKind::Password).unwrap();
    assert!(pw.expose().len() >= 16);
    assert!(svc.list(None).unwrap()[0].has_password);
}

#[test]
fn save_validates_inputs() {
    let (svc, _) = service();
    let both = svc.save(SaveCredential {
        password: Some(secret("x")),
        generate_password: true,
        ..save_req("example.com")
    });
    assert_eq!(both.unwrap_err().error_code(), "INVALID_ARGUMENT");
    for bad in ["", "https://example.com/", "exa mple.com", "a/b"] {
        assert_eq!(
            svc.save(save_req(bad)).unwrap_err().error_code(),
            "INVALID_ARGUMENT",
            "{bad}"
        );
    }
    let bad_totp = svc.save(SaveCredential {
        totp_secret: Some(secret("not base32 !!")),
        ..save_req("example.com")
    });
    assert_eq!(bad_totp.unwrap_err().error_code(), "INVALID_ARGUMENT");
    let long = svc.save(SaveCredential {
        password: Some(secret(&"p".repeat(5000))),
        ..save_req("example.com")
    });
    assert_eq!(long.unwrap_err().error_code(), "INVALID_ARGUMENT");
    assert!(svc.list(None).unwrap().is_empty());
}

#[test]
fn update_modifies_fields_and_secrets_and_clears_empty_text() {
    let (svc, store) = service();
    let id = svc
        .save(SaveCredential {
            username: Some("alice".to_owned()),
            label: Some("work".to_owned()),
            password: Some(secret("pw-old")),
            ..save_req("example.com")
        })
        .unwrap();

    svc.update(UpdateCredential {
        entry_id: id,
        username: Some("bob".to_owned()),
        label: Some(String::new()),
        password: None,
        generate_password: true,
        totp_secret: Some(secret("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ")),
    })
    .unwrap();

    let list = svc.list(None).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].domain, "example.com");
    assert_eq!(list[0].username.as_deref(), Some("bob"));
    assert_eq!(list[0].label, None);
    assert!(list[0].has_password);
    assert!(list[0].has_totp);

    let pw = store.get(id, SecretKind::Password).unwrap();
    assert_ne!(pw.expose(), "pw-old");
    assert!(pw.expose().len() >= 16);
    assert_eq!(
        store.get(id, SecretKind::Totp).unwrap().expose(),
        "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
    );
}

#[test]
fn delete_removes_metadata_and_keychain_items() {
    let (svc, store) = service();
    let id = svc
        .save(SaveCredential {
            password: Some(secret("pw-del")),
            totp_secret: Some(secret("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ")),
            ..save_req("example.com")
        })
        .unwrap();

    svc.delete(id).unwrap();
    assert!(svc.list(None).unwrap().is_empty());
    assert_eq!(
        store.get(id, SecretKind::Password).unwrap_err(),
        credentials::StoreError::NotFound
    );
    assert_eq!(
        store.get(id, SecretKind::Totp).unwrap_err(),
        credentials::StoreError::NotFound
    );
    assert_eq!(svc.delete(id).unwrap_err().error_code(), "INVALID_ARGUMENT");
}

#[test]
fn save_rolls_back_metadata_when_secret_store_fails_and_update_validates() {
    struct FailingStore;
    impl SecretStore for FailingStore {
        fn set(
            &self,
            _: browser_domain::EntryId,
            _: SecretKind,
            _: &SecretValue,
        ) -> Result<(), credentials::StoreError> {
            Err(credentials::StoreError::Unavailable)
        }
        fn get(
            &self,
            _: browser_domain::EntryId,
            _: SecretKind,
        ) -> Result<SecretValue, credentials::StoreError> {
            Err(credentials::StoreError::Unavailable)
        }
        fn delete(
            &self,
            _: browser_domain::EntryId,
            _: SecretKind,
        ) -> Result<(), credentials::StoreError> {
            Ok(())
        }
    }

    let failing_svc = CredentialService::new(Db::open_in_memory().unwrap(), Arc::new(FailingStore));
    let err = failing_svc
        .save(SaveCredential {
            password: Some(secret("pw-fail")),
            ..save_req("example.com")
        })
        .unwrap_err();
    assert_eq!(err.error_code(), "ENGINE_ERROR");
    assert!(failing_svc.list(None).unwrap().is_empty());

    let (svc, _) = service();
    let missing = browser_domain::EntryId::parse("cred_0000000000000001").unwrap();
    let err = svc
        .update(UpdateCredential {
            entry_id: missing,
            username: Some("x".to_owned()),
            label: None,
            password: None,
            generate_password: false,
            totp_secret: None,
        })
        .unwrap_err();
    assert_eq!(err.error_code(), "INVALID_ARGUMENT");
}

#[test]
fn update_rolls_back_previous_password_when_totp_write_fails() {
    use std::sync::atomic::{AtomicBool, Ordering};

    struct FailTotpOnce {
        inner: MemoryStore,
        fail_totp: AtomicBool,
    }
    impl SecretStore for FailTotpOnce {
        fn set(
            &self,
            id: browser_domain::EntryId,
            kind: SecretKind,
            val: &SecretValue,
        ) -> Result<(), credentials::StoreError> {
            if kind == SecretKind::Totp && self.fail_totp.swap(false, Ordering::SeqCst) {
                return Err(credentials::StoreError::Unavailable);
            }
            self.inner.set(id, kind, val)
        }
        fn get(
            &self,
            id: browser_domain::EntryId,
            kind: SecretKind,
        ) -> Result<SecretValue, credentials::StoreError> {
            self.inner.get(id, kind)
        }
        fn delete(
            &self,
            id: browser_domain::EntryId,
            kind: SecretKind,
        ) -> Result<(), credentials::StoreError> {
            self.inner.delete(id, kind)
        }
    }

    let store = Arc::new(FailTotpOnce {
        inner: MemoryStore::default(),
        fail_totp: AtomicBool::new(false),
    });
    let svc = CredentialService::new(Db::open_in_memory().unwrap(), store.clone());
    let id = svc
        .save(SaveCredential {
            password: Some(secret("old-pw")),
            ..save_req("example.com")
        })
        .unwrap();

    store.fail_totp.store(true, Ordering::SeqCst);
    let err = svc
        .update(UpdateCredential {
            entry_id: id,
            username: None,
            label: None,
            password: Some(secret("new-pw")),
            generate_password: false,
            totp_secret: Some(secret("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ")),
        })
        .unwrap_err();
    assert_eq!(err.error_code(), "ENGINE_ERROR");
    assert_eq!(
        store.get(id, SecretKind::Password).unwrap().expose(),
        "old-pw"
    );
    assert!(!svc.list(None).unwrap()[0].has_totp);
}

#[test]
fn delete_checks_metadata_before_touching_secret_store() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingStore {
        deletes: AtomicUsize,
    }
    impl SecretStore for CountingStore {
        fn set(
            &self,
            _: browser_domain::EntryId,
            _: SecretKind,
            _: &SecretValue,
        ) -> Result<(), credentials::StoreError> {
            Ok(())
        }
        fn get(
            &self,
            _: browser_domain::EntryId,
            _: SecretKind,
        ) -> Result<SecretValue, credentials::StoreError> {
            Err(credentials::StoreError::NotFound)
        }
        fn delete(
            &self,
            _: browser_domain::EntryId,
            _: SecretKind,
        ) -> Result<(), credentials::StoreError> {
            self.deletes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    let store = Arc::new(CountingStore {
        deletes: AtomicUsize::new(0),
    });
    let svc = CredentialService::new(Db::open_in_memory().unwrap(), store.clone());
    let missing = browser_domain::EntryId::parse("cred_0000000000000009").unwrap();
    assert_eq!(
        svc.delete(missing).unwrap_err().error_code(),
        "INVALID_ARGUMENT"
    );
    assert_eq!(store.deletes.load(Ordering::SeqCst), 0);
}
