//! Async command dispatch from [`BrowserHandle`] to an owning [`EngineActor`].
//!
//! Commands travel over a bounded `tokio::sync::mpsc` channel to the engine
//! actor (which owns the synchronous [`browser_engine::BrowserEngine`], e.g. on
//! a dedicated thread or UI event loop). Every `send_and_wait` call is bounded
//! by both channel capacity (overflow returns [`browser_domain::BrowserError::ResourceLimit`])
//! and an explicit timeout (elapsed wait returns [`browser_domain::BrowserError::Timeout`]).

mod actions;
mod actor;
mod downloads;
mod handle;
mod read;
mod snapshot;

pub use actor::{
    EngineActor, EngineCommand, EngineEnvelope, EngineReply, DEFAULT_COMMAND_TIMEOUT,
    DEFAULT_ENGINE_CHANNEL_CAPACITY,
};
pub use handle::BrowserHandle;
