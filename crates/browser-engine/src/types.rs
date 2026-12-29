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
/// Maximum number of recent downloads retained in memory.
pub const MAX_TRACKED_DOWNLOADS: usize = 100;
/// Default bounded timeout in milliseconds for `page_downloads` `wait`.
pub const DEFAULT_DOWNLOAD_WAIT_TIMEOUT_MS: u64 = 10_000;
/// Maximum bounded timeout in milliseconds for `page_downloads` `wait`.
pub const MAX_DOWNLOAD_WAIT_TIMEOUT_MS: u64 = 30_000;

/// Validates `timeout_ms` for `page_downloads` `wait` (`1..=MAX_DOWNLOAD_WAIT_TIMEOUT_MS`).
pub fn validate_download_wait_timeout(timeout_ms: u64) -> Result<(), BrowserError> {
    if timeout_ms == 0 {
        return Err(BrowserError::InvalidArgument {
            message: "timeout_ms must be at least 1".to_owned(),
        });
    }
    if timeout_ms > MAX_DOWNLOAD_WAIT_TIMEOUT_MS {
        return Err(BrowserError::ResourceLimit {
            limit: format!(
                "timeout_ms must be at most {MAX_DOWNLOAD_WAIT_TIMEOUT_MS}, got {timeout_ms}"
            ),
        });
    }
    Ok(())
}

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
    /// Whether `DOMContentLoaded` (`dom_ready`) has fired for the current document.
    pub dom_ready: bool,
    /// Whether this tab is the currently focused/active tab.
    pub active: bool,
    /// Current monotonic document revision.
    pub revision: DocumentRevision,
    /// Monotonic counter incremented only on navigation or document replacement
    /// (unchanged across non-navigation DOM-mutation revision bumps).
    pub navigation_epoch: u64,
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

/// Target element to annotate on a Set-of-Mark screenshot.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ScreenshotAnnotationTarget {
    /// Opaque `ElementId` string (e.g. `"el_..."`) to render on the badge.
    pub element_id: String,
    /// Bridge-local identifier used to query the element's bounding rect.
    pub bridge_id: String,
    /// Accessibility role (e.g. `"button"`), carried through to metadata.
    pub role: String,
    /// Accessible name, if any, carried through to metadata.
    pub name: Option<String>,
}

/// Metadata for one annotated element rendered on a Set-of-Mark screenshot.
#[derive(Clone, PartialEq, Debug)]
pub struct ScreenshotAnnotation {
    /// Opaque `ElementId` string matching the badge label and `page_snapshot`.
    pub element_id: String,
    /// Accessibility role.
    pub role: String,
    /// Accessible name, if present.
    pub name: Option<String>,
    /// Element left edge in CSS viewport pixels.
    pub x: f64,
    /// Element top edge in CSS viewport pixels.
    pub y: f64,
    /// Element width in CSS viewport pixels.
    pub width: f64,
    /// Element height in CSS viewport pixels.
    pub height: f64,
    /// Badge left edge in physical image pixels.
    pub badge_x: u32,
    /// Badge top edge in physical image pixels.
    pub badge_y: u32,
    /// Badge width in physical image pixels.
    pub badge_width: u32,
    /// Badge height in physical image pixels.
    pub badge_height: u32,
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
    /// Render Set-of-Mark `element_id` badges over visible interactive elements.
    pub annotate: bool,
    /// Resolved targets to annotate when `annotate` is `true`.
    pub annotate_targets: Vec<ScreenshotAnnotationTarget>,
}

impl ScreenshotOptions {
    /// Validates mutual exclusion and required revision invariants.
    pub fn validate(&self) -> Result<(), BrowserError> {
        if self.element_id.is_some() && self.full_page {
            return Err(BrowserError::InvalidArgument {
                message: "element_id and full_page are mutually exclusive".to_owned(),
            });
        }
        if self.annotate && self.element_id.is_some() {
            return Err(BrowserError::InvalidArgument {
                message: "annotate and element_id are mutually exclusive".to_owned(),
            });
        }
        if self.annotate && self.full_page {
            return Err(BrowserError::InvalidArgument {
                message: "annotate and full_page are mutually exclusive".to_owned(),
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
#[derive(Clone, PartialEq, Debug)]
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
    /// Document revision at which the screenshot was captured, when known.
    pub document_revision: Option<DocumentRevision>,
    /// Annotated element metadata when `annotate: true` was requested.
    pub annotations: Vec<ScreenshotAnnotation>,
}
