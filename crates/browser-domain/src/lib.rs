//! Shared browser domain: IDs, data models, errors, capability types.
//!
//! This crate is the stable vocabulary every other crate speaks; it must stay
//! dependency-light and hold no engine, transport, or persistence logic.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod capability;
pub mod error;
pub mod ids;
pub mod random;
pub mod revision;

pub use capability::{Capability, EngineCapabilities};
pub use error::BrowserError;
pub use ids::{ElementId, ProfileId, TabId};
pub use random::{DeterministicRandom, OsRandom, RandomSource};
pub use revision::{DocumentRevision, ElementHandle};
