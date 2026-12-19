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
    assert!(html.contains("Whisper: Ready"));
    assert!(html.contains("Whisper: Missing"));
    assert!(html.contains("Whisper: Downloading..."));
    assert!(html.contains("Whisper: Error"));
}
