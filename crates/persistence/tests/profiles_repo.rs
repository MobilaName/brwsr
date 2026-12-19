#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use browser_domain::{DeterministicRandom, ProfileId, TabId};
use persistence::{Db, NewProfile, PersistenceError};
use tempfile::tempdir;

#[test]
fn create_and_get_profile_persists_across_reopen() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("profiles.sqlite");
    let mut rng = DeterministicRandom::new(7);
    let id = ProfileId::generate(&mut rng);
    let data_dir = PathBuf::from("/tmp/agent-browser/profiles/default");

    let created = {
        let db = Db::open(&db_path).unwrap();
        db.profiles()
            .create(&NewProfile {
                id,
                name: "default".to_owned(),
                data_dir: data_dir.clone(),
                is_default: true,
                now_unix_secs: 1_700_000_000,
            })
            .unwrap()
    };

    assert_eq!(created.id, id);
    assert_eq!(created.name, "default");
    assert_eq!(created.data_dir, data_dir);
    assert!(created.is_default);
    assert_eq!(created.last_active_tab_id, None);
    assert_eq!(created.created_at, 1_700_000_000);
    assert_eq!(created.updated_at, 1_700_000_000);

    let reopened = Db::open(&db_path).unwrap();
    let repo = reopened.profiles();
    assert_eq!(repo.get(id).unwrap(), Some(created.clone()));
    assert_eq!(repo.get_by_name("default").unwrap(), Some(created.clone()));
    assert_eq!(repo.get_default().unwrap(), Some(created.clone()));
    assert_eq!(repo.list().unwrap(), vec![created]);
}

#[test]
fn duplicate_profile_name_returns_typed_error() {
    let db = Db::open_in_memory().unwrap();
    let mut rng = DeterministicRandom::new(11);
    let id1 = ProfileId::generate(&mut rng);
    let id2 = ProfileId::generate(&mut rng);

    db.profiles()
        .create(&NewProfile {
            id: id1,
            name: "work".to_owned(),
            data_dir: PathBuf::from("/tmp/profiles/work-1"),
            is_default: false,
            now_unix_secs: 100,
        })
        .unwrap();

    let err = db
        .profiles()
        .create(&NewProfile {
            id: id2,
            name: "work".to_owned(),
            data_dir: PathBuf::from("/tmp/profiles/work-2"),
            is_default: false,
            now_unix_secs: 101,
        })
        .unwrap_err();

    assert!(matches!(
        err,
        PersistenceError::DuplicateProfileName { ref name } if name == "work"
    ));
    assert_eq!(db.profiles().list().unwrap().len(), 1);
}

#[test]
fn empty_profile_name_returns_typed_error() {
    let db = Db::open_in_memory().unwrap();
    let mut rng = DeterministicRandom::new(13);

    for bad in ["", "   "] {
        let err = db
            .profiles()
            .create(&NewProfile {
                id: ProfileId::generate(&mut rng),
                name: bad.to_owned(),
                data_dir: PathBuf::from("/tmp/profiles/empty"),
                is_default: false,
                now_unix_secs: 100,
            })
            .unwrap_err();

        assert!(matches!(
            err,
            PersistenceError::InvalidProfile { field: "name", .. }
        ));
    }
}

#[test]
fn rename_updates_name_and_rejects_duplicate_or_missing() {
    let db = Db::open_in_memory().unwrap();
    let mut rng = DeterministicRandom::new(17);
    let id1 = ProfileId::generate(&mut rng);
    let id2 = ProfileId::generate(&mut rng);
    let missing = ProfileId::generate(&mut rng);

    db.profiles()
        .create(&NewProfile {
            id: id1,
            name: "alpha".to_owned(),
            data_dir: PathBuf::from("/tmp/profiles/alpha"),
            is_default: false,
            now_unix_secs: 100,
        })
        .unwrap();
    db.profiles()
        .create(&NewProfile {
            id: id2,
            name: "beta".to_owned(),
            data_dir: PathBuf::from("/tmp/profiles/beta"),
            is_default: false,
            now_unix_secs: 101,
        })
        .unwrap();

    let renamed = db.profiles().rename(id1, "gamma", 200).unwrap();
    assert_eq!(renamed.name, "gamma");
    assert_eq!(renamed.updated_at, 200);

    let dup = db.profiles().rename(id1, "beta", 201).unwrap_err();
    assert!(matches!(
        dup,
        PersistenceError::DuplicateProfileName { ref name } if name == "beta"
    ));

    let not_found = db.profiles().rename(missing, "delta", 202).unwrap_err();
    assert!(matches!(
        not_found,
        PersistenceError::ProfileNotFound { id } if id == missing
    ));
}

#[test]
fn set_default_switches_default_profile_exclusively() {
    let db = Db::open_in_memory().unwrap();
    let mut rng = DeterministicRandom::new(23);
    let id1 = ProfileId::generate(&mut rng);
    let id2 = ProfileId::generate(&mut rng);

    db.profiles()
        .create(&NewProfile {
            id: id1,
            name: "first".to_owned(),
            data_dir: PathBuf::from("/tmp/profiles/first"),
            is_default: true,
            now_unix_secs: 100,
        })
        .unwrap();
    db.profiles()
        .create(&NewProfile {
            id: id2,
            name: "second".to_owned(),
            data_dir: PathBuf::from("/tmp/profiles/second"),
            is_default: false,
            now_unix_secs: 101,
        })
        .unwrap();

    db.profiles().set_default(id2, 200).unwrap();

    let first = db.profiles().get(id1).unwrap().unwrap();
    let second = db.profiles().get(id2).unwrap().unwrap();
    assert!(!first.is_default);
    assert!(second.is_default);
    assert_eq!(db.profiles().get_default().unwrap(), Some(second));
}

#[test]
fn set_last_active_tab_and_delete() {
    let db = Db::open_in_memory().unwrap();
    let mut rng = DeterministicRandom::new(29);
    let id = ProfileId::generate(&mut rng);
    let tab_id = TabId::generate(&mut rng);

    db.profiles()
        .create(&NewProfile {
            id,
            name: "main".to_owned(),
            data_dir: PathBuf::from("/tmp/profiles/main"),
            is_default: true,
            now_unix_secs: 100,
        })
        .unwrap();

    db.profiles()
        .set_last_active_tab(id, Some(tab_id), 150)
        .unwrap();
    let loaded = db.profiles().get(id).unwrap().unwrap();
    assert_eq!(loaded.last_active_tab_id, Some(tab_id));
    assert_eq!(loaded.updated_at, 150);

    db.profiles().set_last_active_tab(id, None, 160).unwrap();
    let cleared = db.profiles().get(id).unwrap().unwrap();
    assert_eq!(cleared.last_active_tab_id, None);

    assert!(db.profiles().delete(id).unwrap());
    assert!(!db.profiles().delete(id).unwrap());
    assert_eq!(db.profiles().get(id).unwrap(), None);
}

#[test]
fn missing_profile_id_returns_profile_not_found_and_create_default_clears_previous() {
    let db = Db::open_in_memory().unwrap();
    let mut rng = DeterministicRandom::new(31);
    let id1 = ProfileId::generate(&mut rng);
    let id2 = ProfileId::generate(&mut rng);
    let missing = ProfileId::generate(&mut rng);

    assert!(matches!(
        db.profiles().set_default(missing, 100),
        Err(PersistenceError::ProfileNotFound { id }) if id == missing
    ));
    assert!(matches!(
        db.profiles().set_last_active_tab(missing, None, 100),
        Err(PersistenceError::ProfileNotFound { id }) if id == missing
    ));

    db.profiles()
        .create(&NewProfile {
            id: id1,
            name: "first".to_owned(),
            data_dir: PathBuf::from("/tmp/profiles/first"),
            is_default: true,
            now_unix_secs: 100,
        })
        .unwrap();

    db.profiles()
        .create(&NewProfile {
            id: id2,
            name: "second".to_owned(),
            data_dir: PathBuf::from("/tmp/profiles/second"),
            is_default: true,
            now_unix_secs: 101,
        })
        .unwrap();

    assert!(!db.profiles().get(id1).unwrap().unwrap().is_default);
    assert!(db.profiles().get(id2).unwrap().unwrap().is_default);
}
