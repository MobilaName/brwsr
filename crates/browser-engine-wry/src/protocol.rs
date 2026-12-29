//! Internal command/reply protocol between [`WryEngine`](crate::WryEngine)
//! and the event-loop-owned [`WryBackend`](crate::backend::WryBackend).

use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::time::Duration;

use browser_domain::{BrowserError, DialogInfo, DialogResponse, DownloadId, DownloadInfo, TabId};
use browser_engine::image_ops::FullPagePlan;
use browser_engine::{NavigationOutcome, ScreenshotData, ScreenshotOptions, TabState, WindowSize};
use page_bridge::{
    ActionOutcome, BridgeRequest, BridgeResponse, DragRequest, PressKeyRequest, RawReadResult,
    RawSnapshot, ReadRequest, ScreenshotMetrics, ScrollRequest, SelectRequest, SnapshotRequest,
    TypeRequest, UploadFileRequest, WaitRequest,
};
use tao::event_loop::EventLoopProxy;

use crate::shortcuts::ShellShortcut;

/// Bounded one-shot reply channel from the event-loop thread to a caller thread.
pub(crate) type ReplyTx<T> = SyncSender<Result<T, BrowserError>>;

/// Simplified page-load stage from `wry::PageLoadEvent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoadStage {
    Started,
    Finished,
}

/// Events posted to the `tao` event loop via [`EventLoopProxy`].
#[derive(Debug)]
pub(crate) enum WryUserEvent {
    /// A synchronous [`BrowserEngine`](browser_engine::BrowserEngine) command
    /// dispatched from a caller thread.
    Command(WryCommand),
    /// A native `PageLoadEvent` observed for a tab's `WebView`.
    PageLoad {
        tab_id: TabId,
        stage: LoadStage,
        url: String,
    },
    /// Periodic poll tick for an active non-blocking `wait` operation.
    PollWait { wait_id: u64 },
    /// Bridge reported `DOMContentLoaded` (`dom_ready`) for the current document.
    DomReady {
        tab_id: TabId,
        url: String,
        title: String,
    },
    /// Bridge reported `window.load` (`readyState === 'complete'`) for the current document.
    LoadComplete {
        tab_id: TabId,
        url: String,
        title: String,
    },
    /// Bridge reported `beforeunload` (`navigation_started`) on the current document.
    NavigationStarted { tab_id: TabId },
    /// Significant or minor DOM mutation observed by the page bridge.
    DomMutated { tab_id: TabId, significant: bool },
    /// Result of a single JS wait-condition check dispatched from `poll_wait`.
    WaitCheckResult {
        wait_id: u64,
        result: Result<bool, BrowserError>,
    },
    /// Opaque shell message routed to the event-loop-owned `ShellHost`.
    ShellMessage(String),
    /// Native browser shortcut triggered via OS menu or keyboard event.
    Shortcut(ShellShortcut),
    /// Native JavaScript dialog opened on a tab's `WebView`.
    DialogOpened {
        tab_id: TabId,
        dialog: DialogInfo,
        dialog_id: u64,
    },
    /// Native managed download started, completed, failed, or was cancelled.
    DownloadUpdated { download: DownloadInfo },
    /// Bridge metrics received for an element-cropped or full-page screenshot.
    ScreenshotMetricsReady {
        tab_id: TabId,
        options: ScreenshotOptions,
        result: Result<ScreenshotMetrics, BrowserError>,
        reply: ReplyTx<ScreenshotData>,
    },
    /// Initial viewport RGBA slice captured to determine physical scale for full-page capture.
    FullPageInitSlice {
        tab_id: TabId,
        options: ScreenshotOptions,
        metrics: ScreenshotMetrics,
        result: Result<(Vec<u8>, u32, u32), BrowserError>,
        reply: ReplyTx<ScreenshotData>,
    },
    /// A full-page scroll step completed.
    FullPageScrolled {
        job: FullPageJob,
        result: Result<f64, BrowserError>,
    },
    /// A full-page RGBA slice capture completed.
    FullPageCaptured {
        job: FullPageJob,
        actual_y_css: f64,
        result: Result<(Vec<u8>, u32, u32), BrowserError>,
    },
}

/// State machine for multi-slice full-page screenshot capture on the event loop.
#[derive(Debug)]
pub(crate) struct FullPageJob {
    pub(crate) tab_id: TabId,
    pub(crate) options: ScreenshotOptions,
    pub(crate) metrics: ScreenshotMetrics,
    pub(crate) plan: FullPagePlan,
    pub(crate) image_w: u32,
    pub(crate) image_h: u32,
    pub(crate) slices: Vec<(Vec<u8>, u32, u32, u32)>,
    pub(crate) next_idx: usize,
    pub(crate) reply: ReplyTx<ScreenshotData>,
}

/// Commands executed on the event-loop thread by [`WryBackend`](crate::backend::WryBackend).
#[derive(Debug)]
pub(crate) enum WryCommand {
    CreateTab {
        initial_url: Option<String>,
        reply: ReplyTx<TabState>,
    },
    CloseTab {
        tab_id: TabId,
        reply: ReplyTx<()>,
    },
    FocusTab {
        tab_id: TabId,
        reply: ReplyTx<()>,
    },
    ListTabs {
        reply: ReplyTx<Vec<TabState>>,
    },
    Navigate {
        tab_id: TabId,
        url: String,
        reply: ReplyTx<NavigationOutcome>,
    },
    Reload {
        tab_id: TabId,
        reply: ReplyTx<NavigationOutcome>,
    },
    GoBack {
        tab_id: TabId,
        reply: ReplyTx<NavigationOutcome>,
    },
    GoForward {
        tab_id: TabId,
        reply: ReplyTx<NavigationOutcome>,
    },
    TabState {
        tab_id: TabId,
        reply: ReplyTx<TabState>,
    },
    EvalBridge {
        tab_id: TabId,
        request: BridgeRequest,
        reply: ReplyTx<BridgeResponse>,
    },
    CaptureSnapshot {
        tab_id: TabId,
        options: SnapshotRequest,
        reply: ReplyTx<RawSnapshot>,
    },
    ReadPage {
        tab_id: TabId,
        options: ReadRequest,
        reply: ReplyTx<RawReadResult>,
    },
    Click {
        tab_id: TabId,
        element_id: String,
        reply: ReplyTx<ActionOutcome>,
    },
    Hover {
        tab_id: TabId,
        element_id: String,
        reply: ReplyTx<ActionOutcome>,
    },
    Drag {
        tab_id: TabId,
        request: DragRequest,
        reply: ReplyTx<ActionOutcome>,
    },
    TypeText {
        tab_id: TabId,
        request: TypeRequest,
        reply: ReplyTx<ActionOutcome>,
    },
    PressKey {
        tab_id: TabId,
        request: PressKeyRequest,
        reply: ReplyTx<ActionOutcome>,
    },
    Scroll {
        tab_id: TabId,
        request: ScrollRequest,
        reply: ReplyTx<ActionOutcome>,
    },
    Select {
        tab_id: TabId,
        request: SelectRequest,
        reply: ReplyTx<ActionOutcome>,
    },
    Wait {
        tab_id: TabId,
        request: WaitRequest,
        reply: ReplyTx<ActionOutcome>,
    },
    CaptureScreenshot {
        tab_id: TabId,
        options: ScreenshotOptions,
        reply: ReplyTx<ScreenshotData>,
    },
    ResizeWindow {
        width: u32,
        height: u32,
        reply: ReplyTx<WindowSize>,
    },
    RespondDialog {
        tab_id: TabId,
        response: DialogResponse,
        reply: ReplyTx<()>,
    },
    ListDownloads {
        reply: ReplyTx<Vec<DownloadInfo>>,
    },
    CancelDownload {
        download_id: DownloadId,
        reply: ReplyTx<DownloadInfo>,
    },
    UploadFiles {
        tab_id: TabId,
        request: UploadFileRequest,
        reply: ReplyTx<ActionOutcome>,
    },
    Shutdown {
        reply: ReplyTx<()>,
    },
}

/// Sends a command to the event loop and waits up to `timeout` for its reply.
pub(crate) fn send_command<T>(
    proxy: &EventLoopProxy<WryUserEvent>,
    operation: &str,
    timeout: Duration,
    build: impl FnOnce(ReplyTx<T>) -> WryCommand,
) -> Result<T, BrowserError> {
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    let cmd = build(reply_tx);
    proxy
        .send_event(WryUserEvent::Command(cmd))
        .map_err(|_| BrowserError::EngineError {
            detail: "wry event loop is closed".to_owned(),
        })?;

    match reply_rx.recv_timeout(timeout) {
        Ok(res) => res,
        Err(RecvTimeoutError::Timeout) => Err(BrowserError::Timeout {
            operation: operation.to_owned(),
            timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
        }),
        Err(RecvTimeoutError::Disconnected) => Err(BrowserError::EngineError {
            detail: "wry event loop disconnected before replying".to_owned(),
        }),
    }
}
