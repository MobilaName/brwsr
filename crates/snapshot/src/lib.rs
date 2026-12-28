//! Accessibility-oriented snapshot extraction and element registry.
//!
//! Consumes bridge output, applies snapshot limits (bounded, with truncation
//! metadata), masks sensitive values, and assigns opaque element IDs scoped to
//! a tab and document revision, invalidating them on revision change.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod builder;
pub mod diff;
mod masking;
pub mod registry;

pub use builder::{SnapshotBuilder, DEFAULT_MAX_TOTAL_BYTES};
pub use diff::{diff_snapshots, SnapshotCache, DEFAULT_SNAPSHOT_CACHE_CAPACITY};
pub use registry::ElementRegistry;
