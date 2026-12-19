#![allow(clippy::unwrap_used, clippy::expect_used)]

use persistence::{Db, LATEST_SCHEMA_VERSION};
use tempfile::tempdir;

#[test]
fn open_creates_database_and_applies_migrations_to_latest_version() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("nested").join("agent_browser.sqlite");

    let db = Db::open(&db_path).unwrap();

    assert!(db_path.exists());
    assert_eq!(db.schema_version().unwrap(), 2);
    assert_eq!(db.schema_version().unwrap(), LATEST_SCHEMA_VERSION);
}

#[test]
fn reopening_existing_database_is_idempotent() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("agent_browser.sqlite");

    {
        let db = Db::open(&db_path).unwrap();
        assert_eq!(db.schema_version().unwrap(), LATEST_SCHEMA_VERSION);
    }

    let reopened = Db::open(&db_path).unwrap();
    assert_eq!(reopened.schema_version().unwrap(), LATEST_SCHEMA_VERSION);

    let reopened_again = Db::open(&db_path).unwrap();
    assert_eq!(
        reopened_again.schema_version().unwrap(),
        LATEST_SCHEMA_VERSION
    );
}
