#![allow(clippy::unwrap_used, clippy::expect_used)]

use browser_domain::EntryId;
use persistence::{CredentialUpdate, Db, NewCredential, PersistenceError};
use tempfile::tempdir;

fn id(n: u64) -> EntryId {
    EntryId::parse(&format!("cred_{n:016x}")).unwrap()
}

fn new_cred(n: u64, domain: &str, username: Option<&str>) -> NewCredential {
    NewCredential {
        id: id(n),
        domain: domain.to_owned(),
        allowed_domains: vec![],
        label: None,
        username: username.map(str::to_owned),
        has_password: true,
        has_totp: false,
        now_unix_secs: 1_700_000_000,
    }
}

#[test]
fn insert_and_get_persists_metadata_across_reopen() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("creds.sqlite");
    let created = {
        let db = Db::open(&path).unwrap();
        db.credentials()
            .insert(&NewCredential {
                allowed_domains: vec!["sso.example.org".into(), "login.example.net".into()],
                label: Some("work".into()),
                has_totp: true,
                ..new_cred(1, "Example.com", Some("me@example.com"))
            })
            .unwrap()
    };

    assert_eq!(created.id, id(1));
    assert_eq!(created.domain, "example.com");
    assert_eq!(
        created.allowed_domains,
        ["sso.example.org", "login.example.net"]
    );
    assert_eq!(created.label.as_deref(), Some("work"));
    assert_eq!(created.username.as_deref(), Some("me@example.com"));
    assert!(created.has_password && created.has_totp);
    assert_eq!(
        (created.created_at, created.updated_at),
        (1_700_000_000, 1_700_000_000)
    );

    let reopened = Db::open(&path).unwrap();
    assert_eq!(reopened.credentials().get(id(1)).unwrap(), Some(created));
    assert_eq!(reopened.credentials().get(id(2)).unwrap(), None);
}

#[test]
fn insert_rejects_blank_domain_and_duplicate_id() {
    let db = Db::open_in_memory().unwrap();
    let repo = db.credentials();

    assert!(matches!(
        repo.insert(&new_cred(1, "  ", None)).unwrap_err(),
        PersistenceError::InvalidCredential {
            field: "domain",
            ..
        }
    ));
    repo.insert(&new_cred(1, "example.com", None)).unwrap();
    assert!(repo.insert(&new_cred(1, "other.com", None)).is_err());
}

#[test]
fn list_and_list_by_domain_return_matching_entries_in_stable_order() {
    let db = Db::open_in_memory().unwrap();
    let repo = db.credentials();
    repo.insert(&new_cred(1, "example.com", Some("a"))).unwrap();
    repo.insert(&new_cred(2, "example.com", Some("b"))).unwrap();
    repo.insert(&new_cred(3, "other.org", Some("c"))).unwrap();

    let all: Vec<_> = repo.list().unwrap().into_iter().map(|c| c.id).collect();
    assert_eq!(all, [id(1), id(2), id(3)]);

    let by_domain: Vec<_> = repo
        .list_by_domain("EXAMPLE.com.")
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(by_domain, [id(1), id(2)]);
    assert!(repo.list_by_domain("nope.io").unwrap().is_empty());
}

#[test]
fn update_changes_mutable_fields_only_and_bumps_updated_at() {
    let db = Db::open_in_memory().unwrap();
    let repo = db.credentials();
    let original = repo.insert(&new_cred(1, "example.com", Some("a"))).unwrap();

    let updated = repo
        .update(&CredentialUpdate {
            id: id(1),
            label: Some("personal".into()),
            username: Some("b".into()),
            has_password: true,
            has_totp: true,
            now_unix_secs: 1_700_000_500,
        })
        .unwrap();

    assert_eq!(updated.label.as_deref(), Some("personal"));
    assert_eq!(updated.username.as_deref(), Some("b"));
    assert!(updated.has_totp);
    assert_eq!(updated.updated_at, 1_700_000_500);
    assert_eq!(updated.created_at, original.created_at);
    assert_eq!(updated.domain, original.domain);
    assert_eq!(updated.allowed_domains, original.allowed_domains);
    assert_eq!(repo.get(id(1)).unwrap(), Some(updated));
}

#[test]
fn update_missing_entry_returns_typed_error() {
    let db = Db::open_in_memory().unwrap();
    let err = db
        .credentials()
        .update(&CredentialUpdate {
            id: id(9),
            label: None,
            username: None,
            has_password: false,
            has_totp: false,
            now_unix_secs: 1,
        })
        .unwrap_err();
    assert!(
        matches!(err, PersistenceError::CredentialNotFound { id: missing } if missing == id(9))
    );
}

#[test]
fn delete_removes_entry_and_reports_whether_it_existed() {
    let db = Db::open_in_memory().unwrap();
    let repo = db.credentials();
    repo.insert(&new_cred(1, "example.com", None)).unwrap();

    assert!(repo.delete(id(1)).unwrap());
    assert_eq!(repo.get(id(1)).unwrap(), None);
    assert!(!repo.delete(id(1)).unwrap());
}
