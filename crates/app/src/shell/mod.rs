//! Desktop shell state, actions, and `browser-core` controller.
//!
//! All UI actions are parsed as strict [`ShellAction`] values and dispatched
//! exclusively through [`BrowserHandle`] (`browser-core`). The shell never
//! touches `wry::WebView` or `browser-engine-wry` directly.

use std::fmt;
use std::sync::{Arc, Mutex};

use browser_core::{BrowserEvent, BrowserHandle};
use browser_domain::{BrowserError, EntryId, TabId};
use browser_engine::TabState;
use credentials::{
    CredentialService, CredentialSummary, SaveCredential, SecretStore, SecretValue,
    UpdateCredential, VaultStatus,
};
use persistence::Db;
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
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Open or close the credentials manager drawer.
    SetCredentialsPanel {
        /// Whether the credentials panel is open.
        open: bool,
    },
    /// Save a new credential entry from the UI (password/TOTP write-only).
    SaveCredential {
        /// Primary domain host name.
        domain: String,
        /// Optional allowed domain aliases.
        #[serde(default)]
        allowed_domains: Vec<String>,
        /// Optional username or email.
        username: Option<String>,
        /// Optional human label.
        label: Option<String>,
        /// Optional password (write-only).
        password: Option<String>,
        /// Whether to generate a random password.
        #[serde(default)]
        generate_password: bool,
        /// Optional base32 TOTP secret (write-only).
        totp_secret: Option<String>,
    },
    /// Update an existing credential entry from the UI.
    UpdateCredential {
        /// Entry to update.
        entry_id: EntryId,
        /// New username (empty clears).
        username: Option<String>,
        /// New label (empty clears).
        label: Option<String>,
        /// New password (write-only).
        password: Option<String>,
        /// Whether to generate a new random password.
        #[serde(default)]
        generate_password: bool,
        /// New base32 TOTP secret (write-only).
        totp_secret: Option<String>,
    },
    /// Delete a credential entry (UI-only).
    DeleteCredential {
        /// Entry to delete.
        entry_id: EntryId,
    },
    /// Initialize a new portable credential vault with a user-chosen PIN (UI-only).
    InitializeVault {
        /// User-chosen vault PIN (redacted in `Debug`).
        pin: String,
    },
    /// Unlock the portable credential vault for the current session (UI-only).
    UnlockVault {
        /// User-entered vault PIN (redacted in `Debug`).
        pin: String,
    },
    /// Lock the portable credential vault and zeroize in-memory secrets (UI-only).
    LockVault,
    /// Change the portable credential vault PIN (UI-only).
    ChangeVaultPin {
        /// Current vault PIN (redacted in `Debug`).
        old_pin: String,
        /// New vault PIN (redacted in `Debug`).
        new_pin: String,
    },
    /// Migrate legacy SQLite + OS-keychain credentials into the unlocked portable vault (UI-only).
    MigrateLegacyCredentials,
    /// Delete migrated legacy SQLite + OS-keychain credentials (UI-only).
    ClearLegacyCredentials,
}

impl fmt::Debug for ShellAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NewTab => f.write_str("NewTab"),
            Self::CloseTab { tab_id } => {
                f.debug_struct("CloseTab").field("tab_id", tab_id).finish()
            }
            Self::CloseActiveTab => f.write_str("CloseActiveTab"),
            Self::SwitchTab { tab_id } => {
                f.debug_struct("SwitchTab").field("tab_id", tab_id).finish()
            }
            Self::NextTab => f.write_str("NextTab"),
            Self::PreviousTab => f.write_str("PreviousTab"),
            Self::SwitchToTabNumber { number } => f
                .debug_struct("SwitchToTabNumber")
                .field("number", number)
                .finish(),
            Self::Navigate { url } => f.debug_struct("Navigate").field("url", url).finish(),
            Self::GoBack => f.write_str("GoBack"),
            Self::GoForward => f.write_str("GoForward"),
            Self::Reload => f.write_str("Reload"),
            Self::DownloadWhisperModel => f.write_str("DownloadWhisperModel"),
            Self::SetCredentialsPanel { open } => f
                .debug_struct("SetCredentialsPanel")
                .field("open", open)
                .finish(),
            Self::SaveCredential {
                domain,
                allowed_domains,
                username,
                label,
                password,
                generate_password,
                totp_secret,
            } => f
                .debug_struct("SaveCredential")
                .field("domain", domain)
                .field("allowed_domains", allowed_domains)
                .field("username", username)
                .field("label", label)
                .field("password", &password.as_ref().map(|_| "<redacted>"))
                .field("generate_password", generate_password)
                .field("totp_secret", &totp_secret.as_ref().map(|_| "<redacted>"))
                .finish(),
            Self::UpdateCredential {
                entry_id,
                username,
                label,
                password,
                generate_password,
                totp_secret,
            } => f
                .debug_struct("UpdateCredential")
                .field("entry_id", entry_id)
                .field("username", username)
                .field("label", label)
                .field("password", &password.as_ref().map(|_| "<redacted>"))
                .field("generate_password", generate_password)
                .field("totp_secret", &totp_secret.as_ref().map(|_| "<redacted>"))
                .finish(),
            Self::DeleteCredential { entry_id } => f
                .debug_struct("DeleteCredential")
                .field("entry_id", entry_id)
                .finish(),
            Self::InitializeVault { .. } => f
                .debug_struct("InitializeVault")
                .field("pin", &"<redacted>")
                .finish(),
            Self::UnlockVault { .. } => f
                .debug_struct("UnlockVault")
                .field("pin", &"<redacted>")
                .finish(),
            Self::LockVault => f.write_str("LockVault"),
            Self::ChangeVaultPin { .. } => f
                .debug_struct("ChangeVaultPin")
                .field("old_pin", &"<redacted>")
                .field("new_pin", &"<redacted>")
                .finish(),
            Self::MigrateLegacyCredentials => f.write_str("MigrateLegacyCredentials"),
            Self::ClearLegacyCredentials => f.write_str("ClearLegacyCredentials"),
        }
    }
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
                | Self::LockVault
                | Self::MigrateLegacyCredentials
                | Self::ClearLegacyCredentials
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
    /// Non-secret credential metadata list for the UI manager.
    pub credentials: Vec<CredentialSummary>,
    /// Whether the credentials manager panel is currently open.
    pub credentials_open: bool,
    /// Current lock status of the portable credential vault.
    pub vault_status: VaultStatus,
    /// Number of legacy SQLite + OS-keychain credentials eligible for migration.
    pub legacy_credential_count: usize,
    /// Human-readable vault status or migration message for the UI, if any.
    pub vault_message: Option<String>,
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
            title: "Brwsr".to_owned(),
            loading: false,
            can_go_back: false,
            can_go_forward: false,
            mcp_status,
            whisper_status: WhisperModelStatus::Missing,
            credentials: Vec::new(),
            credentials_open: false,
            vault_status: VaultStatus::Uninitialized,
            legacy_credential_count: 0,
            vault_message: None,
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
    credentials: Option<Arc<CredentialService>>,
    legacy: Option<(Mutex<Db>, Arc<dyn SecretStore>)>,
    state: ShellState,
}

impl ShellController {
    /// Creates a new controller bound to `handle` and an initial `mcp_status`.
    pub fn new(handle: BrowserHandle, mcp_status: McpStatus) -> Self {
        Self {
            handle,
            credentials: None,
            legacy: None,
            state: ShellState::initial(mcp_status),
        }
    }

    /// Attaches a [`CredentialService`] for the UI credentials manager.
    #[must_use]
    pub fn with_credentials(mut self, credentials: Arc<CredentialService>) -> Self {
        self.set_credentials_service(credentials);
        self
    }

    /// Sets or replaces the [`CredentialService`] on a running controller.
    pub fn set_credentials_service(&mut self, credentials: Arc<CredentialService>) {
        self.state.vault_status = credentials.vault_status();
        self.credentials = Some(credentials);
        let _ = self.refresh_credentials();
    }

    /// Attaches legacy SQLite + [`SecretStore`] context for UI-triggered migration.
    #[must_use]
    pub fn with_legacy_credentials(mut self, db: Db, store: Arc<dyn SecretStore>) -> Self {
        self.set_legacy_credentials(db, store);
        self
    }

    /// Sets or replaces the legacy SQLite + [`SecretStore`] context on a running controller.
    pub fn set_legacy_credentials(&mut self, db: Db, store: Arc<dyn SecretStore>) {
        self.legacy = Some((Mutex::new(db), store));
        self.refresh_legacy_count();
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
            BrowserEvent::TabCreated { tab_id, url, .. } => {
                if !self.state.tabs.iter().any(|t| t.tab_id == *tab_id) {
                    for tab in &mut self.state.tabs {
                        tab.active = false;
                    }
                    let title = display_title("", url);
                    self.state.tabs.push(ShellTab {
                        tab_id: *tab_id,
                        title: title.clone(),
                        url: url.clone(),
                        loading: false,
                        active: true,
                    });
                    self.state.active_tab = Some(*tab_id);
                    self.state.address_url = url.clone();
                    self.state.title = title;
                    self.state.loading = false;
                    self.state.can_go_back = false;
                    self.state.can_go_forward = false;
                }
                true
            }
            BrowserEvent::TabClosed { tab_id } => {
                let prev_len = self.state.tabs.len();
                self.state.tabs.retain(|t| t.tab_id != *tab_id);
                if self.state.active_tab == Some(*tab_id) {
                    let next_active = self.state.tabs.last().map(|t| t.tab_id);
                    self.state.active_tab = next_active;
                    for tab in &mut self.state.tabs {
                        tab.active = Some(tab.tab_id) == next_active;
                    }
                    if let Some(active) = self.state.tabs.last() {
                        self.state.address_url = active.url.clone();
                        self.state.title = active.title.clone();
                        self.state.loading = active.loading;
                    } else {
                        self.state.address_url.clear();
                        self.state.title = "Brwsr".to_owned();
                        self.state.loading = false;
                        self.state.can_go_back = false;
                        self.state.can_go_forward = false;
                    }
                }
                self.state.tabs.len() != prev_len
            }
            BrowserEvent::TabFocused { tab_id } => {
                self.state.active_tab = Some(*tab_id);
                for tab in &mut self.state.tabs {
                    tab.active = tab.tab_id == *tab_id;
                }
                if let Some(active) = self.state.tabs.iter().find(|t| t.tab_id == *tab_id) {
                    self.state.address_url = active.url.clone();
                    self.state.title = active.title.clone();
                    self.state.loading = active.loading;
                }
                true
            }
            BrowserEvent::DialogOpened { .. } | BrowserEvent::DownloadUpdated { .. } => false,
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

    /// Opens a new empty tab when all tabs have been closed.
    pub async fn ensure_non_empty_tabs(&mut self) -> ShellState {
        if self.state.tabs.is_empty() {
            if let Err(err) = self.handle.create_tab(None).await {
                self.state.last_error = Some(err.to_string());
                return self.state.clone();
            }
            return self.sync_from_core().await;
        }
        self.state.clone()
    }

    /// Executes a [`ShellAction`] exclusively via [`BrowserHandle`] and returns the new state.
    pub async fn handle_action(&mut self, action: ShellAction) -> ShellState {
        self.state.last_error = None;
        let is_close = matches!(
            action,
            ShellAction::CloseTab { .. } | ShellAction::CloseActiveTab
        );
        let result = self.dispatch_action(action).await;
        if let Err(err) = result {
            self.state.last_error = Some(err.to_string());
        }
        let state = self.sync_from_core().await;
        if is_close && state.tabs.is_empty() {
            return self.ensure_non_empty_tabs().await;
        }
        state
    }

    async fn dispatch_action(&mut self, action: ShellAction) -> Result<(), BrowserError> {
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
            ShellAction::SetCredentialsPanel { open } => {
                self.state.credentials_open = open;
                if open {
                    self.refresh_credentials()?;
                }
                Ok(())
            }
            ShellAction::SaveCredential {
                domain,
                allowed_domains,
                username,
                label,
                password,
                generate_password,
                totp_secret,
            } => {
                let svc = self.require_credentials()?;
                svc.save(SaveCredential {
                    domain,
                    allowed_domains,
                    username,
                    label,
                    password: password.map(SecretValue::new),
                    generate_password,
                    totp_secret: totp_secret.map(SecretValue::new),
                })?;
                self.refresh_credentials()
            }
            ShellAction::UpdateCredential {
                entry_id,
                username,
                label,
                password,
                generate_password,
                totp_secret,
            } => {
                let svc = self.require_credentials()?;
                svc.update(UpdateCredential {
                    entry_id,
                    username,
                    label,
                    password: password.map(SecretValue::new),
                    generate_password,
                    totp_secret: totp_secret.map(SecretValue::new),
                })?;
                self.refresh_credentials()
            }
            ShellAction::DeleteCredential { entry_id } => {
                let svc = self.require_credentials()?;
                svc.delete(entry_id)?;
                self.refresh_credentials()
            }
            ShellAction::InitializeVault { .. }
            | ShellAction::UnlockVault { .. }
            | ShellAction::LockVault
            | ShellAction::ChangeVaultPin { .. }
            | ShellAction::MigrateLegacyCredentials
            | ShellAction::ClearLegacyCredentials => self.dispatch_vault_action(action),
        }
    }

    fn dispatch_vault_action(&mut self, action: ShellAction) -> Result<(), BrowserError> {
        self.state.vault_message = None;
        let message = match action {
            ShellAction::InitializeVault { pin } => {
                self.require_credentials()?.initialize_vault(&pin)?;
                "Vault initialized and unlocked.".to_owned()
            }
            ShellAction::UnlockVault { pin } => {
                self.require_credentials()?.unlock(&pin)?;
                "Vault unlocked.".to_owned()
            }
            ShellAction::LockVault => {
                self.require_credentials()?.lock();
                "Vault locked.".to_owned()
            }
            ShellAction::ChangeVaultPin { old_pin, new_pin } => {
                self.require_credentials()?.change_pin(&old_pin, &new_pin)?;
                "Vault PIN updated.".to_owned()
            }
            ShellAction::MigrateLegacyCredentials => {
                let report =
                    self.with_legacy_vault(|svc, db, store| svc.migrate_from_legacy(db, store))?;
                format!(
                    "Migrated {} entries ({} skipped, {} missing secrets).",
                    report.migrated, report.skipped_existing, report.missing_secrets
                )
            }
            ShellAction::ClearLegacyCredentials => {
                let removed =
                    self.with_legacy_vault(|svc, db, store| svc.clear_legacy(db, store))?;
                format!("Cleared {removed} legacy entries.")
            }
            _ => unreachable!("non-vault action passed to dispatch_vault_action"),
        };
        self.state.vault_message = Some(message);
        self.refresh_credentials()
    }

    fn with_legacy_vault<T>(
        &self,
        f: impl FnOnce(&CredentialService, &Db, &dyn SecretStore) -> Result<T, BrowserError>,
    ) -> Result<T, BrowserError> {
        let svc = self.require_credentials()?;
        let (db, store) = self.require_legacy()?;
        let guard = db.lock().map_err(|_| BrowserError::EngineError {
            detail: "legacy database lock poisoned".to_owned(),
        })?;
        f(svc, &guard, store.as_ref())
    }

    fn require_credentials(&self) -> Result<&CredentialService, BrowserError> {
        self.credentials
            .as_deref()
            .ok_or_else(|| BrowserError::EngineError {
                detail: "credential service is not available".to_owned(),
            })
    }

    fn require_legacy(&self) -> Result<&(Mutex<Db>, Arc<dyn SecretStore>), BrowserError> {
        self.legacy
            .as_ref()
            .ok_or_else(|| BrowserError::EngineError {
                detail: "legacy credential store is not available".to_owned(),
            })
    }

    fn refresh_legacy_count(&mut self) {
        if let Some((db, _)) = &self.legacy {
            if let Ok(guard) = db.lock() {
                if let Some(svc) = self.credentials.as_deref() {
                    if let Ok(count) = svc.legacy_entry_count(&guard) {
                        self.state.legacy_credential_count = count;
                    }
                } else if let Ok(rows) = guard.credentials().list() {
                    self.state.legacy_credential_count = rows.len();
                }
            }
        }
    }

    fn refresh_credentials(&mut self) -> Result<(), BrowserError> {
        let svc = self.require_credentials()?;
        let status = svc.vault_status();
        let list = svc.list(None)?;
        self.state.vault_status = status;
        self.state.credentials = list;
        self.refresh_legacy_count();
        Ok(())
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
            self.state.title = "Brwsr".to_owned();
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
