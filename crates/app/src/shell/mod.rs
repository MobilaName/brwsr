//! Desktop shell state, actions, and `browser-core` controller.
//!
//! All UI actions are parsed as strict [`ShellAction`] values and dispatched
//! exclusively through [`BrowserHandle`] (`browser-core`). The shell never
//! touches `wry::WebView` or `browser-engine-wry` directly.

use browser_core::{BrowserEvent, BrowserHandle};
use browser_domain::{BrowserError, TabId};
use browser_engine::TabState;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub mod chrome;
pub use chrome::{run_desktop_shell, ShellConfig, ShellRuntimeHandle, CHROME_HEIGHT};

/// Typed errors produced by the desktop shell layer.
#[derive(Debug, Error)]
pub enum ShellError {
    /// Incoming IPC payload from the chrome view failed strict schema parsing.
    #[error("invalid shell action: {detail}")]
    InvalidAction {
        /// Reason the action payload was rejected.
        detail: String,
    },
    /// Underlying `browser-core` command error.
    #[error(transparent)]
    Browser(#[from] BrowserError),
}

/// MCP server status displayed in the desktop shell status indicator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum McpStatus {
    /// MCP server is stopped/disabled.
    Stopped,
    /// MCP server is starting up.
    Starting,
    /// MCP server is listening on a local loopback endpoint.
    Ready {
        /// Loopback HTTP endpoint URL (never includes bearer token).
        endpoint: String,
    },
    /// MCP server failed to start or encountered an error.
    Error {
        /// Human-readable status summary (no secrets).
        message: String,
    },
}

/// Whisper speech-to-text model status displayed in the desktop shell toolbar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum WhisperModelStatus {
    /// Pinned Whisper model is present and ready for transcription.
    Ready,
    /// Pinned Whisper model is missing from disk.
    Missing,
    /// Pinned Whisper model is currently being downloaded.
    Downloading {
        /// Number of bytes downloaded so far.
        downloaded_bytes: u64,
        /// Total expected bytes, if known.
        total_bytes: Option<u64>,
    },
    /// Whisper model download failed.
    Error {
        /// Human-readable status summary (never includes filesystem paths or secrets).
        message: String,
    },
}

/// Tab item projected to the shell tab bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellTab {
    /// Unique tab identifier.
    pub tab_id: TabId,
    /// Display title for the tab.
    pub title: String,
    /// Current tab URL.
    pub url: String,
    /// Whether the tab is currently loading.
    pub loading: bool,
    /// Whether this tab is currently active.
    pub active: bool,
}

/// User-initiated action emitted by the chrome UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ShellAction {
    /// Open a new tab.
    NewTab,
    /// Close an existing tab.
    CloseTab {
        /// Target tab to close.
        tab_id: TabId,
    },
    /// Close the currently active tab.
    CloseActiveTab,
    /// Switch focus to an existing tab.
    SwitchTab {
        /// Target tab to focus.
        tab_id: TabId,
    },
    /// Switch to the next tab in tab-bar order (wrapping around).
    NextTab,
    /// Switch to the previous tab in tab-bar order (wrapping around).
    PreviousTab,
    /// Switch to a tab by 1-based shortcut number (`1..=8`, or `9` for the last tab).
    SwitchToTabNumber {
        /// 1-based tab number (`1..=9`).
        number: u8,
    },
    /// Navigate the active tab to `url`.
    Navigate {
        /// Destination URL or address bar input.
        url: String,
    },
    /// Navigate backward in the active tab's history.
    GoBack,
    /// Navigate forward in the active tab's history.
    GoForward,
    /// Reload the active tab.
    Reload,
    /// Trigger an in-app download of the pinned Whisper model.
    DownloadWhisperModel,
}

impl ShellAction {
    /// Parses a JSON IPC payload into a [`ShellAction`] using strict schema rules.
    pub fn from_json(raw: &str) -> Result<Self, ShellError> {
        let value: serde_json::Value =
            serde_json::from_str(raw).map_err(|err| ShellError::InvalidAction {
                detail: err.to_string(),
            })?;
        let action: Self =
            serde_json::from_value(value.clone()).map_err(|err| ShellError::InvalidAction {
                detail: err.to_string(),
            })?;
        if matches!(
            action,
            Self::NewTab
                | Self::CloseActiveTab
                | Self::NextTab
                | Self::PreviousTab
                | Self::GoBack
                | Self::GoForward
                | Self::Reload
                | Self::DownloadWhisperModel
        ) && value.as_object().is_some_and(|obj| obj.len() != 1)
        {
            return Err(ShellError::InvalidAction {
                detail: "unknown field in shell action".to_owned(),
            });
        }
        Ok(action)
    }
}

/// Complete UI projection pushed to the desktop chrome view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellState {
    /// Ordered list of open tabs.
    pub tabs: Vec<ShellTab>,
    /// Currently active tab, if any.
    pub active_tab: Option<TabId>,
    /// URL shown in the address bar.
    pub address_url: String,
    /// Window / active tab title.
    pub title: String,
    /// Active tab loading indicator.
    pub loading: bool,
    /// Whether Back is enabled for the active tab.
    pub can_go_back: bool,
    /// Whether Forward is enabled for the active tab.
    pub can_go_forward: bool,
    /// Current MCP server status indicator.
    pub mcp_status: McpStatus,
    /// Current Whisper model availability / download status.
    pub whisper_status: WhisperModelStatus,
    /// Last non-fatal error message to surface in the UI, if any.
    pub last_error: Option<String>,
}

impl ShellState {
    /// Creates an empty initial [`ShellState`] with the given `mcp_status`.
    pub fn initial(mcp_status: McpStatus) -> Self {
        Self {
            tabs: Vec::new(),
            active_tab: None,
            address_url: String::new(),
            title: "Agent Browser".to_owned(),
            loading: false,
            can_go_back: false,
            can_go_forward: false,
            mcp_status,
            whisper_status: WhisperModelStatus::Missing,
            last_error: None,
        }
    }

    /// Serializes this state snapshot to JSON for the chrome view.
    pub fn to_json(&self) -> Result<String, ShellError> {
        serde_json::to_string(self).map_err(|err| ShellError::InvalidAction {
            detail: err.to_string(),
        })
    }
}

/// Drives [`BrowserHandle`] commands from [`ShellAction`]s and maintains [`ShellState`].
pub struct ShellController {
    handle: BrowserHandle,
    state: ShellState,
}

impl ShellController {
    /// Creates a new controller bound to `handle` and an initial `mcp_status`.
    pub fn new(handle: BrowserHandle, mcp_status: McpStatus) -> Self {
        Self {
            handle,
            state: ShellState::initial(mcp_status),
        }
    }

    /// Returns the current projected [`ShellState`].
    pub fn state(&self) -> &ShellState {
        &self.state
    }

    /// Updates the MCP status indicator and returns the updated state.
    pub fn set_mcp_status(&mut self, status: McpStatus) -> ShellState {
        self.state.mcp_status = status;
        self.state.clone()
    }

    /// Updates the Whisper model status indicator and returns the updated state.
    pub fn set_whisper_status(&mut self, status: WhisperModelStatus) -> ShellState {
        self.state.whisper_status = status;
        self.state.clone()
    }

    /// Applies an asynchronous [`BrowserEvent`] from `browser-core`'s event bus.
    /// Returns `true` when the projected [`ShellState`] changed.
    pub fn apply_browser_event(&mut self, event: &BrowserEvent) -> bool {
        match event {
            BrowserEvent::NavigationStarted { tab_id, url, .. } => {
                self.update_tab(*tab_id, |tab| {
                    tab.url = url.clone();
                    tab.loading = true;
                });
                if self.state.active_tab == Some(*tab_id) {
                    self.state.address_url = url.clone();
                    self.state.loading = true;
                }
                true
            }
            BrowserEvent::NavigationCompleted {
                tab_id, url, title, ..
            } => {
                let resolved_title = display_title(title, url);
                self.update_tab(*tab_id, |tab| {
                    tab.url = url.clone();
                    tab.title = resolved_title.clone();
                    tab.loading = false;
                });
                if self.state.active_tab == Some(*tab_id) {
                    self.state.address_url = url.clone();
                    self.state.title = resolved_title;
                    self.state.loading = false;
                }
                true
            }
            BrowserEvent::NavigationFailed {
                tab_id, error_code, ..
            } => {
                self.update_tab(*tab_id, |tab| {
                    tab.loading = false;
                });
                if self.state.active_tab == Some(*tab_id) {
                    self.state.loading = false;
                    self.state.last_error = Some(error_code.clone());
                }
                true
            }
            BrowserEvent::TabCreated { .. }
            | BrowserEvent::TabClosed { .. }
            | BrowserEvent::TabFocused { .. } => false,
        }
    }

    /// Refreshes [`ShellState`] from `browser-core` (`list_tabs` + `active_tab`).
    pub async fn sync_from_core(&mut self) -> ShellState {
        let active_tab = self.handle.active_tab().await;
        match self.handle.list_tabs().await {
            Ok(tabs) => self.apply_tab_list(tabs, active_tab),
            Err(err) => self.state.last_error = Some(err.to_string()),
        }
        self.state.clone()
    }

    /// Executes a [`ShellAction`] exclusively via [`BrowserHandle`] and returns the new state.
    pub async fn handle_action(&mut self, action: ShellAction) -> ShellState {
        self.state.last_error = None;
        let result = self.dispatch_action(action).await;
        if let Err(err) = result {
            self.state.last_error = Some(err.to_string());
        }
        self.sync_from_core().await
    }

    async fn dispatch_action(&self, action: ShellAction) -> Result<(), BrowserError> {
        match action {
            ShellAction::NewTab => {
                let _ = self.handle.create_tab(None).await?;
                Ok(())
            }
            ShellAction::CloseTab { tab_id } => self.handle.close_tab(tab_id).await,
            ShellAction::CloseActiveTab => {
                if let Some(tab_id) = self.handle.active_tab().await {
                    self.handle.close_tab(tab_id).await?;
                }
                Ok(())
            }
            ShellAction::SwitchTab { tab_id } => {
                let _ = self.handle.switch_tab(tab_id).await?;
                Ok(())
            }
            ShellAction::NextTab => self.step_active_tab(1).await,
            ShellAction::PreviousTab => self.step_active_tab(-1).await,
            ShellAction::SwitchToTabNumber { number } => self.switch_to_tab_number(number).await,
            ShellAction::Navigate { url } => {
                let tab_id = self.require_active_tab().await?;
                let normalized = normalize_address_input(&url);
                let _ = self.handle.navigate(tab_id, &normalized).await?;
                Ok(())
            }
            ShellAction::GoBack => {
                let tab_id = self.require_active_tab().await?;
                let _ = self.handle.go_back(tab_id).await?;
                Ok(())
            }
            ShellAction::GoForward => {
                let tab_id = self.require_active_tab().await?;
                let _ = self.handle.go_forward(tab_id).await?;
                Ok(())
            }
            ShellAction::Reload => {
                let tab_id = self.require_active_tab().await?;
                let _ = self.handle.reload(tab_id).await?;
                Ok(())
            }
            ShellAction::DownloadWhisperModel => Ok(()),
        }
    }

    async fn require_active_tab(&self) -> Result<TabId, BrowserError> {
        self.handle
            .active_tab()
            .await
            .ok_or_else(|| BrowserError::InvalidArgument {
                message: "no active tab".to_owned(),
            })
    }

    async fn step_active_tab(&self, delta: isize) -> Result<(), BrowserError> {
        let tabs = self.handle.list_tabs().await?;
        if tabs.len() <= 1 {
            return Ok(());
        }
        let active_id = self.handle.active_tab().await;
        let current_idx = active_id
            .and_then(|id| tabs.iter().position(|tab| tab.tab_id == id))
            .unwrap_or(0);
        let len = isize::try_from(tabs.len()).unwrap_or(isize::MAX);
        let next_idx = usize::try_from((current_idx as isize + delta).rem_euclid(len)).unwrap_or(0);
        if let Some(target) = tabs.get(next_idx) {
            let _ = self.handle.switch_tab(target.tab_id).await?;
        }
        Ok(())
    }

    async fn switch_to_tab_number(&self, number: u8) -> Result<(), BrowserError> {
        if !(1..=9).contains(&number) {
            return Err(BrowserError::InvalidArgument {
                message: format!("tab shortcut number must be 1..=9, got {number}"),
            });
        }
        let tabs = self.handle.list_tabs().await?;
        if tabs.is_empty() {
            return Ok(());
        }
        let target_idx = if number == 9 {
            tabs.len() - 1
        } else {
            usize::from(number - 1)
        };
        if let Some(target) = tabs.get(target_idx) {
            let _ = self.handle.switch_tab(target.tab_id).await?;
        }
        Ok(())
    }

    fn apply_tab_list(&mut self, tabs: Vec<TabState>, active_tab: Option<TabId>) {
        let resolved_active = active_tab.or_else(|| {
            tabs.iter()
                .find(|tab| tab.active)
                .or_else(|| tabs.first())
                .map(|tab| tab.tab_id)
        });

        self.state.active_tab = resolved_active;
        self.state.tabs = tabs
            .iter()
            .map(|tab| ShellTab {
                tab_id: tab.tab_id,
                title: display_title(&tab.title, &tab.url),
                url: tab.url.clone(),
                loading: tab.loading,
                active: Some(tab.tab_id) == resolved_active,
            })
            .collect();

        if let Some(active) = tabs.iter().find(|tab| Some(tab.tab_id) == resolved_active) {
            self.state.address_url = active.url.clone();
            self.state.title = display_title(&active.title, &active.url);
            self.state.loading = active.loading;
            self.state.can_go_back = active.can_go_back;
            self.state.can_go_forward = active.can_go_forward;
        } else {
            self.state.address_url.clear();
            self.state.title = "Agent Browser".to_owned();
            self.state.loading = false;
            self.state.can_go_back = false;
            self.state.can_go_forward = false;
        }
    }

    fn update_tab(&mut self, tab_id: TabId, f: impl FnOnce(&mut ShellTab)) {
        if let Some(tab) = self.state.tabs.iter_mut().find(|t| t.tab_id == tab_id) {
            f(tab);
        }
    }
}

fn display_title(title: &str, url: &str) -> String {
    let trimmed = title.trim();
    if !trimmed.is_empty() {
        trimmed.to_owned()
    } else if !url.is_empty() {
        url.to_owned()
    } else {
        "New Tab".to_owned()
    }
}

/// Normalizes bare hostnames typed into the address bar to `https://` while
/// preserving explicit schemes (`http://`, `https://`, `about:blank`, etc.).
pub fn normalize_address_input(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "about:blank".to_owned();
    }
    if trimmed.contains("://") || trimmed.starts_with("about:") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    }
}
