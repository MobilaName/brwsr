//! Engine abstraction and capability declarations.
//!
//! Defines the [`BrowserEngine`] trait that backend implementations (such as
//! `browser-engine-wry`) satisfy, plus the capability model and an in-memory
//! [`MockEngine`] implementation used for host testing without a WebView.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod contract;
pub mod engine;
pub mod mock;
pub mod types;

pub use engine::BrowserEngine;
pub use mock::MockEngine;
pub use types::{
    EngineInfo, NavigationOutcome, ScreenshotData, ScreenshotFormat, ScreenshotOptions,
    SelectRequest, TabState,
};
