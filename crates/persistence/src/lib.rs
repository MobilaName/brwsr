//! SQLite persistence: repositories and migrations.
//!
//! Owns the on-disk database schema and typed repositories; it never talks to
//! the engine, the bridge, or the MCP transport, and it stores metadata only —
//! never secrets such as MCP tokens.
