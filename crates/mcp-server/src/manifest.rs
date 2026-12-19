//! Connection manifest and bearer-token lifecycle management.
//!
//! Stores the local MCP bearer token in a `0600`-permissioned file inside the
//! application-data directory (ADR-010) and publishes a connection manifest JSON
//! file that references the token file path without ever embedding the token.

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Default filename for the bearer token file inside the app-data directory.
pub const DEFAULT_TOKEN_FILENAME: &str = "mcp-token";
/// Default filename for the connection manifest inside the app-data directory.
pub const DEFAULT_MANIFEST_FILENAME: &str = "mcp-manifest.json";
/// Current schema version of [`ConnectionManifest`].
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
/// Application name written to [`ConnectionManifest`].
pub const MANIFEST_APP_NAME: &str = "Agent Browser";
/// MCP transport identifier written to [`ConnectionManifest`].
pub const MANIFEST_TRANSPORT: &str = "streamable-http";

/// Errors returned by token storage and connection manifest operations.
#[derive(Debug, Error)]
pub enum ManifestError {
    /// OS CSPRNG failed to produce random bytes.
    #[error("failed to generate random token: {0}")]
    Random(String),
    /// Filesystem I/O failed.
    #[error("manifest/token I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// JSON serialization failed.
    #[error("manifest serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    /// Persisted token file was empty or invalid.
    #[error("stored token file is empty")]
    EmptyTokenFile,
}

/// Generates a 256-bit bearer token using the OS CSPRNG, encoded as 64
/// lowercase hexadecimal characters.
pub fn generate_bearer_token() -> Result<String, ManifestError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|err| ManifestError::Random(err.to_string()))?;

    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

/// Manages persistent storage and rotation of the local MCP bearer token.
#[derive(Debug, Clone)]
pub struct TokenStore {
    path: PathBuf,
}

impl TokenStore {
    /// Creates a [`TokenStore`] backed by `path`.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Creates a [`TokenStore`] at `<app_data_dir>/mcp-token`.
    #[must_use]
    pub fn in_app_data_dir(app_data_dir: &Path) -> Self {
        Self::new(app_data_dir.join(DEFAULT_TOKEN_FILENAME))
    }

    /// Returns the filesystem path of the token file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Loads an existing non-empty token from disk, or generates and persists a
    /// new CSPRNG token with `0600` permissions if the file does not exist.
    pub fn load_or_create(&self) -> Result<String, ManifestError> {
        if self.path.exists() {
            let contents = fs::read_to_string(&self.path)?;
            let trimmed = contents.trim();
            if trimmed.is_empty() {
                return Err(ManifestError::EmptyTokenFile);
            }
            enforce_private_permissions(&self.path)?;
            return Ok(trimmed.to_owned());
        }
        self.rotate()
    }

    /// Generates a fresh CSPRNG token, writes it to the token file with `0600`
    /// permissions, and returns the new token.
    pub fn rotate(&self) -> Result<String, ManifestError> {
        let token = generate_bearer_token()?;
        write_file_atomic(&self.path, token.as_bytes(), Some(0o600))?;
        Ok(token)
    }
}

fn temp_sibling_path(path: &Path) -> Result<PathBuf, ManifestError> {
    let mut suffix_bytes = [0u8; 8];
    getrandom::fill(&mut suffix_bytes).map_err(|err| ManifestError::Random(err.to_string()))?;
    let mut suffix = String::with_capacity(suffix_bytes.len() * 2);
    for byte in suffix_bytes {
        let _ = write!(suffix, "{byte:02x}");
    }
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp_name = format!(".{file_name}.tmp-{suffix}");
    Ok(match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    })
}

fn write_file_atomic(
    path: &Path,
    contents: &[u8],
    unix_mode: Option<u32>,
) -> Result<(), ManifestError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let tmp_path = temp_sibling_path(path)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if let Some(mode) = unix_mode {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode);
    }

    let result = (|| -> Result<(), ManifestError> {
        let mut file = options.open(&tmp_path)?;
        file.write_all(contents)?;
        file.sync_all()?;
        if let Some(mode) = unix_mode {
            enforce_mode(&tmp_path, mode)?;
        }
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

fn enforce_private_permissions(path: &Path) -> Result<(), ManifestError> {
    enforce_mode(path, 0o600)
}

fn enforce_mode(path: &Path, mode: u32) -> Result<(), ManifestError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
    Ok(())
}

/// Public connection discovery manifest written to the OS application-data
/// directory (MCP_SPEC §2). Never contains the bearer token itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionManifest {
    pub schema_version: u32,
    pub app: String,
    pub endpoint: String,
    pub transport: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_file: Option<String>,
}

impl ConnectionManifest {
    /// Constructs a v1 connection manifest for `endpoint` referencing `token_file`.
    #[must_use]
    pub fn new(endpoint: impl Into<String>, token_file: impl Into<String>) -> Self {
        Self {
            schema_version: MANIFEST_SCHEMA_VERSION,
            app: MANIFEST_APP_NAME.to_owned(),
            endpoint: endpoint.into(),
            transport: MANIFEST_TRANSPORT.to_owned(),
            token_file: Some(token_file.into()),
        }
    }

    /// Constructs a v1 connection manifest for `endpoint` without a bearer token file.
    #[must_use]
    pub fn without_token(endpoint: impl Into<String>) -> Self {
        Self {
            schema_version: MANIFEST_SCHEMA_VERSION,
            app: MANIFEST_APP_NAME.to_owned(),
            endpoint: endpoint.into(),
            transport: MANIFEST_TRANSPORT.to_owned(),
            token_file: None,
        }
    }
}

/// Handle to a published connection manifest file on disk.
///
/// Removes the manifest file when [`ManifestHandle::remove`] is called or when
/// the handle is dropped, preventing stale manifests after shutdown.
#[derive(Debug)]
pub struct ManifestHandle {
    path: PathBuf,
    removed: bool,
}

impl ManifestHandle {
    /// Serializes `manifest` as pretty JSON to `<app_data_dir>/mcp-manifest.json`.
    pub fn publish(
        app_data_dir: &Path,
        manifest: &ConnectionManifest,
    ) -> Result<Self, ManifestError> {
        let path = app_data_dir.join(DEFAULT_MANIFEST_FILENAME);
        let json = serde_json::to_string_pretty(manifest)?;
        write_file_atomic(&path, format!("{json}\n").as_bytes(), None)?;
        Ok(Self {
            path,
            removed: false,
        })
    }

    /// Returns the filesystem path of the published manifest file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Removes the manifest file from disk. Succeeds if the file is already absent.
    pub fn remove(mut self) -> Result<(), ManifestError> {
        self.remove_inner()
    }

    fn remove_inner(&mut self) -> Result<(), ManifestError> {
        if self.removed {
            return Ok(());
        }
        self.removed = true;
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(ManifestError::Io(err)),
        }
    }
}

impl Drop for ManifestHandle {
    fn drop(&mut self) {
        let _ = self.remove_inner();
    }
}
