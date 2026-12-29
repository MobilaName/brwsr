#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use browser_core::{BrowserEvent, EngineActor, DEFAULT_ENGINE_CHANNEL_CAPACITY};
use browser_domain::{
    BrowserError, Capability, DeterministicRandom, DownloadId, DownloadInfo, DownloadPolicy,
    DownloadState, EngineCapabilities, TabId,
};
use browser_engine::{BrowserEngine, EngineInfo, MockEngine, NavigationOutcome, TabState};
use page_bridge::{
    ActionOutcome, BridgeRequest, BridgeResponse, DragRequest, PressKeyRequest, RawReadResult,
    RawSnapshot, ReadRequest, ScrollRequest, SelectRequest, SnapshotRequest, TypeRequest,
    WaitRequest,
};

#[derive(Default)]
struct DownloadTestState {
    policy: Option<DownloadPolicy>,
    downloads: Vec<DownloadInfo>,
}

struct ControllableDownloadEngine {
    inner: MockEngine,
    state: Arc<Mutex<DownloadTestState>>,
}

impl ControllableDownloadEngine {
    fn new(seed: u64, state: Arc<Mutex<DownloadTestState>>) -> Self {
        Self {
            inner: MockEngine::new().with_seed(seed),
            state,
        }
    }
}

impl BrowserEngine for ControllableDownloadEngine {
    fn capabilities(&self) -> EngineCapabilities {
        self.inner.capabilities()
    }
    fn engine_info(&self) -> EngineInfo {
        self.inner.engine_info()
    }
    fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
        self.inner.create_tab(initial_url)
    }
    fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
        self.inner.close_tab(tab_id)
    }
    fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
        self.inner.focus_tab(tab_id)
    }
    fn list_tabs(&self) -> Result<Vec<TabState>, BrowserError> {
        self.inner.list_tabs()
    }
    fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<NavigationOutcome, BrowserError> {
        self.inner.navigate(tab_id, url)
    }
    fn reload(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.inner.reload(tab_id)
    }
    fn go_back(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.inner.go_back(tab_id)
    }
    fn go_forward(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.inner.go_forward(tab_id)
    }
    fn tab_state(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
        self.inner.tab_state(tab_id)
    }
    fn eval_bridge(
        &mut self,
        tab_id: TabId,
        request: &BridgeRequest,
    ) -> Result<BridgeResponse, BrowserError> {
        self.inner.eval_bridge(tab_id, request)
    }
    fn capture_snapshot(
        &mut self,
        tab_id: TabId,
        options: &SnapshotRequest,
    ) -> Result<RawSnapshot, BrowserError> {
        self.inner.capture_snapshot(tab_id, options)
    }
    fn read_page(
        &mut self,
        tab_id: TabId,
        options: &ReadRequest,
    ) -> Result<RawReadResult, BrowserError> {
        self.inner.read_page(tab_id, options)
    }
    fn click(&mut self, tab_id: TabId, element_id: &str) -> Result<ActionOutcome, BrowserError> {
        self.inner.click(tab_id, element_id)
    }
    fn hover(&mut self, tab_id: TabId, element_id: &str) -> Result<ActionOutcome, BrowserError> {
        self.inner.hover(tab_id, element_id)
    }
    fn drag(
        &mut self,
        tab_id: TabId,
        request: &DragRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.inner.drag(tab_id, request)
    }
    fn type_text(
        &mut self,
        tab_id: TabId,
        request: &TypeRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.inner.type_text(tab_id, request)
    }
    fn press_key(
        &mut self,
        tab_id: TabId,
        request: &PressKeyRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.inner.press_key(tab_id, request)
    }
    fn scroll(
        &mut self,
        tab_id: TabId,
        request: &ScrollRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.inner.scroll(tab_id, request)
    }
    fn select(
        &mut self,
        tab_id: TabId,
        request: &SelectRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.inner.select(tab_id, request)
    }
    fn wait(
        &mut self,
        tab_id: TabId,
        request: &WaitRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.inner.wait(tab_id, request)
    }
    fn capture_screenshot(
        &mut self,
        tab_id: TabId,
        options: &browser_engine::ScreenshotOptions,
    ) -> Result<browser_engine::ScreenshotData, BrowserError> {
        self.inner.capture_screenshot(tab_id, options)
    }
    fn resize_window(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<browser_engine::WindowSize, BrowserError> {
        self.inner.resize_window(width, height)
    }
    fn respond_dialog(
        &mut self,
        tab_id: TabId,
        response: &browser_domain::DialogResponse,
    ) -> Result<(), BrowserError> {
        self.inner.respond_dialog(tab_id, response)
    }
    fn list_downloads(&self) -> Result<Vec<DownloadInfo>, BrowserError> {
        let state = self.state.lock().unwrap();
        if let Some(ref policy) = state.policy {
            if !policy.is_allowed() {
                return Err(BrowserError::PermissionDenied {
                    action: "page_downloads".to_owned(),
                });
            }
        }
        Ok(state.downloads.clone())
    }
    fn cancel_download(&mut self, download_id: DownloadId) -> Result<DownloadInfo, BrowserError> {
        let mut state = self.state.lock().unwrap();
        if let Some(ref policy) = state.policy {
            if !policy.is_allowed() {
                return Err(BrowserError::PermissionDenied {
                    action: "page_downloads".to_owned(),
                });
            }
        }
        let entry = state
            .downloads
            .iter_mut()
            .find(|d| d.download_id == download_id)
            .ok_or_else(|| BrowserError::InvalidArgument {
                message: format!("download not found: {download_id}"),
            })?;
        match entry.state {
            DownloadState::InProgress => {
                entry.state = DownloadState::Cancelled;
                entry.path = None;
                Ok(entry.clone())
            }
            DownloadState::Cancelled => Ok(entry.clone()),
            DownloadState::Completed | DownloadState::Failed => {
                Err(BrowserError::InvalidArgument {
                    message: format!("download {download_id} is already {}", entry.state),
                })
            }
        }
    }
}

#[tokio::test]
async fn browser_handle_tracks_downloads_emits_events_and_waits_for_completion() {
    let mut rng = DeterministicRandom::new(17);
    let dl_id = DownloadId::generate(&mut rng);
    let state = Arc::new(Mutex::new(DownloadTestState {
        policy: Some(DownloadPolicy::Allow),
        downloads: vec![DownloadInfo {
            download_id: dl_id,
            tab_id: None,
            filename: "invoice.pdf".to_owned(),
            mime_type: Some("application/pdf".to_owned()),
            state: DownloadState::InProgress,
            bytes_received: 256,
            path: None,
        }],
    }));
    let state_for_engine = Arc::clone(&state);
    let (handle, engine_thread) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, move || {
            ControllableDownloadEngine::new(17, state_for_engine)
        })
        .unwrap();
    let mut events = handle.event_bus().subscribe();

    // First list emits DownloadUpdated (InProgress).
    let list1 = handle.list_downloads().await.unwrap();
    assert_eq!(list1.len(), 1);
    assert_eq!(list1[0].filename, "invoice.pdf");
    let ev1 = events.try_recv().unwrap();
    assert!(matches!(
        ev1,
        BrowserEvent::DownloadUpdated { ref download }
        if download.download_id == dl_id && download.state == DownloadState::InProgress
    ));

    // Repeated list with no change does NOT emit duplicate event.
    let _ = handle.list_downloads().await.unwrap();
    assert!(events.try_recv().is_err());

    // Spawn completion in the background while wait_download awaits it.
    let state_bg = Arc::clone(&state);
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let mut guard = state_bg.lock().unwrap();
        guard.downloads[0].state = DownloadState::Completed;
        guard.downloads[0].bytes_received = 2048;
        guard.downloads[0].path = Some("/tmp/brwsr/invoice.pdf".to_owned());
    });

    let completed = handle.wait_download(dl_id, 2_000).await.unwrap();
    assert_eq!(completed.state, DownloadState::Completed);
    assert_eq!(completed.bytes_received, 2048);
    assert_eq!(completed.path.as_deref(), Some("/tmp/brwsr/invoice.pdf"));

    let ev2 = events.try_recv().unwrap();
    assert!(matches!(
        ev2,
        BrowserEvent::DownloadUpdated { ref download }
        if download.download_id == dl_id
            && download.state == DownloadState::Completed
            && download.path.as_deref() == Some("/tmp/brwsr/invoice.pdf")
    ));

    drop(handle);
    engine_thread.join().unwrap();
}

#[tokio::test]
async fn browser_handle_cancel_wait_timeout_and_policy_errors() {
    let mut rng = DeterministicRandom::new(23);
    let dl_id = DownloadId::generate(&mut rng);
    let state = Arc::new(Mutex::new(DownloadTestState {
        policy: Some(DownloadPolicy::Allow),
        downloads: vec![DownloadInfo {
            download_id: dl_id,
            tab_id: None,
            filename: "large.bin".to_owned(),
            mime_type: Some("application/octet-stream".to_owned()),
            state: DownloadState::InProgress,
            bytes_received: 1024,
            path: None,
        }],
    }));
    let state_for_engine = Arc::clone(&state);
    let (handle, engine_thread) =
        EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, move || {
            ControllableDownloadEngine::new(23, state_for_engine)
        })
        .unwrap();
    let mut events = handle.event_bus().subscribe();

    // Wait times out when download stays InProgress.
    let err = handle.wait_download(dl_id, 60).await.unwrap_err();
    assert_eq!(err.error_code(), "TIMEOUT");

    // Bounds validation on timeout_ms.
    assert_eq!(
        handle
            .wait_download(dl_id, 0)
            .await
            .unwrap_err()
            .error_code(),
        "INVALID_ARGUMENT"
    );
    assert_eq!(
        handle
            .wait_download(dl_id, 30_001)
            .await
            .unwrap_err()
            .error_code(),
        "RESOURCE_LIMIT"
    );

    // Unknown download_id rejected cleanly.
    let unknown = DownloadId::generate(&mut rng);
    assert_eq!(
        handle
            .wait_download(unknown, 100)
            .await
            .unwrap_err()
            .error_code(),
        "INVALID_ARGUMENT"
    );

    // Cancel transitions to Cancelled and emits DownloadUpdated.
    let cancelled = handle.cancel_download(dl_id).await.unwrap();
    assert_eq!(cancelled.state, DownloadState::Cancelled);
    let mut saw_cancelled = false;
    while let Ok(ev) = events.try_recv() {
        if matches!(
            ev,
            BrowserEvent::DownloadUpdated { ref download }
            if download.download_id == dl_id && download.state == DownloadState::Cancelled
        ) {
            saw_cancelled = true;
        }
    }
    assert!(saw_cancelled);

    // Policy denial propagates PERMISSION_DENIED.
    state.lock().unwrap().policy = Some(DownloadPolicy::Deny);
    assert_eq!(
        handle.list_downloads().await.unwrap_err().error_code(),
        "PERMISSION_DENIED"
    );

    drop(handle);
    engine_thread.join().unwrap();

    // Missing capability propagates UNSUPPORTED_CAPABILITY.
    let (h2, t2) = EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, || {
        MockEngine::with_capabilities(EngineCapabilities::declare([Capability::Tabs]))
    })
    .unwrap();
    assert_eq!(
        h2.list_downloads().await.unwrap_err().error_code(),
        "UNSUPPORTED_CAPABILITY"
    );
    drop(h2);
    t2.join().unwrap();
}
