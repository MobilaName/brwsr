//! Desktop lifecycle and user interface.
//!
//! Top-level crate that boots the app in order (settings → profile/core →
//! loopback MCP endpoint → token → manifest → ready), drives `browser-core`
//! commands from the UI, and owns the desktop shell.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod lifecycle;
pub mod shell;
