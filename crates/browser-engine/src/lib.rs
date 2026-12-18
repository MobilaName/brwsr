//! Engine abstraction and capability declarations.
//!
//! Defines the `BrowserEngine` trait that backend implementations (such as
//! `browser-engine-wry`) satisfy, plus the capability model and an in-memory
//! mock implementation used for host testing without a WebView.
