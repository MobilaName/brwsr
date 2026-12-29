use std::collections::HashMap;

use browser_core::{EngineActor, DEFAULT_ENGINE_CHANNEL_CAPACITY};
use browser_domain::{BrowserError, DeterministicRandom, DocumentRevision, TabId};
use page_bridge::{RawBridgeElement, RawSnapshot, SnapshotRequest, TypeRequest};
use snapshot::{ElementRegistry, SnapshotBuilder};

use crate::support::UrlSnapshotMockEngine;

fn single_button_snapshot(url: &str, bridge_id: &str, label: &str) -> RawSnapshot {
    RawSnapshot {
        url: url.to_owned(),
        title: label.to_owned(),
        elements: vec![RawBridgeElement {
            bridge_id: bridge_id.to_owned(),
            role: "button".to_owned(),
            name: Some(label.to_owned()),
            text: Some(label.to_owned()),
            visible: true,
            enabled: true,
            checked: None,
            selected: None,
            sensitive: false,
            input_type: None,
            value: None,
            frame_id: None,
        }],
        truncated: false,
        warnings: vec![],
    }
}

#[tokio::test]
async fn security_stale_element_ids_cannot_target_replacement_document(
) -> Result<(), Box<dyn std::error::Error>> {
    let page1_url = "https://example.com/login";
    let page2_url = "https://example.com/dashboard";

    let mut pages = HashMap::new();
    pages.insert(
        page1_url.to_owned(),
        single_button_snapshot(page1_url, "b_submit", "Sign In"),
    );
    pages.insert(
        page2_url.to_owned(),
        single_button_snapshot(page2_url, "b_delete", "Delete Account"),
    );

    let (handle, engine_thread) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, move || {
            UrlSnapshotMockEngine::new(pages)
        })?;

    let tab = handle.create_tab(Some(page1_url)).await?;
    let snap1 = handle
        .capture_snapshot(
            tab.tab_id,
            None,
            None,
            &SnapshotRequest {
                include_non_interactive: false,
                max_elements: 100,
                max_text_len: 256,
                max_depth: 16,
                root_element_id: None,
                viewport_only: false,
                focus: None,
            },
        )
        .await?;
    assert_eq!(snap1.elements.len(), 1);
    let old_element_id = snap1.elements[0].element_id;
    let old_revision = snap1.document_revision;

    // Navigate to replacement document (bumps revision).
    let nav2 = handle.navigate(tab.tab_id, page2_url).await?;
    assert!(nav2.revision.value() > old_revision.value());

    // Stale element ID + old revision must be rejected with STALE_ELEMENT.
    let click_err = handle
        .click(tab.tab_id, old_element_id, old_revision)
        .await
        .expect_err("stale click must fail");
    assert_eq!(click_err.error_code(), "STALE_ELEMENT");

    // Stale element ID even with the new revision must still be rejected.
    let type_err = handle
        .type_text(
            tab.tab_id,
            old_element_id,
            nav2.revision,
            TypeRequest {
                element_id: String::new(),
                text: "payload".to_owned(),
                clear_first: true,
            },
        )
        .await
        .expect_err("stale element with new revision must fail");
    assert_eq!(type_err.error_code(), "STALE_ELEMENT");

    drop(handle);
    let _ = engine_thread.join();
    Ok(())
}

#[test]
fn security_element_registry_isolates_tabs_and_revisions() -> Result<(), Box<dyn std::error::Error>>
{
    let mut rng = DeterministicRandom::new(42);
    let mut registry = ElementRegistry::new();
    let tab_a = TabId::generate(&mut rng);
    let tab_b = TabId::generate(&mut rng);
    let rev1 = DocumentRevision::first();
    let rev2 = rev1.next();

    let raw = single_button_snapshot("https://example.com", "b_1", "OK");
    let snap = SnapshotBuilder::default().build(tab_a, rev1, raw, &mut registry, &mut rng)?;
    let elem_id = snap.elements[0].element_id;

    // Cross-tab access is rejected.
    let cross_tab = registry
        .resolve(tab_b, elem_id, rev1)
        .expect_err("cross-tab element resolution must fail");
    assert!(matches!(cross_tab, BrowserError::ElementNotFound { .. }));

    // Stale revision access is rejected.
    let stale_rev = registry
        .resolve(tab_a, elem_id, rev2)
        .expect_err("stale revision resolution must fail");
    assert!(matches!(stale_rev, BrowserError::StaleElement { .. }));

    Ok(())
}
