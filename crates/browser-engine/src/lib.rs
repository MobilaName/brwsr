//! Engine abstraction and capability declarations.
//!
//! Defines the [`BrowserEngine`] trait that backend implementations (such as
//! `browser-engine-wry`) satisfy, plus the capability model and an in-memory
//! [`MockEngine`] implementation used for host testing without a WebView.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod annotate;
pub mod contract;
pub mod engine;
pub mod image_ops;
pub mod mock;
pub mod types;
pub mod upload;

pub use engine::BrowserEngine;
pub use mock::MockEngine;
pub use page_bridge::SelectRequest;
pub use types::{
    validate_download_wait_timeout, validate_window_size, EngineInfo, NavigationOutcome,
    ScreenshotAnnotation, ScreenshotAnnotationTarget, ScreenshotData, ScreenshotFormat,
    ScreenshotOptions, TabState, WindowSize, DEFAULT_DOWNLOAD_WAIT_TIMEOUT_MS,
    MAX_DOWNLOAD_WAIT_TIMEOUT_MS, MAX_TRACKED_DOWNLOADS, MAX_WINDOW_HEIGHT, MAX_WINDOW_WIDTH,
    MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH,
};
pub use upload::prepare_upload_request;
