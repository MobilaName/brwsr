//! Browser state, tabs, profiles, commands, and events.
//!
//! The command spine of the app: MCP handlers and the UI dispatch typed core
//! commands here, which are forwarded to the engine adapter over bounded
//! command/reply channels. Core never touches native WebView APIs directly.
