//! In-memory [`BrowserEngine`] implementation for host testing.

use std::collections::{HashMap, VecDeque};

use browser_domain::{
    sanitize_filename, BrowserError, Capability, DeterministicRandom, DialogAction, DialogInfo,
    DialogPolicy, DialogResponse, DocumentRevision, DownloadId, DownloadInfo, DownloadPolicy,
    DownloadState, EngineCapabilities, OsRandom, RandomSource, TabId, UploadApprover, UploadPolicy,
    UrlPolicy,
};
use page_bridge::{
    ActionOutcome, BridgeOp, BridgeRequest, BridgeResponse, BridgeResult, BridgeWaitCondition,
    DragRequest, PressKeyRequest, RawReadResult, RawSnapshot, ReadRequest, ScrollRequest,
    SelectRequest, SnapshotRequest, TypeRequest, WaitRequest,
};

use crate::engine::BrowserEngine;
use crate::types::{
    validate_window_size, EngineInfo, NavigationOutcome, ScreenshotData, ScreenshotFormat,
    ScreenshotOptions, TabState, WindowSize, MAX_TRACKED_DOWNLOADS,
};

const DEFAULT_URL: &str = "about:blank";

/// Minimal 1x1 transparent PNG (67 bytes) for deterministic mock screenshots.
const MOCK_PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

/// Minimal JPEG SOI+EOI marker sequence for mock JPEG screenshots.
const MOCK_JPEG_1X1: &[u8] = &[0xFF, 0xD8, 0xFF, 0xD9];

#[derive(Debug, Clone)]
struct MockTab {
    tab_id: TabId,
    title: String,
    loading: bool,
    dom_ready: bool,
    revision: DocumentRevision,
    navigation_epoch: u64,
    history: Vec<String>,
    history_index: usize,
    snapshot: RawSnapshot,
    pending_dialog: Option<DialogInfo>,
    last_dialog_response: Option<DialogResponse>,
}

impl MockTab {
    fn current_url(&self) -> &str {
        self.history
            .get(self.history_index)
            .map(String::as_str)
            .unwrap_or(DEFAULT_URL)
    }

    fn advance_navigation_revision(&mut self) {
        self.revision = self.revision.next();
        self.navigation_epoch = self.navigation_epoch.saturating_add(1);
    }

    fn to_state(&self, active_tab: Option<TabId>) -> TabState {
        TabState {
            tab_id: self.tab_id,
            url: self.current_url().to_owned(),
            title: self.title.clone(),
            loading: self.loading,
            dom_ready: self.dom_ready,
            active: active_tab == Some(self.tab_id),
            revision: self.revision,
            navigation_epoch: self.navigation_epoch,
            can_go_back: self.history_index > 0,
            can_go_forward: self.history_index + 1 < self.history.len(),
            pending_dialog: self.pending_dialog.clone(),
        }
    }
}

/// In-memory [`BrowserEngine`] used for host tests without a native WebView.
pub struct MockEngine {
    capabilities: EngineCapabilities,
    url_policy: UrlPolicy,
    rng: Box<dyn RandomSource>,
    tabs: HashMap<TabId, MockTab>,
    tab_order: Vec<TabId>,
    active_tab: Option<TabId>,
    window_size: WindowSize,
    dialog_policy: DialogPolicy,
    download_policy: DownloadPolicy,
    downloads: VecDeque<DownloadInfo>,
    upload_policy: UploadPolicy,
    upload_approver: Option<UploadApprover>,
    last_uploaded_files: Option<(TabId, String, Vec<String>)>,
    default_snapshot: Option<RawSnapshot>,
}

impl Default for MockEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl MockEngine {
    /// Returns the default capability set supported by [`MockEngine`].
    pub fn default_capabilities() -> EngineCapabilities {
        EngineCapabilities::declare([
            Capability::Tabs,
            Capability::Navigation,
            Capability::State,
            Capability::BridgeScript,
            Capability::Snapshot,
            Capability::Input,
            Capability::Screenshot,
            Capability::Downloads,
            Capability::Dialogs,
            Capability::Read,
            Capability::FileUpload,
        ])
    }

    /// Creates a [`MockEngine`] with [`Self::default_capabilities`] and OS randomness.
    pub fn new() -> Self {
        Self {
            capabilities: Self::default_capabilities(),
            url_policy: UrlPolicy::default(),
            rng: Box::new(OsRandom),
            tabs: HashMap::new(),
            tab_order: Vec::new(),
            active_tab: None,
            window_size: WindowSize {
                width: 1280,
                height: 800,
            },
            dialog_policy: DialogPolicy::Pending,
            download_policy: DownloadPolicy::Allow,
            downloads: VecDeque::new(),
            upload_policy: UploadPolicy::deny(),
            upload_approver: None,
            last_uploaded_files: None,
            default_snapshot: None,
        }
    }

    /// Creates a [`MockEngine`] advertising only `capabilities`.
    pub fn with_capabilities(capabilities: EngineCapabilities) -> Self {
        Self {
            capabilities,
            ..Self::new()
        }
    }

    /// Configures a deterministic [`RandomSource`] seed for reproducible `TabId`s.
    pub fn with_seed(mut self, seed: u64) -> Self {
        self.rng = Box::new(DeterministicRandom::new(seed));
        self
    }

    /// Overrides the [`UrlPolicy`] used when validating navigation URLs.
    pub fn with_url_policy(mut self, url_policy: UrlPolicy) -> Self {
        self.url_policy = url_policy;
        self
    }

    /// Sets a default [`RawSnapshot`] attached to newly created tabs.
    pub fn with_default_snapshot(mut self, snapshot: RawSnapshot) -> Self {
        self.default_snapshot = Some(snapshot);
        self
    }

    /// Sets the mock [`RawSnapshot`] returned for `tab_id`.
    pub fn set_tab_snapshot(
        &mut self,
        tab_id: TabId,
        snapshot: RawSnapshot,
    ) -> Result<(), BrowserError> {
        let tab = self.tab_mut(tab_id)?;
        tab.title = snapshot.title.clone();
        tab.snapshot = snapshot;
        Ok(())
    }

    /// Sets the mock `loading` and `dom_ready` flags for `tab_id`.
    pub fn set_tab_loading_state(
        &mut self,
        tab_id: TabId,
        loading: bool,
        dom_ready: bool,
    ) -> Result<(), BrowserError> {
        let tab = self.tab_mut(tab_id)?;
        tab.loading = loading;
        tab.dom_ready = dom_ready;
        Ok(())
    }

    /// Configures the [`DialogPolicy`] used when [`Self::open_dialog`] is called.
    pub fn set_dialog_policy(&mut self, policy: DialogPolicy) {
        self.dialog_policy = policy;
    }

    /// Overrides the [`DownloadPolicy`] enforced by download operations.
    pub fn with_download_policy(mut self, policy: DownloadPolicy) -> Self {
        self.download_policy = policy;
        self
    }

    /// Configures the [`DownloadPolicy`] enforced by download operations.
    pub fn set_download_policy(&mut self, policy: DownloadPolicy) {
        self.download_policy = policy;
    }

    /// Overrides the [`UploadPolicy`] enforced by [`BrowserEngine::upload_files`].
    pub fn with_upload_policy(mut self, policy: UploadPolicy) -> Self {
        self.upload_policy = policy;
        self
    }

    /// Configures the [`UploadPolicy`] enforced by [`BrowserEngine::upload_files`].
    pub fn set_upload_policy(&mut self, policy: UploadPolicy) {
        self.upload_policy = policy;
    }

    /// Configures an optional human-approval callback for out-of-directory uploads.
    pub fn with_upload_approver(mut self, approver: UploadApprover) -> Self {
        self.upload_approver = Some(approver);
        self
    }

    /// Returns the last `(tab_id, bridge_element_id, basenames)` uploaded via [`Self::upload_files`].
    pub fn last_uploaded_files(&self) -> Option<&(TabId, String, Vec<String>)> {
        self.last_uploaded_files.as_ref()
    }

    /// Simulates a download starting with a sanitized filename.
    pub fn start_download(
        &mut self,
        tab_id: Option<TabId>,
        suggested_filename: &str,
        mime_type: Option<&str>,
        bytes_received: u64,
    ) -> Result<DownloadInfo, BrowserError> {
        self.require(Capability::Downloads)?;
        self.require_download_policy()?;
        let info = DownloadInfo {
            download_id: DownloadId::generate(self.rng.as_mut()),
            tab_id,
            filename: sanitize_filename(suggested_filename),
            mime_type: mime_type.map(str::to_owned),
            state: DownloadState::InProgress,
            bytes_received,
            path: None,
        };
        if self.downloads.len() >= MAX_TRACKED_DOWNLOADS {
            self.downloads.pop_front();
        }
        self.downloads.push_back(info.clone());
        Ok(info)
    }

    /// Simulates an in-progress download completing at `path`.
    pub fn complete_download(
        &mut self,
        download_id: DownloadId,
        bytes_received: u64,
        path: impl Into<String>,
    ) -> Result<DownloadInfo, BrowserError> {
        let entry = self
            .downloads
            .iter_mut()
            .find(|d| d.download_id == download_id)
            .ok_or_else(|| BrowserError::InvalidArgument {
                message: format!("download not found: {download_id}"),
            })?;
        entry.state = DownloadState::Completed;
        entry.bytes_received = bytes_received;
        entry.path = Some(path.into());
        Ok(entry.clone())
    }

    /// Simulates a non-navigation significant DOM mutation on `tab_id`,
    /// advancing `revision` without incrementing `navigation_epoch`.
    pub fn simulate_dom_mutation(
        &mut self,
        tab_id: TabId,
    ) -> Result<DocumentRevision, BrowserError> {
        let tab = self.tab_mut(tab_id)?;
        tab.revision = tab.revision.next();
        Ok(tab.revision)
    }

    /// Simulates an in-progress download failing.
    pub fn fail_download(&mut self, download_id: DownloadId) -> Result<DownloadInfo, BrowserError> {
        let entry = self
            .downloads
            .iter_mut()
            .find(|d| d.download_id == download_id)
            .ok_or_else(|| BrowserError::InvalidArgument {
                message: format!("download not found: {download_id}"),
            })?;
        entry.state = DownloadState::Failed;
        entry.path = None;
        Ok(entry.clone())
    }

    fn require_download_policy(&self) -> Result<(), BrowserError> {
        if self.download_policy.is_allowed() {
            Ok(())
        } else {
            Err(BrowserError::PermissionDenied {
                action: "page_downloads".to_owned(),
            })
        }
    }

    /// Simulates a native JavaScript dialog opening on `tab_id`.
    pub fn open_dialog(&mut self, tab_id: TabId, dialog: DialogInfo) -> Result<(), BrowserError> {
        let policy = self.dialog_policy;
        let tab = self.tab_mut(tab_id)?;
        match policy {
            DialogPolicy::Pending => {
                tab.pending_dialog = Some(dialog);
            }
            DialogPolicy::AutoDismiss => {
                tab.pending_dialog = None;
                tab.last_dialog_response = Some(DialogResponse {
                    action: DialogAction::Dismiss,
                    prompt_text: None,
                });
            }
        }
        Ok(())
    }

    /// Returns the most recent [`DialogResponse`] recorded for `tab_id`, if any.
    pub fn last_dialog_response(
        &self,
        tab_id: TabId,
    ) -> Result<Option<&DialogResponse>, BrowserError> {
        Ok(self.tab(tab_id)?.last_dialog_response.as_ref())
    }

    fn require(&self, capability: Capability) -> Result<(), BrowserError> {
        if self.capabilities.has(capability) {
            Ok(())
        } else {
            Err(BrowserError::UnsupportedCapability { capability })
        }
    }

    fn tab(&self, tab_id: TabId) -> Result<&MockTab, BrowserError> {
        self.tabs
            .get(&tab_id)
            .ok_or(BrowserError::TabNotFound { tab_id })
    }

    fn tab_mut(&mut self, tab_id: TabId) -> Result<&mut MockTab, BrowserError> {
        self.tabs
            .get_mut(&tab_id)
            .ok_or(BrowserError::TabNotFound { tab_id })
    }

    fn step_history(
        &mut self,
        tab_id: TabId,
        delta: isize,
    ) -> Result<NavigationOutcome, BrowserError> {
        self.require(Capability::Navigation)?;
        let tab = self.tab_mut(tab_id)?;
        let next_idx = tab.history_index.checked_add_signed(delta);
        let Some(idx) = next_idx.filter(|&i| i < tab.history.len()) else {
            return Ok(NavigationOutcome {
                url: tab.current_url().to_owned(),
                title: tab.title.clone(),
                revision: tab.revision,
                navigated: false,
            });
        };
        tab.history_index = idx;
        tab.advance_navigation_revision();
        let url = tab.current_url().to_owned();
        tab.title = url.clone();
        tab.snapshot.url = url.clone();
        tab.snapshot.title = tab.title.clone();
        Ok(NavigationOutcome {
            url,
            title: tab.title.clone(),
            revision: tab.revision,
            navigated: true,
        })
    }

    fn mock_input_action(
        &self,
        tab_id: TabId,
        dom_changed: bool,
    ) -> Result<ActionOutcome, BrowserError> {
        self.require(Capability::Input)?;
        let _ = self.tab(tab_id)?;
        Ok(ActionOutcome {
            performed: true,
            navigation_observed: false,
            dom_changed,
            effect: None,
        })
    }
}

impl BrowserEngine for MockEngine {
    fn capabilities(&self) -> EngineCapabilities {
        self.capabilities
    }

    fn engine_info(&self) -> EngineInfo {
        EngineInfo {
            name: "mock".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
        }
    }

    fn create_tab(&mut self, initial_url: Option<&str>) -> Result<TabState, BrowserError> {
        self.require(Capability::Tabs)?;
        let url = match initial_url {
            Some(raw) => {
                self.url_policy.validate(raw)?;
                raw.to_owned()
            }
            None => DEFAULT_URL.to_owned(),
        };
        let tab_id = TabId::generate(self.rng.as_mut());
        let snapshot = self
            .default_snapshot
            .clone()
            .unwrap_or_else(|| RawSnapshot {
                url: url.clone(),
                title: String::new(),
                elements: Vec::new(),
                truncated: false,
                warnings: Vec::new(),
            });
        let title = if snapshot.title.is_empty() {
            url.clone()
        } else {
            snapshot.title.clone()
        };
        let tab = MockTab {
            tab_id,
            title,
            loading: false,
            dom_ready: true,
            revision: DocumentRevision::FIRST,
            navigation_epoch: 1,
            history: vec![url],
            history_index: 0,
            snapshot,
            pending_dialog: None,
            last_dialog_response: None,
        };
        self.tabs.insert(tab_id, tab);
        self.tab_order.push(tab_id);
        self.active_tab = Some(tab_id);
        Ok(self.tabs[&tab_id].to_state(self.active_tab))
    }

    fn close_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
        self.require(Capability::Tabs)?;
        if self.tabs.remove(&tab_id).is_none() {
            return Err(BrowserError::TabNotFound { tab_id });
        }
        self.tab_order.retain(|id| *id != tab_id);
        if self.active_tab == Some(tab_id) {
            self.active_tab = self.tab_order.last().copied();
        }
        Ok(())
    }

    fn focus_tab(&mut self, tab_id: TabId) -> Result<(), BrowserError> {
        self.require(Capability::Tabs)?;
        let _ = self.tab(tab_id)?;
        self.active_tab = Some(tab_id);
        Ok(())
    }

    fn list_tabs(&self) -> Result<Vec<TabState>, BrowserError> {
        self.require(Capability::Tabs)?;
        Ok(self
            .tab_order
            .iter()
            .filter_map(|id| self.tabs.get(id))
            .map(|tab| tab.to_state(self.active_tab))
            .collect())
    }

    fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<NavigationOutcome, BrowserError> {
        self.require(Capability::Navigation)?;
        self.url_policy.validate(url)?;
        let tab = self.tab_mut(tab_id)?;
        tab.history.truncate(tab.history_index + 1);
        tab.history.push(url.to_owned());
        tab.history_index = tab.history.len() - 1;
        tab.advance_navigation_revision();
        tab.title = url.to_owned();
        tab.snapshot.url = url.to_owned();
        tab.snapshot.title = tab.title.clone();
        Ok(NavigationOutcome {
            url: url.to_owned(),
            title: tab.title.clone(),
            revision: tab.revision,
            navigated: true,
        })
    }

    fn reload(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.require(Capability::Navigation)?;
        let tab = self.tab_mut(tab_id)?;
        tab.advance_navigation_revision();
        Ok(NavigationOutcome {
            url: tab.current_url().to_owned(),
            title: tab.title.clone(),
            revision: tab.revision,
            navigated: true,
        })
    }

    fn go_back(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.step_history(tab_id, -1)
    }

    fn go_forward(&mut self, tab_id: TabId) -> Result<NavigationOutcome, BrowserError> {
        self.step_history(tab_id, 1)
    }

    fn tab_state(&self, tab_id: TabId) -> Result<TabState, BrowserError> {
        self.require(Capability::State)?;
        let tab = self.tab(tab_id)?;
        Ok(tab.to_state(self.active_tab))
    }

    fn eval_bridge(
        &mut self,
        tab_id: TabId,
        request: &BridgeRequest,
    ) -> Result<BridgeResponse, BrowserError> {
        self.require(Capability::BridgeScript)?;
        let tab = self.tab(tab_id)?;
        let result = match &request.op {
            BridgeOp::Snapshot(_) => BridgeResult::Snapshot(tab.snapshot.clone()),
            BridgeOp::Read(_) => {
                let markdown = format!("# {}", tab.title);
                let char_count = markdown.chars().count();
                BridgeResult::Read(RawReadResult {
                    url: tab.current_url().to_owned(),
                    title: tab.title.clone(),
                    markdown,
                    truncated: false,
                    char_count,
                    warnings: Vec::new(),
                })
            }
            BridgeOp::Click(_)
            | BridgeOp::Hover(_)
            | BridgeOp::Drag(_)
            | BridgeOp::Type(_)
            | BridgeOp::PressKey(_)
            | BridgeOp::Scroll(_)
            | BridgeOp::Select(_)
            | BridgeOp::UploadFile(_)
            | BridgeOp::Wait(_) => BridgeResult::Action(ActionOutcome {
                performed: true,
                navigation_observed: false,
                dom_changed: false,
                effect: None,
            }),
            BridgeOp::ScreenshotMetrics(req) => {
                let element_rect = req.element_id.as_ref().map(|_| page_bridge::ElementRect {
                    x: 10.0,
                    y: 20.0,
                    width: 100.0,
                    height: 50.0,
                });
                BridgeResult::ScreenshotMetrics(page_bridge::ScreenshotMetrics {
                    viewport_width: f64::from(self.window_size.width),
                    viewport_height: f64::from(self.window_size.height),
                    scroll_width: f64::from(self.window_size.width),
                    scroll_height: f64::from(self.window_size.height) * 2.0,
                    scroll_x: 0.0,
                    scroll_y: 0.0,
                    device_pixel_ratio: 1.0,
                    element_rect,
                    annotate_rects: Vec::new(),
                })
            }
        };
        Ok(BridgeResponse {
            request_id: request.request_id.clone(),
            revision: tab.revision,
            result,
        })
    }

    fn capture_snapshot(
        &mut self,
        tab_id: TabId,
        _options: &SnapshotRequest,
    ) -> Result<RawSnapshot, BrowserError> {
        self.require(Capability::Snapshot)?;
        let tab = self.tab(tab_id)?;
        let mut snap = tab.snapshot.clone();
        if let Some(dialog) = &tab.pending_dialog {
            snap.warnings.push(dialog.warning_text());
        }
        Ok(snap)
    }

    fn read_page(
        &mut self,
        tab_id: TabId,
        options: &ReadRequest,
    ) -> Result<RawReadResult, BrowserError> {
        self.require(Capability::Read)?;
        options.validate()?;
        let tab = self.tab(tab_id)?;
        if let Some(dialog) = &tab.pending_dialog {
            return Ok(RawReadResult {
                url: tab.current_url().to_owned(),
                title: tab.title.clone(),
                markdown: String::new(),
                truncated: false,
                char_count: 0,
                warnings: vec![dialog.warning_text()],
            });
        }
        let markdown = format!("# {}", tab.title);
        let char_count = markdown.chars().count();
        Ok(RawReadResult {
            url: tab.current_url().to_owned(),
            title: tab.title.clone(),
            markdown,
            truncated: false,
            char_count,
            warnings: Vec::new(),
        })
    }

    fn click(&mut self, tab_id: TabId, _element_id: &str) -> Result<ActionOutcome, BrowserError> {
        self.mock_input_action(tab_id, false)
    }

    fn hover(&mut self, tab_id: TabId, _element_id: &str) -> Result<ActionOutcome, BrowserError> {
        self.mock_input_action(tab_id, false)
    }

    fn drag(
        &mut self,
        tab_id: TabId,
        request: &DragRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        request.validate()?;
        self.mock_input_action(tab_id, true)
    }

    fn type_text(
        &mut self,
        tab_id: TabId,
        _request: &TypeRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.mock_input_action(tab_id, true)
    }

    fn press_key(
        &mut self,
        tab_id: TabId,
        _request: &PressKeyRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.mock_input_action(tab_id, false)
    }

    fn scroll(
        &mut self,
        tab_id: TabId,
        _request: &ScrollRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.mock_input_action(tab_id, false)
    }

    fn select(
        &mut self,
        tab_id: TabId,
        request: &SelectRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        request.validate()?;
        self.mock_input_action(tab_id, true)
    }

    fn wait(
        &mut self,
        tab_id: TabId,
        request: &WaitRequest,
    ) -> Result<ActionOutcome, BrowserError> {
        self.require(Capability::Input)?;
        request.validate()?;
        let tab = self.tab(tab_id)?;
        let satisfied = match &request.condition {
            BridgeWaitCondition::DomReady
            | BridgeWaitCondition::NavigationComplete
            | BridgeWaitCondition::NetworkIdle { .. } => !tab.loading,
            BridgeWaitCondition::ElementVisible { element_id } => tab
                .snapshot
                .elements
                .iter()
                .find(|el| el.bridge_id == *element_id)
                .is_some_and(|el| el.visible),
            BridgeWaitCondition::ElementEnabled { element_id } => tab
                .snapshot
                .elements
                .iter()
                .find(|el| el.bridge_id == *element_id)
                .is_some_and(|el| el.enabled),
            BridgeWaitCondition::TextPresent { text } => mock_tab_contains_text(tab, text),
            BridgeWaitCondition::TextGone { text } => !mock_tab_contains_text(tab, text),
            BridgeWaitCondition::UrlMatches { pattern } => tab.current_url().contains(pattern),
        };
        if !satisfied {
            return Err(BrowserError::Timeout {
                operation: "wait".to_owned(),
                timeout_ms: u64::from(request.timeout_ms),
            });
        }
        Ok(ActionOutcome {
            performed: true,
            navigation_observed: false,
            dom_changed: false,
            effect: None,
        })
    }

    fn capture_screenshot(
        &mut self,
        tab_id: TabId,
        options: &ScreenshotOptions,
    ) -> Result<ScreenshotData, BrowserError> {
        self.require(Capability::Screenshot)?;
        options.validate()?;
        if options.element_id.is_some() || options.full_page || options.annotate {
            self.require(Capability::BridgeScript)?;
        }
        let tab = self.tab(tab_id)?;
        if let Some(expected) = options.expected_revision {
            if tab.revision != expected {
                return Err(BrowserError::NavigationInProgress { tab_id });
            }
        }
        let bytes = match options.format {
            ScreenshotFormat::Png => MOCK_PNG_1X1.to_vec(),
            ScreenshotFormat::Jpeg => MOCK_JPEG_1X1.to_vec(),
        };
        if bytes.len() > options.limits.max_bytes {
            return Err(BrowserError::ResourceLimit {
                limit: format!(
                    "screenshot size {} exceeds max_bytes {}",
                    bytes.len(),
                    options.limits.max_bytes
                ),
            });
        }
        let annotations = if options.annotate {
            options
                .annotate_targets
                .iter()
                .enumerate()
                .filter(|(_, target)| {
                    tab.snapshot
                        .elements
                        .iter()
                        .any(|el| el.bridge_id == target.bridge_id && el.visible)
                })
                .map(|(idx, target)| crate::ScreenshotAnnotation {
                    element_id: target.element_id.clone(),
                    role: target.role.clone(),
                    name: target.name.clone(),
                    x: 10.0,
                    y: 20.0 + (idx as f64) * 30.0,
                    width: 100.0,
                    height: 24.0,
                    badge_x: 0,
                    badge_y: 0,
                    badge_width: 1,
                    badge_height: 1,
                })
                .collect()
        } else {
            Vec::new()
        };
        Ok(ScreenshotData {
            format: options.format,
            bytes,
            width: 1,
            height: 1,
            truncated: false,
            warnings: Vec::new(),
            document_revision: Some(tab.revision),
            annotations,
        })
    }

    fn resize_window(&mut self, width: u32, height: u32) -> Result<WindowSize, BrowserError> {
        let size = validate_window_size(width, height)?;
        self.window_size = size;
        Ok(size)
    }

    fn respond_dialog(
        &mut self,
        tab_id: TabId,
        response: &DialogResponse,
    ) -> Result<(), BrowserError> {
        self.require(Capability::Dialogs)?;
        let tab = self.tab_mut(tab_id)?;
        if tab.pending_dialog.take().is_none() {
            return Err(BrowserError::InvalidArgument {
                message: format!("no active dialog in tab {tab_id}"),
            });
        }
        tab.last_dialog_response = Some(response.clone());
        Ok(())
    }

    fn list_downloads(&self) -> Result<Vec<DownloadInfo>, BrowserError> {
        self.require(Capability::Downloads)?;
        self.require_download_policy()?;
        Ok(self.downloads.iter().cloned().collect())
    }

    fn cancel_download(&mut self, download_id: DownloadId) -> Result<DownloadInfo, BrowserError> {
        self.require(Capability::Downloads)?;
        self.require_download_policy()?;
        let entry = self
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

    fn upload_files(
        &mut self,
        tab_id: TabId,
        element_id: &str,
        paths: &[String],
    ) -> Result<ActionOutcome, BrowserError> {
        self.require(Capability::FileUpload)?;
        let tab = self.tab(tab_id)?;
        if let Some(el) = tab
            .snapshot
            .elements
            .iter()
            .find(|el| el.bridge_id == element_id)
        {
            if el.input_type.as_deref() != Some("file") {
                return Err(BrowserError::InvalidArgument {
                    message: "element is not a file input".to_owned(),
                });
            }
            if !el.enabled {
                return Err(BrowserError::InvalidArgument {
                    message: "file input is disabled".to_owned(),
                });
            }
        }
        let prepared = crate::upload::prepare_upload_request(
            element_id,
            paths,
            &self.upload_policy,
            self.upload_approver.as_ref(),
        )?;
        let names = prepared.files.into_iter().map(|f| f.name).collect();
        self.last_uploaded_files = Some((tab_id, element_id.to_owned(), names));
        Ok(ActionOutcome {
            performed: true,
            navigation_observed: false,
            dom_changed: true,
            effect: None,
        })
    }
}

fn mock_tab_contains_text(tab: &MockTab, needle: &str) -> bool {
    if tab.snapshot.title.contains(needle) {
        return true;
    }
    tab.snapshot.elements.iter().any(|el| {
        el.text.as_deref().is_some_and(|t| t.contains(needle))
            || el.name.as_deref().is_some_and(|n| n.contains(needle))
    })
}
