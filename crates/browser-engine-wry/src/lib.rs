//! Wry and native platform integration.
//!
//! Implements the `BrowserEngine` trait over wry/tao: WebView objects are
//! owned by the UI/event-loop thread and driven exclusively through
//! command/reply channels — never touched from Tokio worker threads.
//! macOS is the verified platform; other platforms are cfg-gated and
//! unverified.
//!
//! Placeholder skeleton: wry/tao dependencies are introduced by later tasks
//! (T16/T17), so this crate carries only its boundary documentation for now.
