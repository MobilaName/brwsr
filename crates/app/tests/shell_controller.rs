#![allow(clippy::unwrap_used, clippy::expect_used)]

use app::shell::{
    McpStatus, ShellAction, ShellController, ShellError, ShellState, WhisperModelStatus,
};
use browser_core::EngineActor;
use browser_domain::TabId;
use browser_engine::MockEngine;

#[test]
fn shell_action_parses_known_commands_and_rejects_unknown_fields() {
    let nav = ShellAction::from_json(r#"{"type":"navigate","url":"https://example.com"}"#)
        .expect("valid navigate action");
    assert_eq!(
        nav,
        ShellAction::Navigate {
            url: "https://example.com".to_owned()
        }
    );

    let new_tab = ShellAction::from_json(r#"{"type":"new_tab"}"#).expect("valid new_tab");
    assert_eq!(new_tab, ShellAction::NewTab);

    let err = ShellAction::from_json(r#"{"type":"navigate","url":"https://a.test","extra":1}"#)
        .expect_err("unknown field must be rejected");
    assert!(matches!(err, ShellError::InvalidAction { .. }));

    let err = ShellAction::from_json(r#"{"type":"eval_arbitrary_js","code":"alert(1)"}"#)
        .expect_err("unknown action type must be rejected");
    assert!(matches!(err, ShellError::InvalidAction { .. }));

    let download = ShellAction::from_json(r#"{"type":"download_whisper_model"}"#)
        .expect("valid download_whisper_model action");
    assert_eq!(download, ShellAction::DownloadWhisperModel);

    let err = ShellAction::from_json(r#"{"type":"download_whisper_model","extra":1}"#)
        .expect_err("unknown field on download_whisper_model must be rejected");
    assert!(matches!(err, ShellError::InvalidAction { .. }));
}

#[tokio::test]
async fn shell_controller_drives_tabs_and_navigation_via_browser_core() {
    let (handle, actor_thread) = EngineActor::spawn_thread(16, MockEngine::new).expect("actor");

    let mut controller = ShellController::new(handle.clone(), McpStatus::Stopped);

    // Create initial tab
    let state: ShellState = controller.handle_action(ShellAction::NewTab).await;
    assert_eq!(state.tabs.len(), 1);
    let first_tab: TabId = state.active_tab.expect("active tab set");

    // Navigate to first URL (from initial about:blank)
    let state = controller
        .handle_action(ShellAction::Navigate {
            url: "https://example.com/one".to_owned(),
        })
        .await;
    assert_eq!(state.address_url, "https://example.com/one");
    assert!(state.can_go_back);
    assert!(!state.can_go_forward);

    // Navigate to second URL
    let state = controller
        .handle_action(ShellAction::Navigate {
            url: "https://example.com/two".to_owned(),
        })
        .await;
    assert_eq!(state.address_url, "https://example.com/two");
    assert!(state.can_go_back);
    assert!(!state.can_go_forward);

    // Go back, forward, reload
    let state = controller.handle_action(ShellAction::GoBack).await;
    assert_eq!(state.address_url, "https://example.com/one");
    assert!(state.can_go_back);
    assert!(state.can_go_forward);

    let state = controller.handle_action(ShellAction::GoForward).await;
    assert_eq!(state.address_url, "https://example.com/two");

    let state = controller.handle_action(ShellAction::Reload).await;
    assert_eq!(state.address_url, "https://example.com/two");
    assert!(state.last_error.is_none());

    // Blocked URL scheme surfaces error without crashing
    let state = controller
        .handle_action(ShellAction::Navigate {
            url: "file:///etc/passwd".to_owned(),
        })
        .await;
    assert!(state.last_error.is_some());

    // Second tab + switch + close
    let state = controller.handle_action(ShellAction::NewTab).await;
    assert_eq!(state.tabs.len(), 2);
    let second_tab = state.active_tab.expect("second tab active");
    assert_ne!(second_tab, first_tab);

    let state = controller
        .handle_action(ShellAction::SwitchTab { tab_id: first_tab })
        .await;
    assert_eq!(state.active_tab, Some(first_tab));

    let state = controller
        .handle_action(ShellAction::CloseTab { tab_id: second_tab })
        .await;
    assert_eq!(state.tabs.len(), 1);
    assert_eq!(state.active_tab, Some(first_tab));

    drop(controller);
    drop(handle);
    let _ = actor_thread.join();
}

#[tokio::test]
async fn shell_controller_tracks_loading_events_and_mcp_status() {
    use app::shell::normalize_address_input;
    use browser_core::BrowserEvent;
    use browser_domain::DocumentRevision;

    assert_eq!(
        normalize_address_input("example.com"),
        "https://example.com"
    );
    assert_eq!(
        normalize_address_input("http://127.0.0.1:8080/a"),
        "http://127.0.0.1:8080/a"
    );
    assert_eq!(normalize_address_input("about:blank"), "about:blank");

    let (handle, actor_thread) = EngineActor::spawn_thread(16, MockEngine::new).expect("actor");
    let mut controller = ShellController::new(handle.clone(), McpStatus::Starting);
    assert_eq!(controller.state().mcp_status, McpStatus::Starting);

    let state = controller.handle_action(ShellAction::NewTab).await;
    let tab_id = state.active_tab.expect("active tab");

    let changed = controller.apply_browser_event(&BrowserEvent::NavigationStarted {
        tab_id,
        url: "https://example.com/loading".to_owned(),
        revision: DocumentRevision::FIRST.next(),
    });
    assert!(changed);
    assert!(controller.state().loading);
    assert_eq!(
        controller.state().address_url,
        "https://example.com/loading"
    );

    let changed = controller.apply_browser_event(&BrowserEvent::NavigationCompleted {
        tab_id,
        url: "https://example.com/loading".to_owned(),
        title: "Loaded Page".to_owned(),
        revision: DocumentRevision::FIRST.next(),
    });
    assert!(changed);
    assert!(!controller.state().loading);
    assert_eq!(controller.state().title, "Loaded Page");

    let state = controller.set_mcp_status(McpStatus::Ready {
        endpoint: "http://127.0.0.1:49200/mcp".to_owned(),
    });
    assert_eq!(
        state.mcp_status,
        McpStatus::Ready {
            endpoint: "http://127.0.0.1:49200/mcp".to_owned()
        }
    );

    let json = state.to_json().expect("serialize shell state");
    assert!(json.contains("127.0.0.1:49200/mcp"));

    drop(controller);
    drop(handle);
    let _ = actor_thread.join();
}

#[tokio::test]
async fn shell_controller_tracks_whisper_status_transitions_and_download_action() {
    let (handle, actor_thread) = EngineActor::spawn_thread(16, MockEngine::new).expect("actor");
    let mut controller = ShellController::new(handle.clone(), McpStatus::Stopped);

    assert_eq!(
        controller.state().whisper_status,
        WhisperModelStatus::Missing
    );

    let state = controller.set_whisper_status(WhisperModelStatus::Downloading {
        downloaded_bytes: 512,
        total_bytes: Some(1024),
    });
    assert_eq!(
        state.whisper_status,
        WhisperModelStatus::Downloading {
            downloaded_bytes: 512,
            total_bytes: Some(1024),
        }
    );
    let json = state.to_json().expect("serialize downloading state");
    assert!(json.contains(r#""state":"downloading""#));
    assert!(json.contains(r#""downloaded_bytes":512"#));
    assert!(json.contains(r#""total_bytes":1024"#));

    let state = controller.set_whisper_status(WhisperModelStatus::Error {
        message: "network error".to_owned(),
    });
    let json = state.to_json().expect("serialize error state");
    assert!(json.contains(r#""state":"error""#));
    assert!(json.contains(r#""message":"network error""#));

    let state = controller.set_whisper_status(WhisperModelStatus::Ready);
    let json = state.to_json().expect("serialize ready state");
    assert!(json.contains(r#""state":"ready""#));

    // Dispatching DownloadWhisperModel through controller must not set last_error.
    let state = controller
        .handle_action(ShellAction::DownloadWhisperModel)
        .await;
    assert!(state.last_error.is_none());

    drop(controller);
    drop(handle);
    let _ = actor_thread.join();
}

#[test]
fn chrome_html_renders_whisper_pill_and_download_button_contract() {
    let html = include_str!("../assets/chrome.html");
    assert!(html.contains(r#"id="whisper-pill""#));
    assert!(html.contains(r#"id="whisper-label""#));
    assert!(html.contains(r#"id="whisper-download-btn""#));
    assert!(html.contains("download_whisper_model"));
    assert!(html.contains("whisper_status"));
    assert!(html.contains("TinyASR: Ready"));
    assert!(html.contains("TinyASR: Missing"));
    assert!(html.contains("TinyASR: Downloading..."));
    assert!(html.contains("TinyASR: Error"));
}

#[test]
fn shell_action_parses_shortcut_tab_commands_and_rejects_unknown_fields() {
    assert_eq!(
        ShellAction::from_json(r#"{"type":"close_active_tab"}"#).expect("close_active_tab"),
        ShellAction::CloseActiveTab
    );
    assert_eq!(
        ShellAction::from_json(r#"{"type":"next_tab"}"#).expect("next_tab"),
        ShellAction::NextTab
    );
    assert_eq!(
        ShellAction::from_json(r#"{"type":"previous_tab"}"#).expect("previous_tab"),
        ShellAction::PreviousTab
    );
    assert_eq!(
        ShellAction::from_json(r#"{"type":"switch_to_tab_number","number":3}"#)
            .expect("switch_to_tab_number"),
        ShellAction::SwitchToTabNumber { number: 3 }
    );

    assert!(matches!(
        ShellAction::from_json(r#"{"type":"close_active_tab","extra":1}"#),
        Err(ShellError::InvalidAction { .. })
    ));
    assert!(matches!(
        ShellAction::from_json(r#"{"type":"next_tab","extra":1}"#),
        Err(ShellError::InvalidAction { .. })
    ));
    assert!(matches!(
        ShellAction::from_json(r#"{"type":"switch_to_tab_number","number":1,"extra":1}"#),
        Err(ShellError::InvalidAction { .. })
    ));
}

#[tokio::test]
async fn shell_controller_handles_tab_cycling_numeric_switching_and_close_active() {
    let (handle, actor_thread) = EngineActor::spawn_thread(16, MockEngine::new).expect("actor");
    let mut controller = ShellController::new(handle.clone(), McpStatus::Stopped);

    let s1 = controller.handle_action(ShellAction::NewTab).await;
    let t1 = s1.active_tab.expect("tab 1");
    let s2 = controller.handle_action(ShellAction::NewTab).await;
    let t2 = s2.active_tab.expect("tab 2");
    let s3 = controller.handle_action(ShellAction::NewTab).await;
    let t3 = s3.active_tab.expect("tab 3");
    assert_eq!(s3.tabs.len(), 3);

    // NextTab from last tab wraps around to first tab.
    let state = controller.handle_action(ShellAction::NextTab).await;
    assert_eq!(state.active_tab, Some(t1));

    // PreviousTab from first tab wraps around to last tab.
    let state = controller.handle_action(ShellAction::PreviousTab).await;
    assert_eq!(state.active_tab, Some(t3));

    // SwitchToTabNumber(2) focuses second tab; 9 focuses last tab.
    let state = controller
        .handle_action(ShellAction::SwitchToTabNumber { number: 2 })
        .await;
    assert_eq!(state.active_tab, Some(t2));

    let state = controller
        .handle_action(ShellAction::SwitchToTabNumber { number: 9 })
        .await;
    assert_eq!(state.active_tab, Some(t3));

    // Out-of-bounds tab number (e.g. 0) surfaces an error; unpopulated tab (e.g. 8) is a no-op.
    let state = controller
        .handle_action(ShellAction::SwitchToTabNumber { number: 8 })
        .await;
    assert!(state.last_error.is_none());
    assert_eq!(state.active_tab, Some(t3));

    let state = controller
        .handle_action(ShellAction::SwitchToTabNumber { number: 0 })
        .await;
    assert!(state.last_error.is_some());

    // CloseActiveTab closes t3, then remaining tabs, and opens a new empty tab when the last closes.
    let state = controller.handle_action(ShellAction::CloseActiveTab).await;
    assert_eq!(state.tabs.len(), 2);
    let state = controller.handle_action(ShellAction::CloseActiveTab).await;
    assert_eq!(state.tabs.len(), 1);
    let last_id = state.active_tab.expect("last tab active");
    let state = controller.handle_action(ShellAction::CloseActiveTab).await;
    assert_eq!(state.tabs.len(), 1);
    assert_ne!(state.active_tab, Some(last_id));
    assert_eq!(state.address_url, "about:blank");
    assert!(state.last_error.is_none());

    drop(controller);
    drop(handle);
    let _ = actor_thread.join();
}

#[test]
fn chrome_html_exposes_focus_address_bar_and_escape_handler() {
    let html = include_str!("../assets/chrome.html");
    assert!(html.contains("__focusAddressBar"));
    assert!(html.contains(r#"e.key === "Escape""#));
    assert!(html.contains("creds-panel"));
    assert!(html.contains(r#"type="password" id="cred-password""#));
    assert!(html.contains(r#"type="password" id="cred-totp""#));
}

#[tokio::test]
async fn shell_controller_manages_credentials_with_write_only_secrets() {
    use credentials::{CredentialService, MemoryStore};
    use persistence::Db;
    use std::sync::Arc;

    let save_action = ShellAction::from_json(
        r#"{"type":"save_credential","domain":"example.com","username":"alice","password":"ui-secret-pw","totp_secret":"GEZDGNBVGY3TQOJQ"}"#,
    )
    .expect("valid save_credential");
    let dbg = format!("{save_action:?}");
    assert!(!dbg.contains("ui-secret-pw"));
    assert!(!dbg.contains("GEZDGNBVGY3TQOJQ"));

    assert!(ShellAction::from_json(
        r#"{"type":"save_credential","domain":"example.com","extra":1}"#
    )
    .is_err());
    assert!(
        ShellAction::from_json(r#"{"type":"set_credentials_panel","open":true,"extra":1}"#)
            .is_err()
    );

    let (handle, actor_thread) = EngineActor::spawn_thread(16, MockEngine::new).expect("actor");
    let svc = Arc::new(CredentialService::new(
        Db::open_in_memory().unwrap(),
        Arc::new(MemoryStore::default()),
    ));
    let mut controller =
        ShellController::new(handle.clone(), McpStatus::Stopped).with_credentials(svc);

    let state = controller
        .handle_action(ShellAction::SetCredentialsPanel { open: true })
        .await;
    assert!(state.credentials_open);
    assert!(state.credentials.is_empty());

    let state = controller.handle_action(save_action).await;
    assert!(state.last_error.is_none());
    assert_eq!(state.credentials.len(), 1);
    assert_eq!(state.credentials[0].domain, "example.com");
    assert_eq!(state.credentials[0].username.as_deref(), Some("alice"));
    assert!(state.credentials[0].has_password);
    assert!(state.credentials[0].has_totp);
    let json = state.to_json().unwrap();
    assert!(!json.contains("ui-secret-pw"));
    assert!(!json.contains("GEZDGNBVGY3TQOJQ"));

    let entry_id = state.credentials[0].entry_id;
    let state = controller
        .handle_action(ShellAction::UpdateCredential {
            entry_id,
            username: Some("bob".to_owned()),
            label: Some("work".to_owned()),
            password: None,
            generate_password: false,
            totp_secret: None,
        })
        .await;
    assert_eq!(state.credentials[0].username.as_deref(), Some("bob"));
    assert_eq!(state.credentials[0].label.as_deref(), Some("work"));

    let state = controller
        .handle_action(ShellAction::DeleteCredential { entry_id })
        .await;
    assert!(state.credentials.is_empty());

    drop(controller);
    drop(handle);
    let _ = actor_thread.join();
}

#[tokio::test]
async fn closing_last_tab_opens_new_empty_tab_and_tab_events_sync_state() {
    use browser_core::BrowserEvent;
    use browser_domain::{DocumentRevision, TabId};

    let (handle, actor_thread) = EngineActor::spawn_thread(16, MockEngine::new).expect("actor");
    let mut controller = ShellController::new(handle.clone(), McpStatus::Starting);

    let state = controller.handle_action(ShellAction::NewTab).await;
    assert_eq!(state.tabs.len(), 1);
    let first_tab = state.active_tab.expect("first tab active");

    // Closing the last tab via CloseTab creates a fresh about:blank tab.
    let state = controller
        .handle_action(ShellAction::CloseTab { tab_id: first_tab })
        .await;
    assert_eq!(state.tabs.len(), 1);
    let replacement_tab = state.active_tab.expect("replacement tab active");
    assert_ne!(replacement_tab, first_tab);
    assert_eq!(state.address_url, "about:blank");

    // Closing the last tab via CloseActiveTab also creates a fresh about:blank tab.
    let state = controller.handle_action(ShellAction::CloseActiveTab).await;
    assert_eq!(state.tabs.len(), 1);
    let third_tab = state.active_tab.expect("third tab active");
    assert_ne!(third_tab, replacement_tab);
    assert_eq!(state.address_url, "about:blank");

    // Synchronous apply_browser_event handles TabCreated, TabFocused, and TabClosed.
    let extra_tab = TabId::generate(&mut browser_domain::OsRandom);
    assert!(controller.apply_browser_event(&BrowserEvent::TabCreated {
        tab_id: extra_tab,
        url: "https://example.com".to_owned(),
        revision: DocumentRevision::FIRST,
    }));
    assert_eq!(controller.state().tabs.len(), 2);
    assert_eq!(controller.state().active_tab, Some(extra_tab));
    assert_eq!(controller.state().address_url, "https://example.com");

    assert!(controller.apply_browser_event(&BrowserEvent::TabFocused { tab_id: third_tab }));
    assert_eq!(controller.state().active_tab, Some(third_tab));
    assert_eq!(controller.state().address_url, "about:blank");

    assert!(controller.apply_browser_event(&BrowserEvent::TabClosed { tab_id: extra_tab }));
    assert_eq!(controller.state().tabs.len(), 1);
    assert_eq!(controller.state().active_tab, Some(third_tab));

    drop(controller);
    drop(handle);
    let _ = actor_thread.join();
}

#[test]
fn chrome_html_renders_8bit_about_blank_start_page_with_mcp_info() {
    let html = include_str!("../assets/chrome.html");
    assert!(html.contains("start-page"));
    assert!(html.contains("pixel-logo"));
    assert!(html.contains("start-mcp-endpoint"));
    assert!(html.contains("start-copy-mcp"));
    assert!(html.contains("start-open"));
    assert!(html.contains(r#"lastAddressUrl === "about:blank""#));
}

#[test]
fn vault_shell_actions_parse_reject_unknown_fields_and_redact_pins() {
    let init = ShellAction::from_json(r#"{"type":"initialize_vault","pin":"MyVault#2026"}"#)
        .expect("valid initialize_vault");
    assert!(!format!("{init:?}").contains("MyVault#2026"));

    let unlock = ShellAction::from_json(r#"{"type":"unlock_vault","pin":"UnlockPin#9"}"#)
        .expect("valid unlock_vault");
    assert!(!format!("{unlock:?}").contains("UnlockPin#9"));

    let lock = ShellAction::from_json(r#"{"type":"lock_vault"}"#).expect("valid lock_vault");
    assert_eq!(lock, ShellAction::LockVault);
    assert!(ShellAction::from_json(r#"{"type":"lock_vault","extra":1}"#).is_err());

    let change = ShellAction::from_json(
        r#"{"type":"change_vault_pin","old_pin":"OldPin#1","new_pin":"NewPin#2"}"#,
    )
    .expect("valid change_vault_pin");
    let change_dbg = format!("{change:?}");
    assert!(!change_dbg.contains("OldPin#1"));
    assert!(!change_dbg.contains("NewPin#2"));

    let migrate = ShellAction::from_json(r#"{"type":"migrate_legacy_credentials"}"#)
        .expect("valid migrate_legacy_credentials");
    assert_eq!(migrate, ShellAction::MigrateLegacyCredentials);
    assert!(ShellAction::from_json(r#"{"type":"migrate_legacy_credentials","x":1}"#).is_err());

    let clear = ShellAction::from_json(r#"{"type":"clear_legacy_credentials"}"#)
        .expect("valid clear_legacy_credentials");
    assert_eq!(clear, ShellAction::ClearLegacyCredentials);
    assert!(ShellAction::from_json(r#"{"type":"clear_legacy_credentials","x":1}"#).is_err());
}

#[tokio::test]
async fn shell_controller_manages_portable_vault_lifecycle_and_lists_while_locked() {
    use credentials::{CredentialService, VaultStatus};
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let vault_path = dir.path().join("vault.brwsr");
    let svc = Arc::new(CredentialService::open_portable(&vault_path).unwrap());

    let (handle, actor_thread) = EngineActor::spawn_thread(16, MockEngine::new).expect("actor");
    let mut controller =
        ShellController::new(handle.clone(), McpStatus::Stopped).with_credentials(svc);

    assert_eq!(controller.state().vault_status, VaultStatus::Uninitialized);

    let state = controller
        .handle_action(ShellAction::InitializeVault {
            pin: "InitPin#2026".to_owned(),
        })
        .await;
    assert!(state.last_error.is_none());
    assert_eq!(state.vault_status, VaultStatus::Unlocked);

    let state = controller
        .handle_action(ShellAction::SaveCredential {
            domain: "portal.example".to_owned(),
            allowed_domains: vec![],
            username: Some("alice".to_owned()),
            label: None,
            password: Some("SecretPw#1".to_owned()),
            generate_password: false,
            totp_secret: None,
        })
        .await;
    assert!(state.last_error.is_none());
    assert_eq!(state.credentials.len(), 1);

    let state = controller.handle_action(ShellAction::LockVault).await;
    assert_eq!(state.vault_status, VaultStatus::Locked);
    assert_eq!(state.credentials.len(), 1);
    assert_eq!(state.credentials[0].domain, "portal.example");

    let state = controller
        .handle_action(ShellAction::UnlockVault {
            pin: "WrongPin#1".to_owned(),
        })
        .await;
    assert!(state.last_error.is_some());
    assert_eq!(state.vault_status, VaultStatus::Locked);

    let state = controller
        .handle_action(ShellAction::UnlockVault {
            pin: "InitPin#2026".to_owned(),
        })
        .await;
    assert!(state.last_error.is_none());
    assert_eq!(state.vault_status, VaultStatus::Unlocked);

    let state = controller
        .handle_action(ShellAction::ChangeVaultPin {
            old_pin: "InitPin#2026".to_owned(),
            new_pin: "NewPin#2026".to_owned(),
        })
        .await;
    assert!(state.last_error.is_none());

    let state = controller.handle_action(ShellAction::LockVault).await;
    assert_eq!(state.vault_status, VaultStatus::Locked);

    let state = controller
        .handle_action(ShellAction::UnlockVault {
            pin: "NewPin#2026".to_owned(),
        })
        .await;
    assert!(state.last_error.is_none());
    assert_eq!(state.vault_status, VaultStatus::Unlocked);

    drop(controller);
    drop(handle);
    let _ = actor_thread.join();
}

#[tokio::test]
async fn shell_controller_migrates_and_clears_legacy_credentials() {
    use credentials::{
        CredentialService, MemoryStore, SaveCredential, SecretKind, SecretStore, SecretValue,
        VaultStatus,
    };
    use persistence::Db;
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let legacy_db_path = dir.path().join("legacy.db");
    let legacy_store = Arc::new(MemoryStore::default());
    let legacy_id = {
        let legacy_svc = CredentialService::new(
            Db::open(&legacy_db_path).unwrap(),
            Arc::clone(&legacy_store) as _,
        );
        legacy_svc
            .save(SaveCredential {
                domain: "legacy.example".to_owned(),
                allowed_domains: vec![],
                username: Some("legacy-user".to_owned()),
                label: None,
                password: Some(SecretValue::new("LegacyPw#1".to_owned())),
                generate_password: false,
                totp_secret: None,
            })
            .unwrap()
    };
    let legacy_db = Db::open(&legacy_db_path).unwrap();

    let vault_path = dir.path().join("vault.brwsr");
    let portable_svc = Arc::new(CredentialService::open_portable(&vault_path).unwrap());

    let (handle, actor_thread) = EngineActor::spawn_thread(16, MockEngine::new).expect("actor");
    let mut controller = ShellController::new(handle.clone(), McpStatus::Stopped)
        .with_credentials(portable_svc)
        .with_legacy_credentials(legacy_db, Arc::clone(&legacy_store) as Arc<dyn SecretStore>);

    assert_eq!(controller.state().legacy_credential_count, 1);
    assert_eq!(controller.state().vault_status, VaultStatus::Uninitialized);

    // Migrating while uninitialized/locked fails cleanly without deleting legacy entries.
    let state = controller
        .handle_action(ShellAction::MigrateLegacyCredentials)
        .await;
    assert!(state.last_error.is_some());
    assert_eq!(state.legacy_credential_count, 1);

    // Initialize and migrate.
    let state = controller
        .handle_action(ShellAction::InitializeVault {
            pin: "MigratePin#1".to_owned(),
        })
        .await;
    assert!(state.last_error.is_none());

    let state = controller
        .handle_action(ShellAction::MigrateLegacyCredentials)
        .await;
    assert!(state.last_error.is_none());
    assert_eq!(state.credentials.len(), 1);
    assert_eq!(state.credentials[0].domain, "legacy.example");
    assert_eq!(state.legacy_credential_count, 1);
    assert!(state
        .vault_message
        .as_deref()
        .is_some_and(|m| m.contains("Migrated 1")));
    assert!(legacy_store.get(legacy_id, SecretKind::Password).is_ok());

    // Clear legacy entries explicitly.
    let state = controller
        .handle_action(ShellAction::ClearLegacyCredentials)
        .await;
    assert!(state.last_error.is_none());
    assert_eq!(state.legacy_credential_count, 0);
    assert_eq!(state.credentials.len(), 1);
    assert!(state
        .vault_message
        .as_deref()
        .is_some_and(|m| m.contains("Cleared 1")));
    assert!(legacy_store.get(legacy_id, SecretKind::Password).is_err());

    drop(controller);
    drop(handle);
    let _ = actor_thread.join();
}

#[test]
fn chrome_html_renders_vault_ui_and_actions_contract() {
    let html = include_str!("../assets/chrome.html");
    assert!(html.contains(r#"id="vault-status-badge""#));
    assert!(html.contains(r#"id="vault-msg""#));
    assert!(html.contains(r#"id="vault-init-form""#));
    assert!(html.contains(r#"id="vault-init-pin""#));
    assert!(html.contains("initialize_vault"));
    assert!(html.contains("vault_status"));
    assert!(html.contains(r#"id="vault-unlock-form""#));
    assert!(html.contains(r#"id="vault-unlock-pin""#));
    assert!(html.contains("unlock_vault"));
    assert!(html.contains(r#"vaultStatus === "unlocked""#));
    assert!(html.contains(r#"id="vault-lock-btn""#));
    assert!(html.contains("lock_vault"));
    assert!(html.contains(r#"id="vault-change-pin-form""#));
    assert!(html.contains(r#"id="vault-old-pin""#));
    assert!(html.contains(r#"id="vault-new-pin""#));
    assert!(html.contains("change_vault_pin"));
    assert!(html.contains(r#"id="vault-legacy-box""#));
    assert!(html.contains(r#"id="vault-migrate-btn""#));
    assert!(html.contains("migrate_legacy_credentials"));
    assert!(html.contains(r#"id="vault-clear-legacy-btn""#));
    assert!(html.contains("clear_legacy_credentials"));
    assert!(html.contains("legacy_credential_count"));
}
