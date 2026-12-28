//! Shared request and response types for [`BrowserEngine`](crate::BrowserEngine).

use browser_domain::{BrowserError, DialogInfo, DocumentRevision, ScreenshotLimits, TabId};

/// Minimum allowed browser window width in logical pixels.
pub const MIN_WINDOW_WIDTH: u32 = 320;
/// Minimum allowed browser window height in logical pixels.
pub const MIN_WINDOW_HEIGHT: u32 = 480;
/// Maximum allowed browser window width in logical pixels.
pub const MAX_WINDOW_WIDTH: u32 = 7680;
/// Maximum allowed browser window height in logical pixels.
pub const MAX_WINDOW_HEIGHT: u32 = 4320;

/// Logical dimensions of the browser host window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WindowSize {
    /// Window width in logical pixels.
    pub width: u32,
    /// Window height in logical pixels.
    pub height: u32,
}

/// Validates requested logical window dimensions against the minimum and maximum bounds.
pub fn validate_window_size(width: u32, height: u32) -> Result<WindowSize, BrowserError> {
    if !(MIN_WINDOW_WIDTH..=MAX_WINDOW_WIDTH).contains(&width)
        || !(MIN_WINDOW_HEIGHT..=MAX_WINDOW_HEIGHT).contains(&height)
    {
        return Err(BrowserError::InvalidArgument {
            message: format!(
                "window size {width}x{height} out of bounds: width must be {MIN_WINDOW_WIDTH}..={MAX_WINDOW_WIDTH} and height must be {MIN_WINDOW_HEIGHT}..={MAX_WINDOW_HEIGHT}"
            ),
        });
    }
    Ok(WindowSize { width, height })
}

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
    /// Pending native JavaScript dialog blocking this tab, if any.
    pub pending_dialog: Option<DialogInfo>,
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
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ScreenshotOptions {
    /// Desired image format.
    pub format: ScreenshotFormat,
    /// Size and dimension bounds to enforce.
    pub limits: ScreenshotLimits,
    /// Optional bridge-local element identifier to crop the screenshot to.
    pub element_id: Option<String>,
    /// Expected document revision when `element_id` is set.
    pub expected_revision: Option<DocumentRevision>,
    /// Capture the full scrollable page instead of only the current viewport.
    pub full_page: bool,
}

impl ScreenshotOptions {
    /// Validates mutual exclusion and required revision invariants.
    pub fn validate(&self) -> Result<(), BrowserError> {
        if self.element_id.is_some() && self.full_page {
            return Err(BrowserError::InvalidArgument {
                message: "element_id and full_page are mutually exclusive".to_owned(),
            });
        }
        if let Some(element_id) = &self.element_id {
            if element_id.trim().is_empty() {
                return Err(BrowserError::InvalidArgument {
                    message: "element_id must not be empty".to_owned(),
                });
            }
            if self.expected_revision.is_none() {
                return Err(BrowserError::InvalidArgument {
                    message: "expected_revision is required when element_id is provided".to_owned(),
                });
            }
        }
        Ok(())
    }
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
    /// Whether the screenshot was truncated to stay within [`ScreenshotLimits`].
    pub truncated: bool,
    /// Non-fatal warnings (e.g. full-page height clamped to `max_dimension`).
    pub warnings: Vec<String>,
}
