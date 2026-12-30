//! Application lifecycle, settings management, and MCP auto-start (ARCHITECTURE §11).
//!
//! Startup order:
//! 1. Load settings from SQLite (`<app_data_dir>/brwsr.db`).
//! 2. Initialize profile manager, active profile lock, and browser core.
//! 3. Bind the MCP loopback listener (`127.0.0.1`) when MCP is enabled.
//! 4. Load or generate the local bearer token (`0600` in `<app_data_dir>`).
//! 5. Publish the connection manifest (endpoint + `token_file`, never the token).
//! 6. Report ready status.
//!
//! Shutdown order:
//! 1. Stop accepting new MCP requests and cancel in-flight calls within a bounded timeout.
//! 2. Close open tabs and flush supported profile state.
//! 3. Remove the connection manifest.
//! 4. Close the engine thread, profile lock, and SQLite connection.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use browser_core::{
    ActiveProfile, BrowserHandle, EngineActor, ProfileError, ProfileManager,
    DEFAULT_ENGINE_CHANNEL_CAPACITY,
};
use browser_domain::BrowserError;
use browser_engine::BrowserEngine;
use credentials::{CredentialService, MemoryStore};
use mcp_server::{
    ConnectionManifest, ManifestError, ManifestHandle, McpServerConfig, McpServerError,
    McpServerHandle, TokenStore,
};
use persistence::{Db, PersistenceError, PortPolicy, Settings};
use thiserror::Error;
use tokio::sync::mpsc;
use tracing::{info, warn};
use transcription::{
    are_models_ready, default_audio_capture, download_model_from_url, download_tinyasr_models,
    is_model_ready, resolve_model_path, resolve_vad_path_for_model, DownloadProgress,
    TinyAsrTranscriber, TranscriptionHandle, TranscriptionWorker, WorkerConfig,
};

use crate::shell::{McpStatus, WhisperModelStatus};

/// Default SQLite database filename inside the application-data directory.
pub const DEFAULT_DB_FILENAME: &str = "brwsr.db";
/// Default portable credential vault filename inside the application-data directory.
pub const DEFAULT_VAULT_FILENAME: &str = "vault.brwsr";
/// Default profile name created on first launch.
pub const DEFAULT_PROFILE_NAME: &str = "Default";
/// Default bounded timeout for graceful MCP and tab shutdown.
pub const DEFAULT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Typed errors returned by application lifecycle operations.
#[derive(Debug, Error)]
pub enum AppError {
    /// Persistence layer failure.
    #[error("persistence error: {0}")]
    Persistence(#[from] PersistenceError),
    /// Profile initialization or locking failure.
    #[error("profile error: {0}")]
    Profile(#[from] ProfileError),
    /// Browser core / engine failure.
    #[error("browser error: {0}")]
    Browser(#[from] BrowserError),
    /// MCP server bind or configuration failure.
    #[error("mcp server error: {0}")]
    McpServer(#[from] McpServerError),
    /// Token store or connection manifest failure.
    #[error("manifest error: {0}")]
    Manifest(#[from] ManifestError),
    /// Filesystem I/O failure.
    #[error("app io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Configuration for booting [`AppRuntime`].
#[derive(Debug, Clone)]
pub struct AppConfig {
    /// Application-data directory storing SQLite DB, token file, manifest, and default profiles.
    pub app_data_dir: PathBuf,
    /// Name of the default profile ensured on startup.
    pub default_profile_name: String,
    /// Bounded timeout for cancelling in-flight MCP calls and closing tabs on shutdown.
    pub shutdown_timeout: Duration,
}

impl AppConfig {
    /// Creates an [`AppConfig`] rooted at `app_data_dir`.
    #[must_use]
    pub fn new(app_data_dir: impl Into<PathBuf>) -> Self {
        Self {
            app_data_dir: app_data_dir.into(),
            default_profile_name: DEFAULT_PROFILE_NAME.to_owned(),
            shutdown_timeout: DEFAULT_SHUTDOWN_TIMEOUT,
        }
    }

    /// Resolves the default OS application-data directory for Brwsr.
    #[must_use]
    pub fn default_app_data_dir() -> PathBuf {
        default_os_app_data_dir()
    }
}

enum CredentialBackendMode {
    Memory,
    Portable,
}

/// Running application runtime owning persistence, active profile, browser core, and MCP server.
pub struct AppRuntime {
    config: AppConfig,
    settings: Settings,
    profile_manager: ProfileManager,
    active_profile: Option<ActiveProfile>,
    browser: Option<BrowserHandle>,
    engine_thread: Option<JoinHandle<()>>,
    whisper_model_path: PathBuf,
    transcription: Option<TranscriptionHandle>,
    credentials: Arc<CredentialService>,
    mcp_server: Option<McpServerHandle>,
    mcp_status: McpStatus,
}

impl AppRuntime {
    /// Boots the application in headless-core mode using a factory that constructs
    /// the [`BrowserEngine`] on its dedicated engine thread.
    pub async fn boot_headless<E, F>(config: AppConfig, make_engine: F) -> Result<Self, AppError>
    where
        E: BrowserEngine + 'static,
        F: FnOnce() -> E + Send + 'static,
    {
        let (browser, engine_thread) =
            EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, make_engine)?;
        Self::boot_internal(
            config,
            browser,
            Some(engine_thread),
            None,
            CredentialBackendMode::Memory,
        )
        .await
    }

    /// Boots the application in headless-core mode with a caller-supplied [`TranscriptionHandle`].
    pub async fn boot_headless_with_transcription<E, F>(
        config: AppConfig,
        make_engine: F,
        transcription: TranscriptionHandle,
    ) -> Result<Self, AppError>
    where
        E: BrowserEngine + 'static,
        F: FnOnce() -> E + Send + 'static,
    {
        let (browser, engine_thread) =
            EngineActor::spawn_thread(DEFAULT_ENGINE_CHANNEL_CAPACITY, make_engine)?;
        Self::boot_internal(
            config,
            browser,
            Some(engine_thread),
            Some(transcription),
            CredentialBackendMode::Memory,
        )
        .await
    }

    /// Boots the application using an already-running [`BrowserHandle`] (e.g. from the desktop shell).
    pub async fn boot_with_browser(
        config: AppConfig,
        browser: BrowserHandle,
    ) -> Result<Self, AppError> {
        Self::boot_internal(config, browser, None, None, CredentialBackendMode::Portable).await
    }

    async fn boot_internal(
        config: AppConfig,
        browser: BrowserHandle,
        engine_thread: Option<JoinHandle<()>>,
        transcription_override: Option<TranscriptionHandle>,
        credential_mode: CredentialBackendMode,
    ) -> Result<Self, AppError> {
        std::fs::create_dir_all(&config.app_data_dir)?;

        // 1. Load settings.
        let db_path = config.app_data_dir.join(DEFAULT_DB_FILENAME);
        let db = Db::open(&db_path)?;
        let settings = db.settings().get()?;

        // 2. Initialize profile and browser core.
        let profile_root = resolve_profile_root(&config.app_data_dir, &settings);
        let profile_manager = ProfileManager::new(db, profile_root)?;
        let profile = profile_manager.ensure_default_profile(&config.default_profile_name)?;
        let active_profile = profile_manager.open_profile(profile.id)?;

        // 2b. Initialize local transcription worker (or use caller-supplied handle).
        let whisper_model_path = resolve_model_path(&config.app_data_dir);
        let transcription = match transcription_override {
            Some(handle) => handle,
            None => {
                let worker_config = WorkerConfig {
                    model_path: whisper_model_path.clone(),
                    db_path: Some(db_path.clone()),
                    ..WorkerConfig::default()
                };
                TranscriptionWorker::spawn(
                    default_audio_capture(),
                    Box::new(TinyAsrTranscriber::new(whisper_model_path.clone())),
                    worker_config,
                )?
            }
        };

        // 2c. Initialize credential vault service (portable vault.brwsr in desktop mode,
        // or in-memory store in headless tests).
        let credentials = Arc::new(match credential_mode {
            CredentialBackendMode::Memory => {
                CredentialService::new(Db::open(&db_path)?, Arc::new(MemoryStore::default()))
            }
            CredentialBackendMode::Portable => {
                CredentialService::open_portable(config.app_data_dir.join(DEFAULT_VAULT_FILENAME))?
            }
        });

        // 3-6. Bind MCP listener on 127.0.0.1, publish manifest, report status.
        let (mcp_server, mcp_status) = if settings.mcp_enabled {
            let mut server = bind_mcp_server(
                &settings,
                &browser,
                Some(&transcription),
                Some(Arc::clone(&credentials)),
            )
            .await?;
            let status = publish_mcp_manifest(&config.app_data_dir, &mut server)?;
            (Some(server), status)
        } else {
            (None, McpStatus::Stopped)
        };
        sync_mcp_metadata(&profile_manager, &settings, None)?;

        info!(mcp_enabled = settings.mcp_enabled, "app runtime ready");

        Ok(Self {
            config,
            settings,
            profile_manager,
            active_profile: Some(active_profile),
            browser: Some(browser),
            engine_thread,
            whisper_model_path,
            transcription: Some(transcription),
            credentials,
            mcp_server,
            mcp_status,
        })
    }

    /// Returns the current [`McpStatus`].
    #[must_use]
    pub fn mcp_status(&self) -> &McpStatus {
        &self.mcp_status
    }

    /// Returns the active [`Settings`].
    #[must_use]
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Returns a reference to the [`BrowserHandle`], if still running.
    #[must_use]
    pub fn browser(&self) -> Option<&BrowserHandle> {
        self.browser.as_ref()
    }

    /// Returns a reference to the [`TranscriptionHandle`], if still running.
    #[must_use]
    pub fn transcription(&self) -> Option<&TranscriptionHandle> {
        self.transcription.as_ref()
    }

    /// Returns a handle to the [`CredentialService`].
    #[must_use]
    pub fn credentials(&self) -> Arc<CredentialService> {
        Arc::clone(&self.credentials)
    }

    /// Returns the path to the application SQLite database (`brwsr.db`).
    #[must_use]
    pub fn db_path(&self) -> PathBuf {
        self.config.app_data_dir.join(DEFAULT_DB_FILENAME)
    }

    /// Returns the resolved filesystem path for the pinned Whisper model.
    #[must_use]
    pub fn whisper_model_path(&self) -> &Path {
        &self.whisper_model_path
    }

    /// Returns `true` when the pinned TinyASR model and Silero VAD files are present and non-empty.
    #[must_use]
    pub fn is_whisper_model_ready(&self) -> bool {
        are_models_ready(&self.whisper_model_path)
    }

    /// Returns the initial [`WhisperModelStatus`] based on local model presence.
    #[must_use]
    pub fn initial_whisper_status(&self) -> WhisperModelStatus {
        if self.is_whisper_model_ready() {
            WhisperModelStatus::Ready
        } else {
            WhisperModelStatus::Missing
        }
    }

    /// Returns a reference to the currently locked [`ActiveProfile`], if still open.
    #[must_use]
    pub fn active_profile(&self) -> Option<&ActiveProfile> {
        self.active_profile.as_ref()
    }

    /// Returns the path to the bearer token file in `app_data_dir`.
    #[must_use]
    pub fn token_file_path(&self) -> PathBuf {
        TokenStore::in_app_data_dir(&self.config.app_data_dir)
            .path()
            .to_path_buf()
    }

    /// Updates application settings, persisting them and reconciling MCP/profile state.
    ///
    /// If binding a newly requested MCP port fails, previous settings, SQLite state,
    /// and any currently running MCP server remain intact.
    pub async fn update_settings(&mut self, new_settings: Settings) -> Result<(), AppError> {
        let mcp_changed = self.settings.mcp_enabled != new_settings.mcp_enabled
            || self.settings.mcp_port != new_settings.mcp_port;
        let profile_root_changed = self.settings.profile_root != new_settings.profile_root;

        if mcp_changed && new_settings.mcp_enabled {
            let browser = self
                .browser
                .as_ref()
                .ok_or_else(|| BrowserError::EngineError {
                    detail: "browser core is not running".to_owned(),
                })?;
            let mut new_server = bind_mcp_server(
                &new_settings,
                browser,
                self.transcription.as_ref(),
                Some(Arc::clone(&self.credentials)),
            )
            .await?;
            self.profile_manager.db().settings().save(&new_settings)?;
            self.stop_mcp_server().await;
            let status = publish_mcp_manifest(&self.config.app_data_dir, &mut new_server)?;
            sync_mcp_metadata(&self.profile_manager, &new_settings, None)?;
            self.mcp_server = Some(new_server);
            self.mcp_status = status;
        } else {
            self.profile_manager.db().settings().save(&new_settings)?;
            if mcp_changed {
                self.stop_mcp_server().await;
                sync_mcp_metadata(&self.profile_manager, &new_settings, None)?;
                self.mcp_status = McpStatus::Stopped;
            }
        }

        self.settings = new_settings;
        if profile_root_changed {
            // Active profile stays locked for this session; profile_root changes take effect on next launch.
            info!("updated profile_root setting for future launches");
        }

        Ok(())
    }

    /// Rotates the local MCP bearer token, immediately invalidating the previous token.
    pub fn reset_auth(&mut self) -> Result<(), AppError> {
        let store = TokenStore::in_app_data_dir(&self.config.app_data_dir);
        let new_token = store.rotate()?;
        if let Some(server) = &self.mcp_server {
            server.rotate_token(new_token)?;
        }
        sync_mcp_metadata(&self.profile_manager, &self.settings, Some(store.path()))?;
        info!("rotated local MCP bearer token");
        Ok(())
    }

    async fn stop_mcp_server(&mut self) {
        if let Some(server) = self.mcp_server.take() {
            server
                .shutdown_with_timeout(self.config.shutdown_timeout)
                .await;
        }
    }

    /// Gracefully shuts down the MCP server (with bounded in-flight cancellation),
    /// closes open tabs, removes the connection manifest, and closes SQLite/profile locks.
    pub async fn shutdown(mut self) -> Result<(), AppError> {
        // 1 & 4. Stop accepting new MCP requests, cancel/await in-flight calls within bounded timeout,
        // and remove the connection manifest.
        self.stop_mcp_server().await;
        self.mcp_status = McpStatus::Stopped;
        self.credentials.lock();

        // 1b. Stop any active transcription session before closing tabs/profiles.
        if let Some(transcription) = self.transcription.take() {
            if tokio::time::timeout(self.config.shutdown_timeout, transcription.stop(None))
                .await
                .is_err()
            {
                warn!("timed out stopping active transcription session during shutdown");
            }
            drop(transcription);
        }

        // 2. Close tabs and flush supported profile state.
        if let Some(browser) = self.browser.take() {
            let session_restore = self.settings.session_restore;
            let close_result = tokio::time::timeout(self.config.shutdown_timeout, async {
                let active_tab = if session_restore {
                    browser.active_tab().await
                } else {
                    None
                };
                if let Ok(tabs) = browser.list_tabs().await {
                    for tab in tabs {
                        let _ = browser.close_tab(tab.tab_id).await;
                    }
                }
                active_tab
            })
            .await;

            match close_result {
                Ok(active_tab) => {
                    if let Some(profile) = &self.active_profile {
                        let _ = self
                            .profile_manager
                            .set_last_active_tab(profile.id(), active_tab);
                    }
                }
                Err(_) => {
                    warn!("timed out closing tabs during shutdown");
                }
            }
            drop(browser);
        }

        if let Some(handle) = self.engine_thread.take() {
            let _ = handle.join();
        }

        // 5. Release profile lock and close SQLite.
        drop(self.active_profile.take());
        drop(self.profile_manager);

        Ok(())
    }
}

async fn bind_mcp_server(
    settings: &Settings,
    browser: &BrowserHandle,
    transcription: Option<&TranscriptionHandle>,
    credentials: Option<Arc<CredentialService>>,
) -> Result<McpServerHandle, AppError> {
    let mut mcp_config = McpServerConfig::without_auth();
    mcp_config.port = settings.mcp_port.unwrap_or(0);
    mcp_config.credentials = credentials;

    Ok(McpServerHandle::bind_with_services(
        mcp_config,
        Some(browser.clone()),
        transcription.cloned(),
    )
    .await?)
}

fn publish_mcp_manifest(
    app_data_dir: &Path,
    server: &mut McpServerHandle,
) -> Result<McpStatus, AppError> {
    let endpoint = server.endpoint_url();
    let manifest = ConnectionManifest::without_token(endpoint.clone());
    let manifest_handle = ManifestHandle::publish(app_data_dir, &manifest)?;
    server.attach_manifest(manifest_handle);
    Ok(McpStatus::Ready { endpoint })
}

fn sync_mcp_metadata(
    profile_manager: &ProfileManager,
    settings: &Settings,
    token_file: Option<&Path>,
) -> Result<(), PersistenceError> {
    let port_policy = match settings.mcp_port {
        Some(port) => PortPolicy::Fixed(port),
        None => PortPolicy::Ephemeral,
    };
    let mut existing = profile_manager.db().mcp_endpoint().get()?;
    existing.enabled = settings.mcp_enabled;
    existing.port_policy = port_policy;
    if let Some(path) = token_file {
        existing.token_file = Some(path.to_path_buf());
    }
    profile_manager.db().mcp_endpoint().save(&existing)
}

fn resolve_profile_root(app_data_dir: &Path, settings: &Settings) -> PathBuf {
    settings
        .profile_root
        .clone()
        .unwrap_or_else(|| app_data_dir.join("profiles"))
}

fn default_os_app_data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("Brwsr");
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("Brwsr");
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            return PathBuf::from(xdg).join("brwsr");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("brwsr");
        }
    }
    PathBuf::from(".brwsr")
}

const PROGRESS_THROTTLE_INTERVAL: Duration = Duration::from_millis(200);

/// Single-flight coordinator for downloading the pinned TinyASR + Silero VAD models off the UI thread.
pub struct WhisperDownloadCoordinator {
    model_path: PathBuf,
    custom_source: Option<(String, String)>,
    in_flight: Option<tokio::task::JoinHandle<()>>,
}

impl WhisperDownloadCoordinator {
    /// Creates a coordinator targeting the pinned TinyASR and Silero VAD archives.
    #[must_use]
    pub fn new(model_path: impl Into<PathBuf>) -> Self {
        Self {
            model_path: model_path.into(),
            custom_source: None,
            in_flight: None,
        }
    }

    /// Creates a coordinator with an explicit download URL and expected SHA-256 hex digest.
    #[must_use]
    pub fn with_source(
        model_path: impl Into<PathBuf>,
        url: impl Into<String>,
        expected_sha256: impl Into<String>,
    ) -> Self {
        Self {
            model_path: model_path.into(),
            custom_source: Some((url.into(), expected_sha256.into())),
            in_flight: None,
        }
    }

    /// Returns `true` if a download task is currently running.
    #[must_use]
    pub fn is_downloading(&self) -> bool {
        self.in_flight
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
    }

    /// Starts a single-flight download if none is currently running.
    ///
    /// Returns `true` if a new background download task was spawned, or `false`
    /// if a download is already in flight or the model is already ready on disk.
    pub fn start(&mut self, status_tx: mpsc::Sender<WhisperModelStatus>) -> bool {
        if self.is_downloading() {
            return false;
        }
        let already_ready = if self.custom_source.is_some() {
            is_model_ready(&self.model_path)
        } else {
            are_models_ready(&self.model_path)
        };
        if already_ready {
            let _ = status_tx.try_send(WhisperModelStatus::Ready);
            return false;
        }

        let model_path = self.model_path.clone();
        let custom_source = self.custom_source.clone();

        let handle = tokio::spawn(async move {
            let _ = status_tx
                .send(WhisperModelStatus::Downloading {
                    downloaded_bytes: 0,
                    total_bytes: None,
                })
                .await;

            let mut throttle = ProgressThrottle::new(PROGRESS_THROTTLE_INTERVAL);
            let on_progress = |progress: DownloadProgress| {
                if throttle.should_emit(progress) {
                    let _ = status_tx.try_send(WhisperModelStatus::Downloading {
                        downloaded_bytes: progress.downloaded_bytes,
                        total_bytes: progress.total_bytes,
                    });
                }
            };
            let result = match custom_source {
                Some((url, expected_sha256)) => {
                    download_model_from_url(&url, &expected_sha256, &model_path, on_progress).await
                }
                None => {
                    let vad_path = resolve_vad_path_for_model(&model_path);
                    download_tinyasr_models(&model_path, &vad_path, on_progress).await
                }
            };

            let terminal = match result {
                Ok(()) => WhisperModelStatus::Ready,
                Err(err) => WhisperModelStatus::Error {
                    message: err.to_string(),
                },
            };
            let _ = status_tx.send(terminal).await;
        });

        self.in_flight = Some(handle);
        true
    }

    /// Aborts any in-flight download task and waits for its temporary-file cleanup to finish.
    pub async fn abort(&mut self) {
        if let Some(handle) = self.in_flight.take() {
            handle.abort();
            let _ = handle.await;
        }
    }
}

impl Drop for WhisperDownloadCoordinator {
    fn drop(&mut self) {
        if let Some(handle) = self.in_flight.take() {
            handle.abort();
        }
    }
}

struct ProgressThrottle {
    interval: Duration,
    last_emit: Option<Instant>,
    last_percent: Option<u64>,
}

impl ProgressThrottle {
    fn new(interval: Duration) -> Self {
        Self {
            interval,
            last_emit: None,
            last_percent: None,
        }
    }

    fn should_emit(&mut self, progress: DownloadProgress) -> bool {
        let percent = progress
            .total_bytes
            .filter(|&total| total > 0)
            .map(|total| progress.downloaded_bytes.saturating_mul(100) / total);

        let time_elapsed = self
            .last_emit
            .is_none_or(|prev| prev.elapsed() >= self.interval);
        let percent_advanced =
            percent.is_some_and(|pct| self.last_percent.is_none_or(|prev| pct > prev));

        if time_elapsed || percent_advanced {
            self.last_emit = Some(Instant::now());
            self.last_percent = percent;
            true
        } else {
            false
        }
    }
}
