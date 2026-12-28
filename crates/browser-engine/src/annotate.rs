//! Pure Rust Set-of-Mark (`annotate: true`) raster overlay renderer.
//!
//! Draws high-contrast bounding outlines and `element_id` badges directly onto
//! an RGBA8888 screenshot buffer without mutating the page DOM.

use browser_domain::BrowserError;
use page_bridge::ElementRect;

use crate::image_ops::{clamp_element_rect_to_pixels, PixelRect};
use crate::types::ScreenshotAnnotation;

/// Element bounding box and metadata to render onto a screenshot.
#[derive(Clone, PartialEq, Debug)]
pub struct AnnotationInput {
    /// Opaque `ElementId` string (e.g. `"el_0123456789abcdef"`).
    pub element_id: String,
    /// Accessibility role.
    pub role: String,
    /// Accessible name, if present.
    pub name: Option<String>,
    /// Viewport bounding box in CSS pixels.
    pub rect: ElementRect,
}

const GLYPH_W: u32 = 5;
const GLYPH_H: u32 = 7;
const GLYPH_ADVANCE: u32 = 6;
const BADGE_BG: [u8; 4] = [17, 17, 17, 255];
const BADGE_BORDER: [u8; 4] = [255, 214, 0, 255];
const BADGE_TEXT: [u8; 4] = [255, 255, 255, 255];
const OUTLINE_COLOR: [u8; 4] = [255, 109, 0, 255];

/// Renders Set-of-Mark outlines and `element_id` badges over `rgba` (`img_w x img_h`)
/// using CSS viewport dimensions `(viewport_w, viewport_h)` for DPR scaling.
///
/// Elements outside the viewport or with zero clamped pixel area are skipped.
pub fn annotate_rgba(
    rgba: &mut [u8],
    img_w: u32,
    img_h: u32,
    viewport_w: f64,
    viewport_h: f64,
    inputs: &[AnnotationInput],
) -> Result<Vec<ScreenshotAnnotation>, BrowserError> {
    let expected_len = (img_w as usize)
        .checked_mul(img_h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| BrowserError::EngineError {
            detail: "annotation image dimensions overflow".to_owned(),
        })?;
    if rgba.len() != expected_len {
        return Err(BrowserError::EngineError {
            detail: format!(
                "annotation RGBA buffer length {} does not match {}x{}x4 ({expected_len})",
                rgba.len(),
                img_w,
                img_h
            ),
        });
    }
    if img_w == 0 || img_h == 0 || viewport_w <= 0.0 || viewport_h <= 0.0 {
        return Ok(Vec::new());
    }

    let dpr = (((f64::from(img_w) / viewport_w) + (f64::from(img_h) / viewport_h)) * 0.5)
        .round()
        .clamp(1.0, 4.0) as u32;
    let stroke = dpr.max(1);
    let mut placed_badges: Vec<PixelRect> = Vec::with_capacity(inputs.len());
    let mut annotations = Vec::with_capacity(inputs.len());

    for input in inputs {
        let Ok(el_px) =
            clamp_element_rect_to_pixels(input.rect, viewport_w, viewport_h, img_w, img_h)
        else {
            continue;
        };

        draw_rect_outline(rgba, img_w, img_h, el_px, stroke, OUTLINE_COLOR);

        let Some(badge_rect) =
            place_badge(&input.element_id, el_px, img_w, img_h, dpr, &placed_badges)
        else {
            continue;
        };
        placed_badges.push(badge_rect);

        draw_badge(rgba, img_w, img_h, badge_rect, &input.element_id, dpr);

        annotations.push(ScreenshotAnnotation {
            element_id: input.element_id.clone(),
            role: input.role.clone(),
            name: input.name.clone(),
            x: input.rect.x,
            y: input.rect.y,
            width: input.rect.width,
            height: input.rect.height,
            badge_x: badge_rect.x,
            badge_y: badge_rect.y,
            badge_width: badge_rect.width,
            badge_height: badge_rect.height,
        });
    }

    Ok(annotations)
}

fn place_badge(
    label: &str,
    el: PixelRect,
    img_w: u32,
    img_h: u32,
    scale: u32,
    placed: &[PixelRect],
) -> Option<PixelRect> {
    let char_count = label.chars().count().max(1) as u32;
    let pad = 2 * scale;
    let text_w = char_count * GLYPH_ADVANCE * scale - scale;
    let badge_w = (text_w + pad * 2).min(img_w);
    let badge_h = (GLYPH_H * scale + pad * 2).min(img_h);
    if badge_w == 0 || badge_h == 0 {
        return None;
    }

    let max_x = img_w.saturating_sub(badge_w);
    let max_y = img_h.saturating_sub(badge_h);
    let el_right = el.x.saturating_add(el.width);
    let el_bottom = el.y.saturating_add(el.height);

    let candidates = [
        // 1. Top-left outside (above element)
        (el.x, el.y.saturating_sub(badge_h)),
        // 2. Top-left inside
        (el.x, el.y),
        // 3. Top-right outside (above element)
        (
            el_right.saturating_sub(badge_w),
            el.y.saturating_sub(badge_h),
        ),
        // 4. Bottom-left outside (below element)
        (el.x, el_bottom),
        // 5. Bottom-right outside
        (el_right.saturating_sub(badge_w), el_bottom),
        // 6. Top-right inside
        (el_right.saturating_sub(badge_w), el.y),
        // 7. Bottom-left inside
        (el.x, el_bottom.saturating_sub(badge_h)),
    ];

    let mut best: Option<(u64, PixelRect)> = None;
    for (cx, cy) in candidates {
        let rect = PixelRect {
            x: cx.min(max_x),
            y: cy.min(max_y),
            width: badge_w,
            height: badge_h,
        };
        let overlap = total_overlap_area(rect, placed);
        if overlap == 0 {
            return Some(rect);
        }
        if best.is_none_or(|(best_area, _)| overlap < best_area) {
            best = Some((overlap, rect));
        }
    }
    best.map(|(_, rect)| rect)
}

fn total_overlap_area(candidate: PixelRect, placed: &[PixelRect]) -> u64 {
    let mut total = 0u64;
    let c_right = candidate.x.saturating_add(candidate.width);
    let c_bottom = candidate.y.saturating_add(candidate.height);
    for p in placed {
        let p_right = p.x.saturating_add(p.width);
        let p_bottom = p.y.saturating_add(p.height);
        let ox = c_right.min(p_right).saturating_sub(candidate.x.max(p.x));
        let oy = c_bottom.min(p_bottom).saturating_sub(candidate.y.max(p.y));
        total = total.saturating_add(u64::from(ox) * u64::from(oy));
    }
    total
}

fn set_pixel(rgba: &mut [u8], img_w: u32, img_h: u32, x: u32, y: u32, color: [u8; 4]) {
    if x < img_w && y < img_h {
        let idx = ((y as usize) * (img_w as usize) + (x as usize)) * 4;
        rgba[idx..idx + 4].copy_from_slice(&color);
    }
}

fn fill_rect(rgba: &mut [u8], img_w: u32, img_h: u32, rect: PixelRect, color: [u8; 4]) {
    let x_end = rect.x.saturating_add(rect.width).min(img_w);
    let y_end = rect.y.saturating_add(rect.height).min(img_h);
    for y in rect.y..y_end {
        for x in rect.x..x_end {
            set_pixel(rgba, img_w, img_h, x, y, color);
        }
    }
}

fn draw_rect_outline(
    rgba: &mut [u8],
    img_w: u32,
    img_h: u32,
    rect: PixelRect,
    thickness: u32,
    color: [u8; 4],
) {
    let t = thickness.min(rect.width).min(rect.height);
    if t == 0 {
        return;
    }
    // Top & bottom edges
    fill_rect(
        rgba,
        img_w,
        img_h,
        PixelRect {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: t,
        },
        color,
    );
    fill_rect(
        rgba,
        img_w,
        img_h,
        PixelRect {
            x: rect.x,
            y: rect.y.saturating_add(rect.height).saturating_sub(t),
            width: rect.width,
            height: t,
        },
        color,
    );
    // Left & right edges
    fill_rect(
        rgba,
        img_w,
        img_h,
        PixelRect {
            x: rect.x,
            y: rect.y,
            width: t,
            height: rect.height,
        },
        color,
    );
    fill_rect(
        rgba,
        img_w,
        img_h,
        PixelRect {
            x: rect.x.saturating_add(rect.width).saturating_sub(t),
            y: rect.y,
            width: t,
            height: rect.height,
        },
        color,
    );
}

fn draw_badge(rgba: &mut [u8], img_w: u32, img_h: u32, badge: PixelRect, label: &str, scale: u32) {
    fill_rect(rgba, img_w, img_h, badge, BADGE_BG);
    draw_rect_outline(rgba, img_w, img_h, badge, scale.min(2), BADGE_BORDER);

    let pad = 2 * scale;
    let mut cursor_x = badge.x + pad;
    let cursor_y = badge.y + pad;

    for ch in label.chars() {
        if cursor_x + GLYPH_W * scale > badge.x + badge.width {
            break;
        }
        draw_glyph(rgba, img_w, img_h, cursor_x, cursor_y, ch, scale);
        cursor_x = cursor_x.saturating_add(GLYPH_ADVANCE * scale);
    }
}

fn draw_glyph(rgba: &mut [u8], img_w: u32, img_h: u32, ox: u32, oy: u32, ch: char, scale: u32) {
    let rows = glyph_5x7(ch);
    for (gy, &row_bits) in rows.iter().enumerate() {
        for gx in 0..GLYPH_W {
            if (row_bits >> (GLYPH_W - 1 - gx)) & 1 == 1 {
                fill_rect(
                    rgba,
                    img_w,
                    img_h,
                    PixelRect {
                        x: ox + gx * scale,
                        y: oy + (gy as u32) * scale,
                        width: scale,
                        height: scale,
                    },
                    BADGE_TEXT,
                );
            }
        }
    }
}

/// 5x7 bitmap font covering `el_0123456789abcdef` (and uppercase hex).
const fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        'a' | 'A' => [
            0b00000, 0b00000, 0b01110, 0b00001, 0b01111, 0b10001, 0b01111,
        ],
        'b' | 'B' => [
            0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b11110,
        ],
        'c' | 'C' => [
            0b00000, 0b00000, 0b01110, 0b10001, 0b10000, 0b10001, 0b01110,
        ],
        'd' | 'D' => [
            0b00001, 0b00001, 0b01111, 0b10001, 0b10001, 0b10001, 0b01111,
        ],
        'e' | 'E' => [
            0b00000, 0b00000, 0b01110, 0b10001, 0b11111, 0b10000, 0b01110,
        ],
        'f' | 'F' => [
            0b00110, 0b01001, 0b01000, 0b11100, 0b01000, 0b01000, 0b01000,
        ],
        'l' | 'L' => [
            0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '_' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b11111,
        ],
        _ => [
            0b11111, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11111,
        ],
    }
}
