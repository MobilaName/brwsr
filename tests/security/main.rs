//! Security audit integration test suite covering SECURITY.md §8.
//!
//! Verifies:
//! 1. Unauthenticated MCP requests are rejected (`UNAUTHORIZED`).
//! 2. Invalid or missing `Origin` (and non-loopback `Host`) headers are rejected (`ORIGIN_REJECTED`) without wildcard CORS.
//! 3. MCP listener binds strictly to `127.0.0.1` (loopback-only; remote/non-loopback interfaces cannot connect).
//! 4. Page JavaScript cannot invoke native privileged commands (strict bridge schema + asset audit).
//! 5. Stale element IDs cannot target a replacement document (`STALE_ELEMENT`).
//! 6. Password values never appear in snapshots or logs.
//! 7. Secrets (tokens, passwords, auth headers, typed text) never appear in logs or crash/error reports.
//! 8. Malicious URL schemes are rejected by policy (`INVALID_ARGUMENT`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod bridge;
mod credentials_leak;
mod logs_and_masking;
mod stale_id;
mod support;
mod transport;
mod upload_policy;
mod url_policy;
