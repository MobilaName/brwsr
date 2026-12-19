#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use persistence::{Db, PersistenceError, Settings};
use tempfile::tempdir;

#[test]
fn fresh_database_returns_default_settings() {
    let db = Db::open_in_memory().unwrap();

    let settings = db.settings().get().unwrap();

    assert_eq!(settings, Settings::default());
    assert!(settings.mcp_enabled);
    assert_eq!(settings.mcp_port, Some(51214));
    assert_eq!(settings.profile_root, None);
    assert!(!settings.session_restore);
    assert!(!settings.allow_sensitive_typing);
}

#[test]
fn saved_settings_persist_across_database_reopen() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("settings.sqlite");

    let custom = Settings {
        mcp_enabled: false,
        mcp_port: Some(49152),
        profile_root: Some(PathBuf::from("/tmp/agent-browser-profiles")),
        session_restore: true,
        allow_sensitive_typing: true,
    };

    {
        let db = Db::open(&db_path).unwrap();
        db.settings().save(&custom).unwrap();
    }

    let reopened = Db::open(&db_path).unwrap();
    let loaded = reopened.settings().get().unwrap();
    assert_eq!(loaded, custom);
}

#[test]
fn save_rejects_port_zero() {
    let db = Db::open_in_memory().unwrap();
    let invalid = Settings {
        mcp_port: Some(0),
        ..Settings::default()
    };

    let err = db.settings().save(&invalid).unwrap_err();
    assert!(matches!(
        err,
        PersistenceError::InvalidSetting {
            key: "mcp_port",
            ..
        }
    ));
}

#[test]
fn reset_restores_default_settings() {
    let db = Db::open_in_memory().unwrap();
    let custom = Settings {
        mcp_enabled: false,
        mcp_port: Some(8765),
        profile_root: Some(PathBuf::from("/tmp/profiles")),
        session_restore: true,
        allow_sensitive_typing: true,
    };
    db.settings().save(&custom).unwrap();

    let reset = db.settings().reset().unwrap();

    assert_eq!(reset, Settings::default());
    assert_eq!(db.settings().get().unwrap(), Settings::default());
}
