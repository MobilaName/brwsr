//! Browser state, tabs, profiles, commands, and events.
//!
//! The command spine of the app: MCP handlers and the UI dispatch typed core
//! commands here, which are forwarded to the engine adapter over bounded
//! command/reply channels. Core never touches native WebView APIs directly.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod dispatch;
pub mod event_bus;
pub mod profile_manager;
pub mod tab_manager;

pub use dispatch::{
    BrowserHandle, EngineActor, EngineCommand, EngineEnvelope, EngineReply,
    DEFAULT_COMMAND_TIMEOUT, DEFAULT_ENGINE_CHANNEL_CAPACITY,
};
pub use event_bus::{BrowserEvent, EventBus, DEFAULT_EVENT_BUS_CAPACITY};
pub use profile_manager::{ActiveProfile, ProfileError, ProfileManager};
pub use tab_manager::TabManager;

/// Appends `"loading"` to `warnings` when a tab is still loading (e.g. slow subresources
/// after `DOMContentLoaded`), avoiding duplicate entries.
pub(crate) fn append_loading_warning(still_loading: bool, warnings: &mut Vec<String>) {
    if still_loading && !warnings.iter().any(|w| w == "loading") {
        warnings.push("loading".to_owned());
    }
}
