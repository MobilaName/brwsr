#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

use browser_core::{EngineActor, DEFAULT_ENGINE_CHANNEL_CAPACITY};
use browser_domain::{Capability, EngineCapabilities, UploadPolicy};
use browser_engine::MockEngine;
use page_bridge::{RawBridgeElement, RawSnapshot, SnapshotRequest};
use tempfile::tempdir;

fn file_form_snapshot() -> RawSnapshot {
    RawSnapshot {
        url: "https://example.com/upload".to_owned(),
        title: "Upload Form".to_owned(),
        elements: vec![
            RawBridgeElement {
                bridge_id: "b_file".to_owned(),
                role: "textbox".to_owned(),
                name: Some("Attachment".to_owned()),
                text: None,
                visible: true,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: false,
                input_type: Some("file".to_owned()),
                value: None,
                frame_id: None,
            },
            RawBridgeElement {
                bridge_id: "b_text".to_owned(),
                role: "textbox".to_owned(),
                name: Some("Comment".to_owned()),
                text: None,
                visible: true,
                enabled: true,
                checked: None,
                selected: None,
                sensitive: false,
                input_type: Some("text".to_owned()),
                value: None,
                frame_id: None,
            },
        ],
        truncated: false,
        warnings: Vec::new(),
    }
}

fn default_snapshot_req() -> SnapshotRequest {
    SnapshotRequest {
        include_non_interactive: false,
        max_elements: 50,
        max_text_len: 100,
        max_depth: 10,
        root_element_id: None,
        viewport_only: false,
        focus: None,
    }
}

#[tokio::test]
async fn browser_handle_upload_files_single_multi_traversal_non_file_and_stale() {
    let root = tempdir().unwrap();
    let allowed_dir = root.path().join("uploads");
    fs::create_dir(&allowed_dir).unwrap();
    let f1 = allowed_dir.join("a.txt");
    let f2 = allowed_dir.join("b.png");
    let outside = root.path().join("secret.txt");
    fs::write(&f1, b"alpha").unwrap();
    fs::write(&f2, b"png").unwrap();
    fs::write(&outside, b"secret").unwrap();

    let allowed_clone = allowed_dir.clone();
    let (handle, actor_thread) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, move || {
            MockEngine::new()
                .with_upload_policy(UploadPolicy::allow_dirs(vec![allowed_clone]))
                .with_default_snapshot(file_form_snapshot())
        })
        .unwrap();

    let tab = handle
        .create_tab(Some("https://example.com/upload"))
        .await
        .unwrap();
    let snap = handle
        .capture_snapshot(tab.tab_id, None, None, &default_snapshot_req())
        .await
        .unwrap();
    let file_el = snap.elements[0].element_id;
    let text_el = snap.elements[1].element_id;
    let rev = snap.document_revision;

    // Valid single-file upload
    let ok_single = handle
        .upload_files(
            tab.tab_id,
            file_el,
            rev,
            vec![f1.to_string_lossy().into_owned()],
        )
        .await
        .unwrap();
    assert!(ok_single.performed);

    // Valid multi-file upload
    let ok_multi = handle
        .upload_files(
            tab.tab_id,
            file_el,
            rev,
            vec![
                f1.to_string_lossy().into_owned(),
                f2.to_string_lossy().into_owned(),
            ],
        )
        .await
        .unwrap();
    assert!(ok_multi.performed);

    // Path traversal escaping allowed directory -> PERMISSION_DENIED
    let traversal = allowed_dir.join("..").join("secret.txt");
    let err = handle
        .upload_files(
            tab.tab_id,
            file_el,
            rev,
            vec![traversal.to_string_lossy().into_owned()],
        )
        .await
        .unwrap_err();
    assert_eq!(err.error_code(), "PERMISSION_DENIED");

    // Non-file input -> INVALID_ARGUMENT
    let non_file_err = handle
        .upload_files(
            tab.tab_id,
            text_el,
            rev,
            vec![f1.to_string_lossy().into_owned()],
        )
        .await
        .unwrap_err();
    assert_eq!(non_file_err.error_code(), "INVALID_ARGUMENT");

    // Navigation invalidates revision -> STALE_ELEMENT
    handle
        .navigate(tab.tab_id, "https://example.com/next")
        .await
        .unwrap();
    let stale_err = handle
        .upload_files(
            tab.tab_id,
            file_el,
            rev,
            vec![f1.to_string_lossy().into_owned()],
        )
        .await
        .unwrap_err();
    assert_eq!(stale_err.error_code(), "STALE_ELEMENT");

    drop(handle);
    actor_thread.join().unwrap();
}

#[tokio::test]
async fn browser_handle_upload_files_returns_unsupported_capability_when_unadvertised() {
    let (handle, actor_thread) = EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, || {
        MockEngine::with_capabilities(EngineCapabilities::declare([
            Capability::Tabs,
            Capability::Snapshot,
        ]))
        .with_default_snapshot(file_form_snapshot())
    })
    .unwrap();

    let tab = handle.create_tab(None).await.unwrap();
    let snap = handle
        .capture_snapshot(tab.tab_id, None, None, &default_snapshot_req())
        .await
        .unwrap();
    let file_el = snap.elements[0].element_id;

    let err = handle
        .upload_files(
            tab.tab_id,
            file_el,
            snap.document_revision,
            vec!["/tmp/any.txt".to_owned()],
        )
        .await
        .unwrap_err();
    assert_eq!(err.error_code(), "UNSUPPORTED_CAPABILITY");

    drop(handle);
    actor_thread.join().unwrap();
}
