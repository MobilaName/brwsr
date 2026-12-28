//! Pure, deterministic image cropping, vertical stitching, and full-page
//! capture planning helpers.

use browser_domain::{BrowserError, ScreenshotLimits};
use page_bridge::{ElementRect, ScreenshotMetrics};

/// Axis-aligned pixel rectangle within a captured image.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PixelRect {
    /// Left pixel coordinate.
    pub x: u32,
    /// Top pixel coordinate.
    pub y: u32,
    /// Width in pixels (always `>= 1`).
    pub width: u32,
    /// Height in pixels (always `>= 1`).
    pub height: u32,
}

/// Planned scroll offsets and bounded output height for a `full_page` capture.
#[derive(Clone, PartialEq, Debug)]
pub struct FullPagePlan {
    /// Vertical CSS scroll offsets to visit in order.
    pub scroll_offsets_css: Vec<f64>,
    /// Target total height in CSS pixels.
    pub target_css_height: f64,
    /// Target total height in physical pixels.
    pub target_pixel_height: u32,
    /// Whether the full page height was clamped to stay within [`ScreenshotLimits`].
    pub truncated: bool,
    /// Non-fatal warnings describing any truncation.
    pub warnings: Vec<String>,
}

/// Clamps an element's CSS viewport rect to `[0, viewport]`, scales it to the
/// captured image's pixel dimensions, and ensures a non-empty [`PixelRect`].
pub fn clamp_element_rect_to_pixels(
    rect: ElementRect,
    viewport_w: f64,
    viewport_h: f64,
    image_w: u32,
    image_h: u32,
) -> Result<PixelRect, BrowserError> {
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
        || viewport_w <= 0.0
        || viewport_h <= 0.0
        || image_w == 0
        || image_h == 0
    {
        return Err(BrowserError::InvalidArgument {
            message: "element bounding box or viewport dimensions are invalid".to_owned(),
        });
    }

    let left_css = rect.x.clamp(0.0, viewport_w);
    let top_css = rect.y.clamp(0.0, viewport_h);
    let right_css = (rect.x + rect.width).clamp(0.0, viewport_w);
    let bottom_css = (rect.y + rect.height).clamp(0.0, viewport_h);

    if right_css <= left_css || bottom_css <= top_css {
        return Err(BrowserError::InvalidArgument {
            message: "element bounding box is outside viewport or has zero area".to_owned(),
        });
    }

    let scale_x = f64::from(image_w) / viewport_w;
    let scale_y = f64::from(image_h) / viewport_h;

    let px_left = ((left_css * scale_x).floor().max(0.0) as u32).min(image_w);
    let px_top = ((top_css * scale_y).floor().max(0.0) as u32).min(image_h);
    let px_right = ((right_css * scale_x).ceil().max(0.0) as u32).min(image_w);
    let px_bottom = ((bottom_css * scale_y).ceil().max(0.0) as u32).min(image_h);

    let width = px_right.saturating_sub(px_left);
    let height = px_bottom.saturating_sub(px_top);
    if width == 0 || height == 0 {
        return Err(BrowserError::InvalidArgument {
            message: "element bounding box is outside viewport or has zero area".to_owned(),
        });
    }

    Ok(PixelRect {
        x: px_left,
        y: px_top,
        width,
        height,
    })
}

/// Computes the bounded scroll plan for a `full_page` screenshot capture.
pub fn compute_full_page_plan(
    metrics: &ScreenshotMetrics,
    image_w: u32,
    image_h: u32,
    limits: &ScreenshotLimits,
) -> Result<FullPagePlan, BrowserError> {
    if metrics.viewport_width <= 0.0
        || metrics.viewport_height <= 0.0
        || image_w == 0
        || image_h == 0
    {
        return Err(BrowserError::EngineError {
            detail: "viewport or image dimensions are zero".to_owned(),
        });
    }

    if image_w > limits.max_dimension {
        return Err(BrowserError::ResourceLimit {
            limit: format!(
                "screenshot width {image_w} exceeds max_dimension {}",
                limits.max_dimension
            ),
        });
    }

    let max_height_by_pixels =
        (limits.max_pixels / u64::from(image_w)).min(u64::from(u32::MAX)) as u32;
    let hard_max_pixel_height = limits.max_dimension.min(max_height_by_pixels);
    if hard_max_pixel_height < image_h {
        return Err(BrowserError::ResourceLimit {
            limit: format!(
                "viewport screenshot {}x{} exceeds limits (max_dimension={}, max_pixels={})",
                image_w, image_h, limits.max_dimension, limits.max_pixels
            ),
        });
    }

    let scale_y = f64::from(image_h) / metrics.viewport_height;
    let full_css_height = metrics.scroll_height.max(metrics.viewport_height);
    let raw_full_pixel_height = (full_css_height * scale_y).ceil();
    let full_pixel_height = if raw_full_pixel_height >= f64::from(u32::MAX) {
        u32::MAX
    } else {
        (raw_full_pixel_height as u32).max(image_h)
    };

    const MAX_FULL_PAGE_SLICES: usize = 256;

    let (mut target_pixel_height, mut truncated, mut warnings) = if full_pixel_height
        > hard_max_pixel_height
    {
        (
                hard_max_pixel_height,
                true,
                vec![format!(
                    "full_page screenshot truncated from {full_pixel_height}px to {hard_max_pixel_height}px to stay within limits"
                )],
            )
    } else {
        (full_pixel_height, false, Vec::new())
    };

    let mut target_css_height = (f64::from(target_pixel_height) / scale_y).min(full_css_height);
    let max_scroll_y = (full_css_height - metrics.viewport_height).max(0.0);
    let mut scroll_offsets_css = Vec::new();
    let mut y = 0.0_f64;
    while y + 0.5 < target_css_height {
        if scroll_offsets_css.len() >= MAX_FULL_PAGE_SLICES {
            let last_offset = scroll_offsets_css.last().copied().unwrap_or(0.0);
            let covered_css = (last_offset + metrics.viewport_height).min(full_css_height);
            target_css_height = covered_css;
            target_pixel_height = ((covered_css * scale_y).ceil() as u32)
                .max(image_h)
                .min(hard_max_pixel_height);
            truncated = true;
            warnings.push(format!(
                "full_page screenshot truncated at {MAX_FULL_PAGE_SLICES} slices ({target_pixel_height}px) to stay within limits"
            ));
            break;
        }
        let clamped_y = y.min(max_scroll_y);
        if scroll_offsets_css
            .last()
            .is_none_or(|prev: &f64| (clamped_y - *prev).abs() > 0.5)
        {
            scroll_offsets_css.push(clamped_y);
        }
        y += metrics.viewport_height;
    }
    if scroll_offsets_css.is_empty() {
        scroll_offsets_css.push(0.0);
    }

    Ok(FullPagePlan {
        scroll_offsets_css,
        target_css_height,
        target_pixel_height,
        truncated,
        warnings,
    })
}

/// Crops a tightly packed RGBA8888 buffer (`src_w * src_h * 4`) to `rect`.
pub fn crop_rgba(
    pixels: &[u8],
    src_w: u32,
    src_h: u32,
    rect: PixelRect,
) -> Result<Vec<u8>, BrowserError> {
    let expected_len = (src_w as usize)
        .checked_mul(src_h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| BrowserError::EngineError {
            detail: "source image dimensions overflow".to_owned(),
        })?;
    if pixels.len() != expected_len {
        return Err(BrowserError::EngineError {
            detail: format!(
                "source RGBA buffer length {} does not match {}x{}x4 ({expected_len})",
                pixels.len(),
                src_w,
                src_h
            ),
        });
    }
    let Some(end_x) = rect.x.checked_add(rect.width) else {
        return Err(BrowserError::InvalidArgument {
            message: "crop width overflows".to_owned(),
        });
    };
    let Some(end_y) = rect.y.checked_add(rect.height) else {
        return Err(BrowserError::InvalidArgument {
            message: "crop height overflows".to_owned(),
        });
    };
    if rect.width == 0 || rect.height == 0 || end_x > src_w || end_y > src_h {
        return Err(BrowserError::InvalidArgument {
            message: "crop rect out of bounds".to_owned(),
        });
    }

    let src_stride = (src_w as usize) * 4;
    let dst_stride = (rect.width as usize) * 4;
    let x_offset = (rect.x as usize) * 4;
    let mut out = vec![0u8; dst_stride * (rect.height as usize)];

    for row in 0..(rect.height as usize) {
        let src_start = ((rect.y as usize) + row) * src_stride + x_offset;
        let dst_start = row * dst_stride;
        out[dst_start..dst_start + dst_stride]
            .copy_from_slice(&pixels[src_start..src_start + dst_stride]);
    }
    Ok(out)
}

/// Stitches `(rgba_bytes, slice_w, slice_h, dest_y_px)` slices vertically into
/// a single RGBA8888 buffer of size `target_w x target_h`.
pub fn stitch_rgba_vertical(
    slices: &[(Vec<u8>, u32, u32, u32)],
    target_w: u32,
    target_h: u32,
) -> Result<Vec<u8>, BrowserError> {
    let total_bytes = (target_w as usize)
        .checked_mul(target_h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| BrowserError::EngineError {
            detail: "stitched image dimensions overflow".to_owned(),
        })?;
    let mut canvas = vec![0u8; total_bytes];
    let target_stride = (target_w as usize) * 4;

    for (pixels, slice_w, slice_h, dest_y) in slices {
        if *slice_w != target_w {
            return Err(BrowserError::EngineError {
                detail: format!("slice width {slice_w} does not match target width {target_w}"),
            });
        }
        let expected = (target_w as usize) * (*slice_h as usize) * 4;
        if pixels.len() != expected {
            return Err(BrowserError::EngineError {
                detail: "slice RGBA buffer length mismatch".to_owned(),
            });
        }
        if *dest_y >= target_h {
            continue;
        }
        let copy_rows = (*slice_h).min(target_h - *dest_y) as usize;
        let src_bytes = copy_rows * target_stride;
        let dst_start = (*dest_y as usize) * target_stride;
        canvas[dst_start..dst_start + src_bytes].copy_from_slice(&pixels[..src_bytes]);
    }

    Ok(canvas)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_full_page_plan_marks_truncated_when_slice_cap_hit() {
        let metrics = ScreenshotMetrics {
            viewport_width: 10.0,
            viewport_height: 10.0,
            scroll_width: 10.0,
            scroll_height: 4_000.0,
            scroll_x: 0.0,
            scroll_y: 0.0,
            device_pixel_ratio: 1.0,
            element_rect: None,
            annotate_rects: Vec::new(),
        };
        let limits = ScreenshotLimits::new(8 * 1024 * 1024, 16_384).unwrap();
        let plan = compute_full_page_plan(&metrics, 10, 10, &limits).unwrap();
        assert_eq!(plan.scroll_offsets_css.len(), 256);
        assert!(plan.truncated);
        assert!(
            plan.warnings.iter().any(|w| w.contains("256 slices")),
            "expected 256-slice truncation warning, got {:?}",
            plan.warnings
        );
        assert_eq!(plan.target_pixel_height, 256 * 10);
    }
}
