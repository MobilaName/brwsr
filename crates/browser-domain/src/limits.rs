//! Resource limits for snapshots, screenshots, and MCP requests.
//!
//! Every limit type has a validated [`new`] that rejects zero and
//! oversized values with a typed
//! [`BrowserError`](crate::error::BrowserError): non-positive or
//! non-sensical bounds map to `INVALID_ARGUMENT`, and values above the
//! maximum the wire contract supports map to `RESOURCE_LIMIT`. Defaults
//! follow MCP_SPEC.md §4 (500 elements, 200 text chars per element).

use std::time::Duration;

use crate::error::BrowserError;

/// Validates a limit: `0` (or `value == 0` for unsigned) maps to
/// `INVALID_ARGUMENT`, values above `ceiling` map to `RESOURCE_LIMIT`.
///
/// One helper, nine call sites — the single source of truth for limit
/// validation in this module.
fn check(limit: &str, value: u64, ceiling: u64) -> Result<(), BrowserError> {
    if value == 0 {
        Err(BrowserError::InvalidArgument {
            message: format!("{limit} must be at least 1, got {value}"),
        })
    } else if value > ceiling {
        Err(BrowserError::ResourceLimit {
            limit: format!("{limit} must be at most {ceiling}, got {value}"),
        })
    } else {
        Ok(())
    }
}

/// Bounds on a single snapshot and its serialized size.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SnapshotLimits {
    /// Maximum number of elements kept in `elements`.
    pub max_elements: usize,
    /// Maximum characters of text kept per element.
    pub max_text_chars: usize,
    /// Maximum total characters across all element texts.
    pub max_total_chars: usize,
}

impl SnapshotLimits {
    /// MCP_SPEC.md §4 default element cap for `page_snapshot`.
    pub const DEFAULT_MAX_ELEMENTS: usize = 500;
    /// Default per-element text cap.
    pub const DEFAULT_MAX_TEXT_CHARS: usize = 200;
    /// Default aggregate text cap.
    pub const DEFAULT_MAX_TOTAL_CHARS: usize = 100_000;
    /// Hard ceiling on `max_elements` (largest value a client may request).
    pub const MAX_ELEMENTS_CEILING: usize = 2_000;
    /// Hard ceiling on per-element text.
    pub const MAX_TEXT_CHARS_CEILING: usize = 10_000;
    /// Hard ceiling on aggregate text.
    pub const MAX_TOTAL_CHARS_CEILING: usize = 1_000_000;

    /// The defaults used by `page_snapshot` when the client passes none.
    pub const fn default_limits() -> Self {
        Self {
            max_elements: Self::DEFAULT_MAX_ELEMENTS,
            max_text_chars: Self::DEFAULT_MAX_TEXT_CHARS,
            max_total_chars: Self::DEFAULT_MAX_TOTAL_CHARS,
        }
    }

    /// Validates and builds limits; `0` → `INVALID_ARGUMENT`, values above
    /// the ceiling → `RESOURCE_LIMIT`.
    pub fn new(
        max_elements: usize,
        max_text_chars: usize,
        max_total_chars: usize,
    ) -> Result<Self, BrowserError> {
        check(
            "max_elements",
            max_elements as u64,
            Self::MAX_ELEMENTS_CEILING as u64,
        )?;
        check(
            "max_text_chars",
            max_text_chars as u64,
            Self::MAX_TEXT_CHARS_CEILING as u64,
        )?;
        check(
            "max_total_chars",
            max_total_chars as u64,
            Self::MAX_TOTAL_CHARS_CEILING as u64,
        )?;
        Ok(Self {
            max_elements,
            max_text_chars,
            max_total_chars,
        })
    }
}

impl Default for SnapshotLimits {
    fn default() -> Self {
        Self::default_limits()
    }
}

/// Bounds on a captured screenshot.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ScreenshotLimits {
    /// Maximum encoded image size in bytes.
    pub max_bytes: usize,
    /// Maximum width or height of the captured image, in pixels.
    pub max_dimension: u32,
    /// Maximum total pixel count (`width * height`) of the captured image.
    pub max_pixels: u64,
}

impl ScreenshotLimits {
    /// Default encoded-size cap: 8 MiB.
    pub const DEFAULT_MAX_BYTES: usize = 8 * 1024 * 1024;
    /// Default pixel cap per axis.
    pub const DEFAULT_MAX_DIMENSION: u32 = 8_192;
    /// Default total pixel cap: 32 megapixels (~128 MiB uncompressed RGBA).
    pub const DEFAULT_MAX_PIXELS: u64 = 32 * 1024 * 1024;
    /// Hard ceiling on `max_bytes`.
    pub const MAX_BYTES_CEILING: usize = 64 * 1024 * 1024;
    /// Hard ceiling on `max_dimension`.
    pub const MAX_DIMENSION_CEILING: u32 = 16_384;
    /// Hard ceiling on `max_pixels`: 128 megapixels.
    pub const MAX_PIXELS_CEILING: u64 = 128 * 1024 * 1024;

    /// The default screenshot bounds.
    pub const fn default_limits() -> Self {
        Self {
            max_bytes: Self::DEFAULT_MAX_BYTES,
            max_dimension: Self::DEFAULT_MAX_DIMENSION,
            max_pixels: Self::DEFAULT_MAX_PIXELS,
        }
    }

    /// Validates and builds screenshot bounds.
    pub fn new(max_bytes: usize, max_dimension: u32) -> Result<Self, BrowserError> {
        check(
            "max_bytes",
            max_bytes as u64,
            Self::MAX_BYTES_CEILING as u64,
        )?;
        check(
            "max_dimension",
            u64::from(max_dimension),
            u64::from(Self::MAX_DIMENSION_CEILING),
        )?;
        Ok(Self {
            max_bytes,
            max_dimension,
            max_pixels: Self::DEFAULT_MAX_PIXELS,
        })
    }

    /// Sets and validates the total pixel cap (`max_pixels`).
    pub fn with_max_pixels(mut self, max_pixels: u64) -> Result<Self, BrowserError> {
        check("max_pixels", max_pixels, Self::MAX_PIXELS_CEILING)?;
        self.max_pixels = max_pixels;
        Ok(self)
    }
}

impl Default for ScreenshotLimits {
    fn default() -> Self {
        Self::default_limits()
    }
}

/// Bounds on a single MCP request.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RequestLimits {
    /// Maximum request body size in bytes.
    pub max_body_bytes: usize,
    /// Per-request processing timeout.
    pub timeout: Duration,
}

impl RequestLimits {
    /// Default body cap: 1 MiB.
    pub const DEFAULT_MAX_BODY_BYTES: usize = 1024 * 1024;
    /// Default timeout.
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
    /// Hard ceiling on `max_body_bytes`.
    pub const MAX_BODY_BYTES_CEILING: usize = 16 * 1024 * 1024;
    /// Hard ceiling on the timeout.
    pub const MAX_TIMEOUT_CEILING: Duration = Duration::from_secs(600);

    /// The default request bounds.
    pub const fn default_limits() -> Self {
        Self {
            max_body_bytes: Self::DEFAULT_MAX_BODY_BYTES,
            timeout: Self::DEFAULT_TIMEOUT,
        }
    }

    /// Validates and builds request bounds.
    pub fn new(max_body_bytes: usize, timeout: Duration) -> Result<Self, BrowserError> {
        check(
            "max_body_bytes",
            max_body_bytes as u64,
            Self::MAX_BODY_BYTES_CEILING as u64,
        )?;
        check(
            "timeout_ms",
            timeout.as_millis() as u64,
            Self::MAX_TIMEOUT_CEILING.as_millis() as u64,
        )?;
        Ok(Self {
            max_body_bytes,
            timeout,
        })
    }
}

impl Default for RequestLimits {
    fn default() -> Self {
        Self::default_limits()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_defaults_match_the_spec_numbers() {
        let defaults = SnapshotLimits::default();
        assert_eq!(defaults.max_elements, 500);
        assert_eq!(defaults.max_text_chars, 200);
        assert_eq!(
            defaults.max_total_chars,
            SnapshotLimits::DEFAULT_MAX_TOTAL_CHARS
        );
        assert_eq!(defaults, SnapshotLimits::default_limits());
    }

    #[test]
    fn snapshot_new_accepts_valid_bounds() {
        let limits = SnapshotLimits::new(1, 1, 1).expect("valid bounds");
        assert_eq!(
            limits,
            SnapshotLimits {
                max_elements: 1,
                max_text_chars: 1,
                max_total_chars: 1
            }
        );
    }

    #[test]
    fn snapshot_new_accepts_the_ceilings() {
        let limits = SnapshotLimits::new(
            SnapshotLimits::MAX_ELEMENTS_CEILING,
            SnapshotLimits::MAX_TEXT_CHARS_CEILING,
            SnapshotLimits::MAX_TOTAL_CHARS_CEILING,
        )
        .expect("ceilings are valid");
        assert_eq!(limits.max_elements, 2_000);
    }

    #[test]
    fn snapshot_new_rejects_zero_and_oversized_bounds() {
        // (max_elements, max_text_chars, max_total_chars, offending field)
        let cases: [(usize, usize, usize, &str); 6] = [
            (0, 200, 100_000, "max_elements"),
            (500, 0, 100_000, "max_text_chars"),
            (500, 200, 0, "max_total_chars"),
            (
                SnapshotLimits::MAX_ELEMENTS_CEILING + 1,
                200,
                100_000,
                "max_elements",
            ),
            (
                500,
                SnapshotLimits::MAX_TEXT_CHARS_CEILING + 1,
                100_000,
                "max_text_chars",
            ),
            (
                500,
                200,
                SnapshotLimits::MAX_TOTAL_CHARS_CEILING + 1,
                "max_total_chars",
            ),
        ];
        for (elements, text, total, field) in cases {
            let err = SnapshotLimits::new(elements, text, total).expect_err("must be rejected");
            let is_zero = elements == 0 || text == 0 || total == 0;
            let expected_code = if is_zero {
                "INVALID_ARGUMENT"
            } else {
                "RESOURCE_LIMIT"
            };
            assert_eq!(
                err.error_code(),
                expected_code,
                "{field}: {err} (elements={elements}, text={text}, total={total})"
            );
            assert!(
                err.to_string().contains(field),
                "error must name the limit: {err}"
            );
        }
    }

    #[test]
    fn screenshot_defaults_and_validation() {
        let defaults = ScreenshotLimits::default();
        assert_eq!(defaults.max_bytes, 8 * 1024 * 1024);
        assert_eq!(defaults.max_dimension, 8_192);
        assert_eq!(defaults, ScreenshotLimits::default_limits());

        assert_eq!(
            ScreenshotLimits::new(1, 1).expect("valid bounds").max_bytes,
            1
        );

        // Table: (bytes, dimension, expected code) — zero invalid, above
        // ceiling a resource limit.
        for (bytes, dimension, code) in [
            (0usize, 8_192u32, "INVALID_ARGUMENT"),
            (
                ScreenshotLimits::MAX_BYTES_CEILING + 1,
                8_192,
                "RESOURCE_LIMIT",
            ),
        ] {
            let err = ScreenshotLimits::new(bytes, dimension).expect_err("must be rejected");
            assert_eq!(err.error_code(), code, "{err}");
        }
        for (bytes, dimension, code) in [
            (1024usize, 0u32, "INVALID_ARGUMENT"),
            (
                1024,
                ScreenshotLimits::MAX_DIMENSION_CEILING + 1,
                "RESOURCE_LIMIT",
            ),
        ] {
            let err = ScreenshotLimits::new(bytes, dimension).expect_err("must be rejected");
            assert_eq!(err.error_code(), code, "{err}");
        }
        // Ceiling itself is valid.
        ScreenshotLimits::new(
            ScreenshotLimits::MAX_BYTES_CEILING,
            ScreenshotLimits::MAX_DIMENSION_CEILING,
        )
        .expect("ceilings are valid");

        // Pixel cap defaults and validation.
        assert_eq!(defaults.max_pixels, ScreenshotLimits::DEFAULT_MAX_PIXELS);
        assert_eq!(
            defaults
                .with_max_pixels(1)
                .expect("valid max_pixels")
                .max_pixels,
            1
        );
        assert_eq!(
            defaults
                .with_max_pixels(ScreenshotLimits::MAX_PIXELS_CEILING)
                .expect("ceiling max_pixels")
                .max_pixels,
            ScreenshotLimits::MAX_PIXELS_CEILING
        );
        assert_eq!(
            defaults
                .with_max_pixels(0)
                .expect_err("zero max_pixels must fail")
                .error_code(),
            "INVALID_ARGUMENT"
        );
        assert_eq!(
            defaults
                .with_max_pixels(ScreenshotLimits::MAX_PIXELS_CEILING + 1)
                .expect_err("oversized max_pixels must fail")
                .error_code(),
            "RESOURCE_LIMIT"
        );
    }

    #[test]
    fn request_defaults_and_validation() {
        let defaults = RequestLimits::default();
        assert_eq!(defaults.max_body_bytes, 1024 * 1024);
        assert_eq!(defaults.timeout, Duration::from_secs(30));
        assert_eq!(defaults, RequestLimits::default_limits());

        assert_eq!(
            RequestLimits::new(1, Duration::from_millis(1))
                .expect("valid bounds")
                .max_body_bytes,
            1
        );

        let zero_body = RequestLimits::new(0, Duration::from_secs(1)).expect_err("must fail");
        assert_eq!(zero_body.error_code(), "INVALID_ARGUMENT");
        let zero_timeout = RequestLimits::new(1, Duration::ZERO).expect_err("must fail");
        assert_eq!(zero_timeout.error_code(), "INVALID_ARGUMENT");
        let huge_body = RequestLimits::new(
            RequestLimits::MAX_BODY_BYTES_CEILING + 1,
            Duration::from_secs(1),
        )
        .expect_err("must fail");
        assert_eq!(huge_body.error_code(), "RESOURCE_LIMIT");
        let huge_timeout = RequestLimits::new(
            1,
            RequestLimits::MAX_TIMEOUT_CEILING + Duration::from_millis(1),
        )
        .expect_err("must fail");
        assert_eq!(huge_timeout.error_code(), "RESOURCE_LIMIT");

        // Ceiling itself is valid.
        RequestLimits::new(
            RequestLimits::MAX_BODY_BYTES_CEILING,
            RequestLimits::MAX_TIMEOUT_CEILING,
        )
        .expect("ceilings are valid");
    }
}
