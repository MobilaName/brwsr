//! Event-loop screenshot state machine for element-cropped and full-page
//! captures on [`WryBackend`].

use std::collections::HashMap;

use browser_domain::{BrowserError, TabId};
use browser_engine::annotate::{annotate_rgba, AnnotationInput};
use browser_engine::image_ops::{
    clamp_element_rect_to_pixels, compute_full_page_plan, crop_rgba, stitch_rgba_vertical,
    PixelRect,
};
use browser_engine::{ScreenshotData, ScreenshotOptions};
use page_bridge::ScreenshotMetrics;

use crate::backend::{platform, WryBackend};
use crate::bridge;
use crate::protocol::{FullPageJob, ReplyTx, WryUserEvent};

impl WryBackend {
    pub(crate) fn start_screenshot(
        &self,
        tab_id: TabId,
        options: ScreenshotOptions,
        reply: ReplyTx<ScreenshotData>,
    ) {
        self.with_tab(tab_id, reply, |tab, reply| {
            if options.element_id.is_none() && !options.full_page && !options.annotate {
                platform::capture_screenshot_async(&tab.webview, options, reply);
                return;
            }
            if tab.loading {
                let _ = reply.send(Err(BrowserError::NavigationInProgress { tab_id }));
                return;
            }
            let rev = options.expected_revision.unwrap_or(tab.revision);
            let element_id = options.element_id.clone();
            let annotate_ids: Vec<String> = if options.annotate {
                options
                    .annotate_targets
                    .iter()
                    .map(|t| t.bridge_id.clone())
                    .collect()
            } else {
                Vec::new()
            };
            let proxy = self.proxy.clone();
            bridge::screenshot_metrics_async(
                &tab.webview,
                tab_id,
                rev,
                element_id,
                annotate_ids,
                move |result| {
                    let _ = proxy.send_event(WryUserEvent::ScreenshotMetricsReady {
                        tab_id,
                        options,
                        result,
                        reply,
                    });
                },
            );
        });
    }

    pub(crate) fn handle_screenshot_metrics_ready(
        &self,
        tab_id: TabId,
        options: ScreenshotOptions,
        result: Result<ScreenshotMetrics, BrowserError>,
        reply: ReplyTx<ScreenshotData>,
    ) {
        let metrics = match result {
            Ok(m) => m,
            Err(err) => {
                let _ = reply.send(Err(err));
                return;
            }
        };
        let Some(tab) = self.tabs.get(&tab_id) else {
            let _ = reply.send(Err(BrowserError::TabNotFound { tab_id }));
            return;
        };

        if options.element_id.is_some() {
            let Some(rect) = metrics.element_rect else {
                let _ = reply.send(Err(BrowserError::EngineError {
                    detail: "bridge returned no element_rect for element screenshot".to_owned(),
                }));
                return;
            };
            platform::capture_rgba_async(&tab.webview, move |rgba_res| {
                let out = rgba_res.and_then(|(rgba, img_w, img_h)| {
                    let px_rect = clamp_element_rect_to_pixels(
                        rect,
                        metrics.viewport_width,
                        metrics.viewport_height,
                        img_w,
                        img_h,
                    )?;
                    let cropped = crop_rgba(&rgba, img_w, img_h, px_rect)?;
                    platform::encode_rgba_screenshot(
                        &cropped,
                        px_rect.width,
                        px_rect.height,
                        &options,
                        false,
                        Vec::new(),
                    )
                });
                let _ = reply.send(out);
            });
            return;
        }

        if options.annotate {
            let revision = options.expected_revision.unwrap_or(tab.revision);
            platform::capture_rgba_async(&tab.webview, move |rgba_res| {
                let out = rgba_res.and_then(|(mut rgba, img_w, img_h)| {
                    let target_by_bridge: HashMap<&str, _> = options
                        .annotate_targets
                        .iter()
                        .map(|t| (t.bridge_id.as_str(), t))
                        .collect();
                    let inputs: Vec<AnnotationInput> = metrics
                        .annotate_rects
                        .iter()
                        .filter_map(|ar| {
                            target_by_bridge
                                .get(ar.element_id.as_str())
                                .map(|t| AnnotationInput {
                                    element_id: t.element_id.clone(),
                                    role: t.role.clone(),
                                    name: t.name.clone(),
                                    rect: ar.rect,
                                })
                        })
                        .collect();
                    let annotations = annotate_rgba(
                        &mut rgba,
                        img_w,
                        img_h,
                        metrics.viewport_width,
                        metrics.viewport_height,
                        &inputs,
                    )?;
                    let mut data = platform::encode_rgba_screenshot(
                        &rgba,
                        img_w,
                        img_h,
                        &options,
                        false,
                        Vec::new(),
                    )?;
                    data.document_revision = Some(revision);
                    data.annotations = annotations;
                    Ok(data)
                });
                let _ = reply.send(out);
            });
            return;
        }

        if metrics.scroll_height <= metrics.viewport_height + 0.5 {
            platform::capture_screenshot_async(&tab.webview, options, reply);
            return;
        }

        let proxy = self.proxy.clone();
        platform::capture_rgba_async(&tab.webview, move |result| {
            let _ = proxy.send_event(WryUserEvent::FullPageInitSlice {
                tab_id,
                options,
                metrics,
                result,
                reply,
            });
        });
    }

    pub(crate) fn handle_full_page_init_slice(
        &self,
        tab_id: TabId,
        options: ScreenshotOptions,
        metrics: ScreenshotMetrics,
        result: Result<(Vec<u8>, u32, u32), BrowserError>,
        reply: ReplyTx<ScreenshotData>,
    ) {
        let (first_rgba, image_w, image_h) = match result {
            Ok(v) => v,
            Err(err) => {
                let _ = reply.send(Err(err));
                return;
            }
        };
        let plan = match compute_full_page_plan(&metrics, image_w, image_h, &options.limits) {
            Ok(p) => p,
            Err(err) => {
                let _ = reply.send(Err(err));
                return;
            }
        };
        if plan.scroll_offsets_css.len() <= 1 {
            let out = if plan.target_pixel_height < image_h {
                crop_rgba(
                    &first_rgba,
                    image_w,
                    image_h,
                    PixelRect {
                        x: 0,
                        y: 0,
                        width: image_w,
                        height: plan.target_pixel_height,
                    },
                )
                .and_then(|cropped| {
                    platform::encode_rgba_screenshot(
                        &cropped,
                        image_w,
                        plan.target_pixel_height,
                        &options,
                        plan.truncated,
                        plan.warnings,
                    )
                })
            } else {
                platform::encode_rgba_screenshot(
                    &first_rgba,
                    image_w,
                    image_h,
                    &options,
                    plan.truncated,
                    plan.warnings,
                )
            };
            let _ = reply.send(out);
            return;
        }

        let job = FullPageJob {
            tab_id,
            options,
            metrics,
            plan,
            image_w,
            image_h,
            slices: Vec::new(),
            next_idx: 0,
            reply,
        };
        self.advance_full_page_job(job);
    }

    fn restore_scroll_position(&self, tab_id: TabId, scroll_x: f64, scroll_y: f64) {
        if !scroll_x.is_finite() || !scroll_y.is_finite() {
            return;
        }
        if let Some(tab) = self.tabs.get(&tab_id) {
            let restore_script = format!("window.scrollTo({scroll_x}, {scroll_y});");
            let _ = tab.webview.evaluate_script(&restore_script);
        }
    }

    fn finish_full_page_error(
        &self,
        tab_id: TabId,
        scroll_x: f64,
        scroll_y: f64,
        reply: ReplyTx<ScreenshotData>,
        err: BrowserError,
    ) {
        self.restore_scroll_position(tab_id, scroll_x, scroll_y);
        let _ = reply.send(Err(err));
    }

    fn advance_full_page_job(&self, job: FullPageJob) {
        let Some(tab) = self.tabs.get(&job.tab_id) else {
            let _ = job
                .reply
                .send(Err(BrowserError::TabNotFound { tab_id: job.tab_id }));
            return;
        };
        if job.next_idx >= job.plan.scroll_offsets_css.len() {
            self.restore_scroll_position(job.tab_id, job.metrics.scroll_x, job.metrics.scroll_y);
            let out = stitch_rgba_vertical(&job.slices, job.image_w, job.plan.target_pixel_height)
                .and_then(|stitched| {
                    platform::encode_rgba_screenshot(
                        &stitched,
                        job.image_w,
                        job.plan.target_pixel_height,
                        &job.options,
                        job.plan.truncated,
                        job.plan.warnings,
                    )
                });
            let _ = job.reply.send(out);
            return;
        }

        let scroll_x = job.metrics.scroll_x;
        let offset_y = job.plan.scroll_offsets_css[job.next_idx];
        let proxy = self.proxy.clone();
        bridge::scroll_to_async(&tab.webview, scroll_x, offset_y, move |result| {
            let _ = proxy.send_event(WryUserEvent::FullPageScrolled { job, result });
        });
    }

    pub(crate) fn handle_full_page_scrolled(
        &self,
        job: FullPageJob,
        result: Result<f64, BrowserError>,
    ) {
        let actual_y_css = match result {
            Ok(y) => y,
            Err(err) => {
                self.finish_full_page_error(
                    job.tab_id,
                    job.metrics.scroll_x,
                    job.metrics.scroll_y,
                    job.reply,
                    err,
                );
                return;
            }
        };
        let Some(tab) = self.tabs.get(&job.tab_id) else {
            let _ = job
                .reply
                .send(Err(BrowserError::TabNotFound { tab_id: job.tab_id }));
            return;
        };
        let proxy = self.proxy.clone();
        platform::capture_rgba_async(&tab.webview, move |result| {
            let _ = proxy.send_event(WryUserEvent::FullPageCaptured {
                job,
                actual_y_css,
                result,
            });
        });
    }

    pub(crate) fn handle_full_page_captured(
        &self,
        mut job: FullPageJob,
        actual_y_css: f64,
        result: Result<(Vec<u8>, u32, u32), BrowserError>,
    ) {
        let (rgba, slice_w, slice_h) = match result {
            Ok(v) => v,
            Err(err) => {
                self.finish_full_page_error(
                    job.tab_id,
                    job.metrics.scroll_x,
                    job.metrics.scroll_y,
                    job.reply,
                    err,
                );
                return;
            }
        };
        let scale_y = f64::from(job.image_h) / job.metrics.viewport_height;
        let dest_y_px = (actual_y_css * scale_y).round().max(0.0) as u32;
        job.slices.push((rgba, slice_w, slice_h, dest_y_px));
        job.next_idx += 1;
        self.advance_full_page_job(job);
    }
}
