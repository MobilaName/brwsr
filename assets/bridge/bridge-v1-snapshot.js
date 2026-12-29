    function buildRawElement(el, doc, role, maxTextLen, ancestorHidden, frameMeta, precomputed) {
        var sensitive = precomputed ? precomputed.sensitive : isSensitiveElement(el);
        var inputType = getInputType(el);
        var name = precomputed ? precomputed.name : computeAccessibleName(el, doc, role, maxTextLen, sensitive);
        var text = null;
        if (!sensitive && TEXT_ROLES[role]) {
            text = truncateText(el.textContent, maxTextLen);
        }
        var value = null;
        if (!sensitive && inputType !== null && typeof el.value === 'string') {
            value = truncateText(el.value, maxTextLen);
        }
        var checked = null;
        if (role === 'checkbox' || role === 'radio' || role === 'switch') {
            checked = Boolean(el.checked || getAttr(el, 'aria-checked') === 'true');
        }
        var selected = null;
        if (role === 'option' || getAttr(el, 'aria-selected') !== null) {
            selected = Boolean(el.selected || getAttr(el, 'aria-selected') === 'true');
        }
        var raw = {
            bridge_id: registerElement(el, doc, frameMeta),
            role: role,
            name: name,
            text: text,
            visible: !ancestorHidden && isVisible(el, doc),
            enabled: isEnabled(el),
            checked: checked,
            selected: selected,
            sensitive: sensitive,
            input_type: inputType,
            value: value
        };
        if (frameMeta && frameMeta.frameId) {
            raw.frame_id = frameMeta.frameId;
        }
        return raw;
    }

    function isNonHtmlDocument(doc) {
        if (!doc) {
            return false;
        }
        if (typeof doc.contentType === 'string' && doc.contentType.length > 0) {
            var mime = doc.contentType.split(';')[0].trim().toLowerCase();
            if (mime) {
                return mime !== 'text/html' && mime !== 'application/xhtml+xml';
            }
        }
        return Boolean(!doc.body && doc.documentElement && getTagName(doc.documentElement) !== 'HTML');
    }

    function serializeNodeText(node) {
        if (!node) {
            return '';
        }
        if (typeof global.XMLSerializer === 'function') {
            try {
                return new global.XMLSerializer().serializeToString(node) || '';
            } catch (_err) {
                // Fall back to outerHTML / textContent below.
            }
        }
        if (typeof node.outerHTML === 'string') {
            return node.outerHTML;
        }
        return typeof node.textContent === 'string' ? node.textContent : '';
    }

    function extractNonHtmlSource(doc) {
        if (typeof doc.getElementById === 'function') {
            var webkitXml = doc.getElementById('webkit-xml-viewer-source-xml');
            if (webkitXml) {
                var xmlRoot = (webkitXml.children && webkitXml.children[0]) || webkitXml;
                return {
                    anchor: xmlRoot,
                    raw: serializeNodeText(xmlRoot)
                };
            }
        }
        if (doc.documentElement && getTagName(doc.documentElement) !== 'HTML') {
            return {
                anchor: doc.documentElement,
                raw: serializeNodeText(doc.documentElement)
            };
        }
        var container = doc.body || doc.documentElement;
        if (!container) {
            return { anchor: null, raw: '' };
        }
        if (
            container.children &&
            container.children.length === 1 &&
            getTagName(container.children[0]) === 'PRE'
        ) {
            var pre = container.children[0];
            return {
                anchor: pre,
                raw: typeof pre.textContent === 'string' ? pre.textContent : ''
            };
        }
        return {
            anchor: container,
            raw: typeof container.textContent === 'string' ? container.textContent : ''
        };
    }

    function collectNonHtmlSnapshot(doc, maxElements, maxTextLen) {
        var source = extractNonHtmlSource(doc);
        var elements = [];
        var truncated = false;

        if (source.anchor && source.raw) {
            var lines = source.raw.replace(/\r\n?/g, '\n').split('\n');
            for (var i = 0; i < lines.length; i++) {
                var line = lines[i].replace(/\s+$/, '');
                if (!line.trim()) {
                    continue;
                }
                while (line.length > 0) {
                    if (elements.length >= maxElements) {
                        truncated = true;
                        break;
                    }
                    var chunk = line.slice(0, maxTextLen);
                    line = line.slice(maxTextLen);
                    elements.push({
                        bridge_id: registerElement(source.anchor),
                        role: 'code',
                        name: null,
                        text: chunk,
                        visible: true,
                        enabled: false,
                        checked: null,
                        selected: null,
                        sensitive: false,
                        input_type: null,
                        value: null
                    });
                }
                if (truncated) {
                    break;
                }
            }
        }

        return {
            status: 'snapshot',
            url: currentUrl(doc),
            title: String(doc.title || ''),
            elements: elements,
            truncated: truncated,
            warnings: []
        };
    }

    function isComplementaryCellPair(roleA, roleB) {
        return (roleA === 'cell' && roleB === 'gridcell')
            || (roleA === 'gridcell' && roleB === 'cell');
    }

    function getElementBounds(el) {
        if (!el || typeof el.getBoundingClientRect !== 'function') {
            return null;
        }
        var rect = el.getBoundingClientRect();
        if (!rect) {
            return null;
        }
        var left = Number(rect.left) || 0;
        var top = Number(rect.top) || 0;
        var width = rect.width !== undefined ? Number(rect.width) : (Number(rect.right) - left);
        var height = rect.height !== undefined ? Number(rect.height) : (Number(rect.bottom) - top);
        return { left: left, top: top, width: width || 0, height: height || 0 };
    }

    function boundsMatch(a, b) {
        if (!a && !b) {
            return true;
        }
        if (!a || !b) {
            return false;
        }
        return Math.abs(a.left - b.left) <= 1
            && Math.abs(a.top - b.top) <= 1
            && Math.abs(a.width - b.width) <= 1
            && Math.abs(a.height - b.height) <= 1;
    }

    function isNativeInteractiveControl(el) {
        var tag = getTagName(el);
        if (tag === 'A') {
            return getAttr(el, 'href') !== null;
        }
        return tag === 'BUTTON' || tag === 'INPUT' || tag === 'SELECT' || tag === 'TEXTAREA' || Boolean(el.isContentEditable);
    }

    function shouldPreferCellCandidate(candidate, existing) {
        if (candidate.interactive !== existing.interactive) {
            return candidate.interactive;
        }
        if (candidate.nativeInteractive !== existing.nativeInteractive) {
            return candidate.nativeInteractive;
        }
        return candidate.role === 'gridcell' && existing.role !== 'gridcell';
    }

    function buildCellAncestorMeta(el, role, raw, bounds, interactive) {
        return {
            role: role,
            name: raw.name,
            bounds: bounds,
            interactive: interactive,
            nativeInteractive: isNativeInteractiveControl(el),
            emitIndex: 0,
            bridgeId: raw.bridge_id
        };
    }

    function tryCollapseCellDuplicate(el, item, role, interactive, maxTextLen, elements, cellAncestor) {
        if (!cellAncestor || !isComplementaryCellPair(cellAncestor.role, role)) {
            return { collapsed: false, cellAncestor: cellAncestor, precomputed: null };
        }
        var candidateBounds = getElementBounds(el);
        var sensitive = isSensitiveElement(el);
        var candidateName = computeAccessibleName(el, item.doc, role, maxTextLen, sensitive);
        var precomputed = { sensitive: sensitive, name: candidateName };
        if (candidateName !== cellAncestor.name || !boundsMatch(candidateBounds, cellAncestor.bounds)) {
            return { collapsed: false, cellAncestor: cellAncestor, precomputed: precomputed };
        }
        var candidateInfo = {
            role: role,
            interactive: interactive,
            nativeInteractive: isNativeInteractiveControl(el)
        };
        if (shouldPreferCellCandidate(candidateInfo, cellAncestor)) {
            state.registry.delete(cellAncestor.bridgeId);
            var replacement = buildRawElement(el, item.doc, role, maxTextLen, item.ancestorHidden, item.frameMeta, precomputed);
            elements[cellAncestor.emitIndex] = replacement;
            var updated = buildCellAncestorMeta(el, role, replacement, candidateBounds, interactive);
            updated.emitIndex = cellAncestor.emitIndex;
            return { collapsed: true, cellAncestor: updated, precomputed: precomputed };
        }
        return { collapsed: true, cellAncestor: cellAncestor, precomputed: precomputed };
    }

    function pushNodesReverse(stack, list, depth, ancestorHidden, doc, frameMeta, frameDepth, inPopup, cellAncestor) {
        if (!list || !list.length) {
            return;
        }
        for (var i = list.length - 1; i >= 0; i--) {
            stack.push({
                node: list[i],
                depth: depth,
                inPopup: Boolean(inPopup),
                ancestorHidden: ancestorHidden,
                doc: doc,
                frameMeta: frameMeta,
                frameDepth: frameDepth,
                cellAncestor: cellAncestor || null
            });
        }
    }

    function tryResolveIframeDocument(iframeEl) {
        try {
            var childDoc = iframeEl.contentDocument
                || (iframeEl.contentWindow && iframeEl.contentWindow.document)
                || null;
            if (!childDoc) {
                return null;
            }
            var _url = childDoc.URL;
            var root = childDoc.body || childDoc.documentElement;
            return root ? childDoc : null;
        } catch (_err) {
            return null;
        }
    }

    function enqueueElementChildren(stack, el, item, selfHidden, warnings, frameState, nextDepth, nextInPopup, nextCellAncestor) {
        var tag = getTagName(el);
        var assigned = tag === 'SLOT' && typeof el.assignedElements === 'function'
            ? el.assignedElements({ flatten: true })
            : null;
        if (assigned && assigned.length > 0) {
            pushNodesReverse(stack, assigned, nextDepth, selfHidden, item.doc, item.frameMeta, item.frameDepth, nextInPopup, nextCellAncestor);
        } else {
            pushNodesReverse(stack, el.children, nextDepth, selfHidden, item.doc, item.frameMeta, item.frameDepth, nextInPopup, nextCellAncestor);
        }
        if (el.shadowRoot && el.shadowRoot.children && el.shadowRoot.children.length) {
            pushNodesReverse(stack, el.shadowRoot.children, nextDepth, selfHidden, item.doc, item.frameMeta, item.frameDepth, nextInPopup, nextCellAncestor);
        } else if (!el.shadowRoot && closedShadowHosts && closedShadowHosts.has(el)) {
            pushWarningOnce(warnings, 'closed shadow DOM skipped');
        }
        if (tag === 'IFRAME') {
            var childDoc = tryResolveIframeDocument(el);
            if (!childDoc) {
                frameState.crossOriginCount += 1;
            } else if (item.frameDepth >= MAX_FRAME_DEPTH) {
                frameState.maxFrameDepthReached = true;
            } else {
                var childRoot = childDoc.body || childDoc.documentElement;
                if (childRoot) {
                    var childFrameMeta = {
                        frameId: 'f_' + String(++frameState.nextFrameId),
                        frameEl: el,
                        doc: childDoc,
                        parentDoc: item.doc,
                        invalidated: false
                    };
                    stack.push({
                        node: childRoot,
                        depth: nextDepth,
                        inPopup: Boolean(nextInPopup),
                        ancestorHidden: selfHidden,
                        doc: childDoc,
                        frameMeta: childFrameMeta,
                        frameDepth: item.frameDepth + 1
                    });
                }
            }
        }
    }

    function hasHiddenAncestor(el, doc) {
        var cur = el ? el.parentElement : null;
        while (cur) {
            if (!isVisible(cur, doc)) {
                return true;
            }
            cur = cur.parentElement;
        }
        return false;
    }

    function isInViewport(el, doc, frameMeta) {
        if (!el || typeof el.getBoundingClientRect !== 'function') {
            return true;
        }
        var win = global;
        var topDoc = global.document;
        var vw = (win && typeof win.innerWidth === 'number' && win.innerWidth > 0)
            ? win.innerWidth
            : (topDoc && topDoc.documentElement && topDoc.documentElement.clientWidth) || 0;
        var vh = (win && typeof win.innerHeight === 'number' && win.innerHeight > 0)
            ? win.innerHeight
            : (topDoc && topDoc.documentElement && topDoc.documentElement.clientHeight) || 0;
        if (vw <= 0 || vh <= 0) {
            return true;
        }
        var rect = el.getBoundingClientRect();
        if (!rect) {
            return false;
        }
        var left = rect.left;
        var top = rect.top;
        var right = rect.right;
        var bottom = rect.bottom;
        if (frameMeta && frameMeta.frameEl && typeof frameMeta.frameEl.getBoundingClientRect === 'function') {
            var fRect = frameMeta.frameEl.getBoundingClientRect();
            if (!fRect || fRect.right <= 0 || fRect.left >= vw || fRect.bottom <= 0 || fRect.top >= vh) {
                return false;
            }
            left += fRect.left;
            right += fRect.left;
            top += fRect.top;
            bottom += fRect.top;
        }
        return right > 0 && left < vw && bottom > 0 && top < vh;
    }

    function collectSnapshot(req) {
        var doc = global.document;
        if (!doc) {
            return makeErrorResult('internal', 'document is unavailable');
        }
        var resolvedRoot = null;
        if (typeof req.root_element_id === 'string' && req.root_element_id.length > 0) {
            var resolved = resolveElement(req.root_element_id);
            if (!resolved.ok) {
                return makeErrorResult(resolved.code, resolved.message);
            }
            resolvedRoot = resolved;
        }
        if (state.hasSnapshotted && state.domDirty) {
            state.revision += 1;
        }
        state.hasSnapshotted = true;
        clearPendingMutationState();
        state.registry.clear();
        var maxElements = Math.max(1, Math.min(Number(req.max_elements) || 500, state.maxRegistrySize));
        var maxTextLen = Math.max(1, Number(req.max_text_len) || 200);
        var maxDepth = Math.max(1, Number(req.max_depth) || 16);
        var includeNonInteractive = Boolean(req.include_non_interactive);
        var viewportOnly = Boolean(req.viewport_only);

        if (!resolvedRoot && isNonHtmlDocument(doc)) {
            return collectNonHtmlSnapshot(doc, maxElements, maxTextLen);
        }

        var elements = [];
        var truncated = false;
        var warnings = [];
        var frameState = { nextFrameId: 0, crossOriginCount: 0, maxFrameDepthReached: false };
        var visited = typeof Set === 'function' ? new Set() : null;
        var stack = [];
        if (resolvedRoot) {
            var rootDoc = resolvedRoot.doc || doc;
            stack.push({
                node: resolvedRoot.element,
                depth: 0,
                inPopup: false,
                ancestorHidden: hasHiddenAncestor(resolvedRoot.element, rootDoc),
                doc: rootDoc,
                frameMeta: resolvedRoot.frameMeta || null,
                frameDepth: resolvedRoot.frameMeta ? 1 : 0
            });
        } else if (req.focus === 'popup') {
            var popupRoot = findTopmostOpenPopup(doc.body || doc.documentElement, doc);
            if (!popupRoot) {
                return {
                    status: 'snapshot',
                    url: currentUrl(doc),
                    title: String(doc.title || ''),
                    elements: [],
                    truncated: false,
                    warnings: ['no open popup found']
                };
            }
            stack.push({
                node: popupRoot,
                depth: 0,
                inPopup: true,
                ancestorHidden: false,
                doc: doc,
                frameMeta: null,
                frameDepth: 0
            });
        } else {
            var root = doc.body || doc.documentElement;
            if (root) {
                stack.push({ node: root, depth: 0, inPopup: false, ancestorHidden: false, doc: doc, frameMeta: null, frameDepth: 0 });
            }
        }

        while (stack.length > 0) {
            var item = stack.pop();
            var el = item.node;
            var depth = item.depth;
            if (!el || (visited && visited.has(el)) || SKIP_TAGS[getTagName(el)] || (getTagName(el) === 'INPUT' && getInputType(el) === 'hidden')) {
                continue;
            }
            if (visited) {
                visited.add(el);
            }
            var effectiveMaxDepth = item.inPopup ? Math.max(maxDepth, maxDepth * 3) : maxDepth;
            if (depth > effectiveMaxDepth) {
                truncated = true;
                pushWarningOnce(warnings, 'max depth reached');
                continue;
            }
            var selfHidden = item.ancestorHidden || !isVisible(el, item.doc);
            var role = inferRole(el);
            var interactive = isInteractive(el, role);
            var nextCellAncestor = item.cellAncestor || null;
            if ((interactive || (includeNonInteractive && el !== item.doc.body)) && (!viewportOnly || isInViewport(el, item.doc, item.frameMeta))) {
                var collapseOutcome = tryCollapseCellDuplicate(el, item, role, interactive, maxTextLen, elements, nextCellAncestor);
                nextCellAncestor = collapseOutcome.cellAncestor;
                if (!collapseOutcome.collapsed) {
                    if (elements.length >= maxElements) {
                        truncated = true;
                        pushWarningOnce(warnings, 'element limit reached');
                        break;
                    }
                    var raw = buildRawElement(el, item.doc, role, maxTextLen, item.ancestorHidden, item.frameMeta, collapseOutcome.precomputed);
                    elements.push(raw);
                    if (role === 'cell' || role === 'gridcell') {
                        nextCellAncestor = buildCellAncestorMeta(el, role, raw, getElementBounds(el), interactive);
                        nextCellAncestor.emitIndex = elements.length - 1;
                    }
                }
            }
            var enterPopup = !selfHidden && isPopupElement(el, role, POPUP_ROLES);
            var nextDepth = enterPopup ? 1 : depth + 1;
            var nextInPopup = enterPopup || Boolean(item.inPopup);
            enqueueElementChildren(stack, el, item, selfHidden, warnings, frameState, nextDepth, nextInPopup, nextCellAncestor);
        }

        if (frameState.crossOriginCount > 0) {
            pushWarningOnce(warnings, 'cross_origin_iframe_skipped: ' + String(frameState.crossOriginCount));
        }
        if (frameState.maxFrameDepthReached) {
            truncated = true;
            pushWarningOnce(warnings, 'max frame depth reached');
        }

        return {
            status: 'snapshot',
            url: currentUrl(doc),
            title: String(doc.title || ''),
            elements: elements,
            truncated: truncated,
            warnings: warnings
        };
    }
