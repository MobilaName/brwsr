    function getPageScrollDimensions() {
        var win = global;
        var doc = global.document;
        var docEl = doc && doc.documentElement;
        var body = doc && doc.body;
        var vw = Math.max(0, (win && typeof win.innerWidth === 'number' ? win.innerWidth : 0) || (docEl && docEl.clientWidth) || 0);
        var vh = Math.max(0, (win && typeof win.innerHeight === 'number' ? win.innerHeight : 0) || (docEl && docEl.clientHeight) || 0);
        var sw = Math.max(vw, (docEl && docEl.scrollWidth) || 0, (body && body.scrollWidth) || 0);
        var sh = Math.max(vh, (docEl && docEl.scrollHeight) || 0, (body && body.scrollHeight) || 0);
        var sx = Number((win && (win.scrollX !== undefined ? win.scrollX : win.pageXOffset)) || 0) || 0;
        var sy = Number((win && (win.scrollY !== undefined ? win.scrollY : win.pageYOffset)) || 0) || 0;
        var dpr = (win && typeof win.devicePixelRatio === 'number' && win.devicePixelRatio > 0) ? win.devicePixelRatio : 1;
        return {
            viewport_width: vw,
            viewport_height: vh,
            scroll_width: sw,
            scroll_height: sh,
            scroll_x: sx,
            scroll_y: sy,
            device_pixel_ratio: dpr
        };
    }

    function getElementViewportRect(elementId, scrollIntoView) {
        var resolved = resolveElement(elementId);
        if (!resolved.ok) {
            return resolved;
        }
        if ((resolved.frameEl && !isVisible(resolved.frameEl, resolved.parentDoc)) || !isVisible(resolved.element, resolved.doc)) {
            return {
                ok: false,
                code: 'element_not_interactable',
                message: 'element is not visible'
            };
        }
        if (scrollIntoView && typeof resolved.element.scrollIntoView === 'function') {
            try {
                resolved.element.scrollIntoView({ block: 'nearest', inline: 'nearest' });
            } catch (_err) {
                resolved.element.scrollIntoView();
            }
        }
        var rect = resolved.element.getBoundingClientRect ? resolved.element.getBoundingClientRect() : null;
        if (!rect) {
            return {
                ok: false,
                code: 'element_not_interactable',
                message: 'element bounding rect unavailable'
            };
        }
        var left = Number(rect.left) || 0;
        var top = Number(rect.top) || 0;
        var right = Number(rect.right) || 0;
        var bottom = Number(rect.bottom) || 0;
        if (resolved.frameEl && typeof resolved.frameEl.getBoundingClientRect === 'function') {
            var fRect = resolved.frameEl.getBoundingClientRect();
            if (fRect) {
                left += Number(fRect.left) || 0;
                right += Number(fRect.left) || 0;
                top += Number(fRect.top) || 0;
                bottom += Number(fRect.top) || 0;
            }
        }
        return {
            ok: true,
            rect: {
                x: left,
                y: top,
                width: Math.max(0, right - left),
                height: Math.max(0, bottom - top)
            }
        };
    }

    function collectScreenshotMetrics(req) {
        if (!global.document) {
            return makeErrorResult('internal', 'document is unavailable');
        }
        var elementRect = null;
        if (req && typeof req.element_id === 'string' && req.element_id.length > 0) {
            var lookup = getElementViewportRect(req.element_id, true);
            if (!lookup.ok) {
                return makeErrorResult(lookup.code, lookup.message);
            }
            elementRect = lookup.rect;
        }
        var dims = getPageScrollDimensions();
        var annotateRects = [];
        if (req && Array.isArray(req.annotate_element_ids) && req.annotate_element_ids.length > 0) {
            var limit = Math.min(req.annotate_element_ids.length, 2000);
            for (var i = 0; i < limit; i++) {
                var id = req.annotate_element_ids[i];
                if (typeof id !== 'string' || id.length === 0) {
                    continue;
                }
                var itemLookup = getElementViewportRect(id, false);
                if (!itemLookup.ok) {
                    continue;
                }
                var r = itemLookup.rect;
                if (r.width <= 0 || r.height <= 0) {
                    continue;
                }
                if (r.x + r.width <= 0 || r.y + r.height <= 0 || r.x >= dims.viewport_width || r.y >= dims.viewport_height) {
                    continue;
                }
                annotateRects.push({
                    element_id: id,
                    rect: r
                });
            }
        }
        return {
            status: 'screenshot_metrics',
            viewport_width: dims.viewport_width,
            viewport_height: dims.viewport_height,
            scroll_width: dims.scroll_width,
            scroll_height: dims.scroll_height,
            scroll_x: dims.scroll_x,
            scroll_y: dims.scroll_y,
            device_pixel_ratio: dims.device_pixel_ratio,
            element_rect: elementRect,
            annotate_rects: annotateRects
        };
    }
