//! Shared request and response types for [`BrowserEngine`](crate::BrowserEngine).

use browser_domain::{DocumentRevision, ScreenshotLimits, TabId};

/// Metadata describing the active browser engine backend.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct EngineInfo {
    /// Human-readable engine name (e.g. `"mock"`, `"webkit"`, `"webview2"`).
    pub name: String,
    /// Engine or runtime version string.
    pub version: String,
}

/// Snapshot of a tab's observable navigation and lifecycle state.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TabState {
    /// Opaque tab identifier.
    pub tab_id: TabId,
    /// Current URL loaded in the tab.
    pub url: String,
    /// Current document title.
    pub title: String,
    /// Whether a navigation is currently in progress.
    pub loading: bool,
    /// Whether this tab is the currently focused/active tab.
    pub active: bool,
    /// Current monotonic document revision.
    pub revision: DocumentRevision,
    /// Whether `go_back` can navigate to a previous history entry.
    pub can_go_back: bool,
    /// Whether `go_forward` can navigate to a forward history entry.
    pub can_go_forward: bool,
}

/// Result of a navigation, reload, back, or forward operation.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NavigationOutcome {
    /// Resulting URL after the operation.
    pub url: String,
    /// Resulting document title.
    pub title: String,
    /// Document revision after the operation.
    pub revision: DocumentRevision,
    /// Whether a navigation/document change actually occurred.
    pub navigated: bool,
}

/// Parameters for selecting an option in a `<select>` or listbox element.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SelectRequest {
    /// Bridge-local element identifier.
    pub element_id: String,
    /// Option value or label to select.
    pub value: String,
}

/// Supported image encodings for [`BrowserEngine::capture_screenshot`](crate::BrowserEngine::capture_screenshot).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ScreenshotFormat {
    /// Lossless PNG encoding.
    #[default]
    Png,
    /// Lossy JPEG encoding.
    Jpeg,
}

/// Options controlling screenshot capture and bounds.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct ScreenshotOptions {
    /// Desired image format.
    pub format: ScreenshotFormat,
    /// Size and dimension bounds to enforce.
    pub limits: ScreenshotLimits,
}

/// Encoded screenshot image returned by the engine.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ScreenshotData {
    /// Image encoding format.
    pub format: ScreenshotFormat,
    /// Encoded image bytes.
    pub bytes: Vec<u8>,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
}
