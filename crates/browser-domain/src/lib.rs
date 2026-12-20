//! Shared browser domain: IDs, data models, errors, capability types.
//!
//! This crate is the stable vocabulary every other crate speaks; it must stay
//! dependency-light and hold no engine, transport, or persistence logic.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod capability;
pub mod error;
pub mod ids;
pub mod limits;
pub mod random;
pub mod revision;
pub mod snapshot_model;
pub mod url_policy;

pub use capability::{Capability, EngineCapabilities};
pub use error::BrowserError;
pub use ids::{ElementId, EntryId, ProfileId, TabId};
pub use limits::{RequestLimits, ScreenshotLimits, SnapshotLimits};
pub use random::{DeterministicRandom, OsRandom, RandomSource};
pub use revision::{DocumentRevision, ElementHandle};
pub use snapshot_model::{Snapshot, SnapshotElement};
pub use url_policy::UrlPolicy;
