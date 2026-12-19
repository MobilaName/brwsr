#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::process::Command;

use browser_core::{ProfileError, ProfileManager};
use browser_domain::{OsRandom, ProfileId, TabId};
use persistence::Db;
use tempfile::TempDir;

#[test]
fn create_profiles_assigns_distinct_directories_and_rejects_duplicates() {
    let dir = TempDir::new().unwrap();
    let db = Db::open(dir.path().join("state.db")).unwrap();
    let root = dir.path().join("profiles");

    let manager = ProfileManager::new(db, &root).unwrap();
    let work = manager.create_profile("work", true).unwrap();
    let personal = manager.create_profile("personal", false).unwrap();

    assert_ne!(work.id, personal.id);
    assert_ne!(work.data_dir, personal.data_dir);
    assert!(work.data_dir.starts_with(&root));
    assert!(personal.data_dir.starts_with(&root));
    assert!(work.data_dir.is_dir());
    assert!(personal.data_dir.is_dir());
    assert!(work.is_default);
    assert!(!personal.is_default);

    let err = manager.create_profile("work", false).unwrap_err();
    assert!(matches!(
        err,
        ProfileError::DuplicateProfileName { name } if name == "work"
    ));

    let listed = manager.list_profiles().unwrap();
    assert_eq!(listed.len(), 2);
}

#[test]
fn open_profile_acquires_lock_and_refuses_concurrent_open() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("state.db");
    let root = dir.path().join("profiles");

    let manager1 = ProfileManager::new(Db::open(&db_path).unwrap(), &root).unwrap();
    let profile = manager1.create_profile("default", true).unwrap();

    let active = manager1.open_profile(profile.id).unwrap();
    assert_eq!(active.id(), profile.id);
    assert_eq!(active.data_dir(), profile.data_dir.as_path());
    assert!(active.lock_path().exists());

    // A second ProfileManager against the same DB + profile_root fails closed.
    let manager2 = ProfileManager::new(Db::open(&db_path).unwrap(), &root).unwrap();
    let err = manager2.open_profile(profile.id).unwrap_err();
    assert!(matches!(err, ProfileError::ProfileLocked { id } if id == profile.id));

    // Dropping the active handle releases the lock and removes the marker.
    let lock_path = active.lock_path().to_path_buf();
    drop(active);
    assert!(!lock_path.exists());

    let reopened = manager2.open_profile(profile.id).unwrap();
    assert_eq!(reopened.id(), profile.id);
}

#[test]
fn open_unknown_profile_returns_not_found() {
    let dir = TempDir::new().unwrap();
    let db = Db::open(dir.path().join("state.db")).unwrap();
    let manager = ProfileManager::new(db, dir.path().join("profiles")).unwrap();
    let missing_id = ProfileId::generate(&mut OsRandom);

    let err = manager.open_profile(missing_id).unwrap_err();
    assert!(matches!(err, ProfileError::ProfileNotFound { id } if id == missing_id));
}

#[test]
fn concurrent_second_os_process_fails_closed_with_profile_locked() {
    const CHILD_FLAG: &str = "AI_BROWSER_TEST_LOCK_CHILD";
    const DB_ENV: &str = "AI_BROWSER_TEST_DB";
    const ROOT_ENV: &str = "AI_BROWSER_TEST_ROOT";
    const ID_ENV: &str = "AI_BROWSER_TEST_PROFILE_ID";

    if std::env::var_os(CHILD_FLAG).is_some() {
        let db_path = std::env::var_os(DB_ENV).unwrap();
        let root = std::env::var_os(ROOT_ENV).unwrap();
        let id = ProfileId::parse(&std::env::var(ID_ENV).unwrap()).unwrap();

        let manager = ProfileManager::new(Db::open(db_path).unwrap(), root).unwrap();
        let err = manager.open_profile(id).unwrap_err();
        assert!(matches!(err, ProfileError::ProfileLocked { id: locked } if locked == id));
        return;
    }

    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("state.db");
    let root = dir.path().join("profiles");

    let manager = ProfileManager::new(Db::open(&db_path).unwrap(), &root).unwrap();
    let profile = manager.create_profile("default", true).unwrap();
    let _active = manager.open_profile(profile.id).unwrap();

    let exe = std::env::current_exe().unwrap();
    let status = Command::new(exe)
        .arg("--exact")
        .arg("concurrent_second_os_process_fails_closed_with_profile_locked")
        .arg("--nocapture")
        .env(CHILD_FLAG, "1")
        .env(DB_ENV, &db_path)
        .env(ROOT_ENV, &root)
        .env(ID_ENV, profile.id.as_str())
        .status()
        .unwrap();

    assert!(status.success(), "child process failed: {status}");
}

#[test]
fn last_active_tab_persists_per_profile_across_reopen() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("state.db");
    let root = dir.path().join("profiles");

    let manager = ProfileManager::new(Db::open(&db_path).unwrap(), &root).unwrap();
    let p1 = manager.create_profile("p1", true).unwrap();
    let p2 = manager.create_profile("p2", false).unwrap();

    let tab1 = TabId::generate(&mut OsRandom);
    let tab2 = TabId::generate(&mut OsRandom);

    manager.set_last_active_tab(p1.id, Some(tab1)).unwrap();
    manager.set_last_active_tab(p2.id, Some(tab2)).unwrap();
    drop(manager);

    let reopened_manager = ProfileManager::new(Db::open(&db_path).unwrap(), &root).unwrap();
    assert_eq!(reopened_manager.last_active_tab(p1.id).unwrap(), Some(tab1));
    assert_eq!(reopened_manager.last_active_tab(p2.id).unwrap(), Some(tab2));

    let active1 = reopened_manager.open_profile(p1.id).unwrap();
    assert_eq!(active1.last_active_tab_id(), Some(tab1));
    drop(active1);

    reopened_manager.set_last_active_tab(p1.id, None).unwrap();
    assert_eq!(reopened_manager.last_active_tab(p1.id).unwrap(), None);

    let missing = ProfileId::generate(&mut OsRandom);
    let err = reopened_manager
        .set_last_active_tab(missing, Some(tab1))
        .unwrap_err();
    assert!(matches!(err, ProfileError::ProfileNotFound { id } if id == missing));
}

#[test]
fn delete_profile_refuses_while_locked_and_cleans_up_when_unlocked() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("state.db");
    let root = dir.path().join("profiles");

    let manager = ProfileManager::new(Db::open(&db_path).unwrap(), &root).unwrap();
    let profile = manager.create_profile("temp", false).unwrap();
    let profile_dir = profile.data_dir.parent().unwrap().to_path_buf();
    assert!(profile_dir.exists());

    let active = manager.open_profile(profile.id).unwrap();
    let err = manager.delete_profile(profile.id).unwrap_err();
    assert!(matches!(err, ProfileError::ProfileLocked { id } if id == profile.id));
    assert!(profile_dir.exists());

    drop(active);
    assert!(manager.delete_profile(profile.id).unwrap());
    assert!(!profile_dir.exists());
    assert!(manager.get_profile(profile.id).unwrap().is_none());
    assert!(!manager.delete_profile(profile.id).unwrap());
}

#[test]
fn ensure_default_profile_is_idempotent() {
    let dir = TempDir::new().unwrap();
    let db = Db::open(dir.path().join("state.db")).unwrap();
    let manager = ProfileManager::new(db, dir.path().join("profiles")).unwrap();

    let first = manager.ensure_default_profile("Default").unwrap();
    let second = manager.ensure_default_profile("Other").unwrap();

    assert_eq!(first.id, second.id);
    assert_eq!(first.name, "Default");
    assert!(second.is_default);
    assert_eq!(manager.list_profiles().unwrap().len(), 1);
}
