//! Shared browser domain: IDs, data models, errors, capability types.
//!
//! This crate is the stable vocabulary every other crate speaks; it must stay
//! dependency-light and hold no engine, transport, or persistence logic.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod capability;
pub mod dialog;
pub mod download;
pub mod error;
pub mod ids;
pub mod limits;
pub mod random;
pub mod read_model;
pub mod revision;
pub mod snapshot_model;
pub mod upload;
pub mod url_policy;

pub use capability::{Capability, EngineCapabilities};
pub use dialog::{
    DialogAction, DialogInfo, DialogKind, DialogPolicy, DialogResponse,
    MAX_DIALOG_DEFAULT_VALUE_LEN, MAX_DIALOG_MESSAGE_LEN,
};
pub use download::{
    sanitize_filename, DownloadInfo, DownloadPolicy, DownloadState, DEFAULT_DOWNLOAD_FILENAME,
    MAX_DOWNLOAD_FILENAME_LEN,
};
pub use error::BrowserError;
pub use ids::{DownloadId, ElementId, EntryId, ProfileId, TabId};
pub use limits::{RequestLimits, ScreenshotLimits, SnapshotLimits};
pub use random::{DeterministicRandom, OsRandom, RandomSource};
pub use read_model::PageRead;
pub use revision::{DocumentRevision, ElementHandle};
pub use snapshot_model::{Snapshot, SnapshotDiff, SnapshotElement, SnapshotOutcome};
pub use upload::{
    infer_mime_type, validate_upload_paths, UploadApprover, UploadPolicy, MAX_UPLOAD_FILES,
    MAX_UPLOAD_FILE_BYTES, MAX_UPLOAD_TOTAL_BYTES,
};
pub use url_policy::UrlPolicy;
