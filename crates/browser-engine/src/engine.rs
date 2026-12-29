//! The [`BrowserEngine`] trait (ARCHITECTURE.md §6).

use browser_domain::{
    BrowserError, Capability, DialogResponse, DownloadId, DownloadInfo, EngineCapabilities, TabId,
};
use page_bridge::{
    ActionOutcome, BridgeRequest, BridgeResponse, DragRequest, PressKeyRequest, RawReadResult,
    RawSnapshot, ReadRequest, ScrollRequest, SelectRequest, SnapshotRequest, TypeRequest,
    WaitRequest,
};

use crate::types::{
    EngineInfo, NavigationOutcome, ScreenshotData, ScreenshotOptions, TabState, WindowSize,
};

/// Product-owned abstraction over native WebView backends and test mocks.
///
/// Every method maps to a [`Capability`](browser_domain::Capability); backends
/// that do not support a given capability must return
/// [`BrowserError::UnsupportedCapability`] rather than pretending success.
///
/// Implementations are intentionally synchronous (`&mut self`) so native
/// adapters (such as `browser-engine-wry`) can live on their owning UI/event-loop
/// thread without `Send`/`Sync` WebView hazards.
pub trait BrowserEngine {
    /// Returns the set of capabilities supported by this engine instance.
    fn capabilities(&self) -> EngineCapabilities;

    /// Returns engine name and version metadata.
    fn engine_info(&self) -> EngineInfo;

    /// Creates a new tab, optionally navigating to `initial_url`, and focuses it.
    fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError>;

    /// Closes an existing tab.
    fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError>;

    /// Focuses (activates) an existing tab.
    fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError>;

    /// Lists all open tabs and their current state.
    fn list_tabs(&self) -> Result<Vec<TabState>, BrowserError>;

    /// Navigates `tab_id` to `url`.
    fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<NavigationOutcome, BrowserError>;

    /// Reloads the current document in `tab_id`.
    fn reload(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError>;

    /// Navigates backward in `tab_id`'s session history.
    fn go_back(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError>;

    /// Navigates forward in `tab_id`'s session history.
    fn go_forward(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError>;

    /// Queries the current state of `tab_id`.
    fn tab_state(&self, tab_id: TabId) -> Result<TabState, BrowserError>;

    /// Evaluates a restricted, typed [`BridgeRequest`] inside `tab_id`.
    fn eval_bridge(
        &mut self,
        tab_id: TabId,
        request: &BridgeRequest,
    ) -> Result<BridgeResponse, BrowserError>;

    /// Captures a raw DOM/accessibility snapshot from `tab_id`.
    fn capture_snapshot(
        &mut self,
        tab_id: TabId,
        options: &SnapshotRequest,
    ) -> Result<RawSnapshot, BrowserError>;

    /// Extracts main readable content and tables as bounded Markdown from `tab_id`.
    fn read_page(
        &mut self,
        tab_id: TabId,
        options: &ReadRequest,
    ) -> Result<RawReadResult, BrowserError>;

    /// Clicks an element identified by its bridge-local ID.
    fn click(&mut self, tab_id: TabId, element_id: &str) -> Result<ActionOutcome, BrowserError>;

    /// Hovers over an element identified by its bridge-local ID.
    fn hover(&mut self, tab_id: TabId, element_id: &str) -> Result<ActionOutcome, BrowserError>;

    /// Drags an element onto another element or by a bounded pixel offset.
    fn drag(&mut self, tab_id: TabId, request: &DragRequest)
        -> Result<ActionOutcome, BrowserError>;

    /// Types text into an element identified by its bridge-local ID.
    fn type_text(
        &mut self,
        tab_id: TabId,
        request: &TypeRequest,
    ) -> Result<ActionOutcome, BrowserError>;

    /// Presses a key or modifier chord on the focused element or a specified element.
    fn press_key(
        &mut self,
        tab_id: TabId,
        request: &PressKeyRequest,
    ) -> Result<ActionOutcome, BrowserError>;

    /// Scrolls the viewport or scrollable container in `tab_id`.
    fn scroll(
        &mut self,
        tab_id: TabId,
        request: &ScrollRequest,
    ) -> Result<ActionOutcome, BrowserError>;

    /// Selects an option in a `<select>` or listbox element.
    fn select(
        &mut self,
        tab_id: TabId,
        request: &SelectRequest,
    ) -> Result<ActionOutcome, BrowserError>;

    /// Waits for a page condition up to a bounded timeout.
    fn wait(&mut self, tab_id: TabId, request: &WaitRequest)
        -> Result<ActionOutcome, BrowserError>;

    /// Captures a bounded screenshot of `tab_id`.
    fn capture_screenshot(
        &mut self,
        tab_id: TabId,
        options: &ScreenshotOptions,
    ) -> Result<ScreenshotData, BrowserError>;

    /// Resizes the host browser window to the requested logical dimensions.
    fn resize_window(&mut self, width: u32, height: u32) -> Result<WindowSize, BrowserError>;

    /// Resolves an active native JavaScript dialog on `tab_id`.
    fn respond_dialog(
        &mut self,
        tab_id: TabId,
        response: &DialogResponse,
    ) -> Result<(), BrowserError>;

    /// Lists recent managed downloads tracked by the engine (bounded).
    fn list_downloads(&self) -> Result<Vec<DownloadInfo>, BrowserError> {
        Err(BrowserError::UnsupportedCapability {
            capability: Capability::Downloads,
        })
    }

    /// Cancels an active managed download identified by `download_id`.
    fn cancel_download(&mut self, _download_id: DownloadId) -> Result<DownloadInfo, BrowserError> {
        Err(BrowserError::UnsupportedCapability {
            capability: Capability::Downloads,
        })
    }

    /// Attaches one or more host-authorized local files to an `<input type="file">`
    /// element identified by its bridge-local `element_id`.
    fn upload_files(
        &mut self,
        _tab_id: TabId,
        _element_id: &str,
        _paths: &[String],
    ) -> Result<ActionOutcome, BrowserError> {
        Err(BrowserError::UnsupportedCapability {
            capability: Capability::FileUpload,
        })
    }
}
