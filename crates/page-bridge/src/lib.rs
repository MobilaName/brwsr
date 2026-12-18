//! Injected JavaScript bridge protocol.
//!
//! Defines the versioned message schema exchanged between the page and the
//! Rust host and ships the injected JS asset. Bridge messages are untrusted
//! input: the bridge is not a security boundary, so Rust re-validates and
//! bounds everything it receives.
