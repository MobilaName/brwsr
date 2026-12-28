(function initAgentBridge(global) {
    'use strict';

    var PROTOCOL_VERSION = 1;
    var DEFAULT_MAX_REGISTRY_SIZE = 2000;
    var MAX_FRAME_DEPTH = 4;

    var SKIP_TAGS = {
        SCRIPT: true,
        STYLE: true,
        NOSCRIPT: true,
        TEMPLATE: true,
        META: true,
        LINK: true,
        HEAD: true
    };

    var INTERACTIVE_ROLES = {
        button: true,
        link: true,
        textbox: true,
        checkbox: true,
        radio: true,
        combobox: true,
        listbox: true,
        option: true,
        menuitem: true,
        tab: true,
        switch: true,
        slider: true,
        spinbutton: true,
        searchbox: true
    };

    var TEXT_ROLES = {
        button: true,
        link: true,
        heading: true,
        option: true,
        label: true,
        tab: true,
        menuitem: true,
        listitem: true,
        cell: true,
        columnheader: true,
        paragraph: true
    };

    var SENSITIVE_AUTOCOMPLETE = {
        'cc-number': true,
        'cc-exp': true,
        'cc-exp-month': true,
        'cc-exp-year': true,
        'cc-csc': true,
        'cc-name': true,
        'cc-type': true,
        'current-password': true,
        'new-password': true,
        'one-time-code': true
    };

    var SENSITIVE_PATTERN = /(?:^|[^a-z0-9])(password|passwd|pwd|passcode|pin|cvv|cvc|csc|card[-_ ]?num(ber)?|cc[-_ ]?num|credit[-_ ]?card|iban|routing[-_ ]?num|ssn|secret)(?:$|[^a-z0-9])/i;

    var NON_TEXT_INPUT_TYPES = {
        button: true,
        submit: true,
        reset: true,
        checkbox: true,
        radio: true,
        file: true,
        image: true,
        hidden: true,
        range: true,
        color: true
    };

    var state = {
        revision: 1,
        nextId: 1,
        maxRegistrySize: DEFAULT_MAX_REGISTRY_SIZE,
        registry: new Map(),
        postMessage: defaultPostMessage,
        initialized: false,
        initializedAt: Date.now(),
        mutationPending: false,
        inFlightRequests: 0,
        lastNetworkActivityAt: 0
    };

    var closedShadowHosts = typeof global.WeakSet === 'function' ? new global.WeakSet() : null;

    function installAttachShadowHook() {
        if (!closedShadowHosts || !global.Element || !global.Element.prototype) {
            return;
        }
        var proto = global.Element.prototype;
        var origAttachShadow = proto.attachShadow;
        if (typeof origAttachShadow !== 'function' || origAttachShadow.__agentBridgeWrapped) {
            return;
        }
        var wrapped = function attachShadow(init) {
            var root = origAttachShadow.call(this, init);
            if (init && init.mode === 'closed') {
                closedShadowHosts.add(this);
            }
            return root;
        };
        wrapped.__agentBridgeWrapped = true;
        proto.attachShadow = wrapped;
    }

    installAttachShadowHook();

    function onNetworkStart() {
        state.inFlightRequests += 1;
        state.lastNetworkActivityAt = Date.now();
    }

    function onNetworkFinish() {
        if (state.inFlightRequests > 0) {
            state.inFlightRequests -= 1;
        }
        state.lastNetworkActivityAt = Date.now();
    }

    function installNetworkCounter() {
        if (typeof global.fetch === 'function' && !global.fetch.__agentBridgeWrapped) {
            var origFetch = global.fetch;
            var wrappedFetch = function fetch() {
                onNetworkStart();
                var settled = false;
                var finish = function () {
                    if (!settled) {
                        settled = true;
                        onNetworkFinish();
                    }
                };
                try {
                    var promise = origFetch.apply(this, arguments);
                    if (promise && typeof promise.then === 'function') {
                        return promise.then(
                            function (res) {
                                finish();
                                return res;
                            },
                            function (err) {
                                finish();
                                throw err;
                            }
                        );
                    }
                    finish();
                    return promise;
                } catch (err) {
                    finish();
                    throw err;
                }
            };
            wrappedFetch.__agentBridgeWrapped = true;
            global.fetch = wrappedFetch;
        }

        if (typeof global.XMLHttpRequest === 'function' && global.XMLHttpRequest.prototype) {
            var xhrProto = global.XMLHttpRequest.prototype;
            var origSend = xhrProto.send;
            if (typeof origSend === 'function' && !origSend.__agentBridgeWrapped) {
                var wrappedSend = function send() {
                    var xhr = this;
                    var active = true;
                    var finish = function () {
                        if (!active) {
                            return;
                        }
                        active = false;
                        if (typeof xhr.removeEventListener === 'function') {
                            xhr.removeEventListener('loadend', finish);
                            xhr.removeEventListener('error', finish);
                            xhr.removeEventListener('abort', finish);
                            xhr.removeEventListener('timeout', finish);
                        }
                        onNetworkFinish();
                    };
                    onNetworkStart();
                    if (typeof xhr.addEventListener === 'function') {
                        xhr.addEventListener('loadend', finish);
                        xhr.addEventListener('error', finish);
                        xhr.addEventListener('abort', finish);
                        xhr.addEventListener('timeout', finish);
                    }
                    try {
                        return origSend.apply(this, arguments);
                    } catch (err) {
                        finish();
                        throw err;
                    }
                };
                wrappedSend.__agentBridgeWrapped = true;
                xhrProto.send = wrappedSend;
            }
        }
    }

    installNetworkCounter();

    function pushWarningOnce(warnings, message) {
        for (var i = 0; i < warnings.length; i++) {
            if (warnings[i] === message) {
                return;
            }
        }
        warnings.push(message);
    }

    function currentUrl(doc) {
        if (global.location && typeof global.location.href === 'string') {
            return global.location.href;
        }
        return doc && typeof doc.URL === 'string' ? doc.URL : '';
    }

    function defaultPostMessage(serialized) {
        if (global.ipc && typeof global.ipc.postMessage === 'function') {
            global.ipc.postMessage(serialized);
        }
    }

    function truncateText(value, maxLen) {
        if (typeof value !== 'string') {
            return null;
        }
        var trimmed = value.replace(/\s+/g, ' ').trim();
        if (!trimmed) {
            return null;
        }
        if (maxLen > 0 && trimmed.length > maxLen) {
            return trimmed.slice(0, maxLen);
        }
        return trimmed;
    }

    function getAttr(el, name) {
        if (!el || typeof el.getAttribute !== 'function') {
            return null;
        }
        var val = el.getAttribute(name);
        return typeof val === 'string' ? val : null;
    }

    function getTagName(el) {
        return el && typeof el.tagName === 'string' ? el.tagName.toUpperCase() : '';
    }

    function getInputType(el) {
        var tag = getTagName(el);
        if (tag === 'INPUT') {
            var raw = typeof el.type === 'string' ? el.type : getAttr(el, 'type');
            return (raw || 'text').toLowerCase();
        }
        if (tag === 'TEXTAREA') {
            return 'textarea';
        }
        if (tag === 'SELECT') {
            return 'select';
        }
        return null;
    }

    function inferRole(el) {
        var explicit = getAttr(el, 'role');
        if (explicit) {
            var first = explicit.trim().split(/\s+/)[0];
            if (first) {
                return first.toLowerCase();
            }
        }
        var tag = getTagName(el);
        if (tag === 'A' && getAttr(el, 'href') !== null) {
            return 'link';
        }
        if (tag === 'BUTTON') {
            return 'button';
        }
        if (tag === 'TEXTAREA') {
            return 'textbox';
        }
        if (tag === 'SELECT') {
            return el.multiple ? 'listbox' : 'combobox';
        }
        if (tag === 'INPUT') {
            return inferInputRole(getInputType(el));
        }
        if (/^H[1-6]$/.test(tag)) {
            return 'heading';
        }
        var tagRoles = {
            IMG: 'img',
            NAV: 'navigation',
            MAIN: 'main',
            FORM: 'form',
            UL: 'list',
            OL: 'list',
            LI: 'listitem',
            TABLE: 'table',
            TR: 'row',
            TH: 'columnheader',
            TD: 'cell',
            LABEL: 'label',
            P: 'paragraph'
        };
        return tagRoles[tag] || 'generic';
    }

    function inferInputRole(inputType) {
        var map = {
            checkbox: 'checkbox',
            radio: 'radio',
            submit: 'button',
            button: 'button',
            reset: 'button',
            search: 'searchbox',
            range: 'slider',
            number: 'spinbutton'
        };
        return map[inputType] || 'textbox';
    }

    function isInteractive(el, role) {
        var tag = getTagName(el);
        if (tag === 'INPUT' && getInputType(el) === 'hidden') {
            return false;
        }
        if (tag === 'A' && getAttr(el, 'href') !== null) {
            return true;
        }
        if (tag === 'BUTTON' || tag === 'INPUT' || tag === 'SELECT' || tag === 'TEXTAREA') {
            return true;
        }
        if (el.isContentEditable) {
            return true;
        }
        if (getAttr(el, 'draggable') === 'true') {
            return true;
        }
        var tabindex = getAttr(el, 'tabindex');
        if (tabindex !== null && !isNaN(Number(tabindex)) && Number(tabindex) >= 0) {
            return true;
        }
        return Boolean(INTERACTIVE_ROLES[role]);
    }

    function isVisible(el, doc) {
        if (!el || el.hidden || getAttr(el, 'aria-hidden') === 'true') {
            return false;
        }
        if (el.style && (el.style.display === 'none' || el.style.visibility === 'hidden')) {
            return false;
        }
        var win = (doc && doc.defaultView) || (el.ownerDocument && el.ownerDocument.defaultView) || global;
        if (win && typeof win.getComputedStyle === 'function') {
            var style = win.getComputedStyle(el);
            if (style && (style.display === 'none' || style.visibility === 'hidden' || style.visibility === 'collapse' || style.opacity === '0')) {
                return false;
            }
        }
        return true;
    }

    function isEnabled(el) {
        if (!el) {
            return false;
        }
        if (el.disabled === true) {
            return false;
        }
        return getAttr(el, 'aria-disabled') !== 'true';
    }

    function isSensitiveElement(el) {
        var inputType = getInputType(el);
        if (inputType === 'password') {
            return true;
        }
        var ac = getAttr(el, 'autocomplete');
        if (ac) {
            var tokens = ac.toLowerCase().trim().split(/\s+/);
            for (var i = 0; i < tokens.length; i++) {
                if (SENSITIVE_AUTOCOMPLETE[tokens[i]]) {
                    return true;
                }
            }
        }
        if (el.dataset && el.dataset.sensitive === 'true') {
            return true;
        }
        var hints = [
            getAttr(el, 'name'),
            getAttr(el, 'id'),
            getAttr(el, 'aria-label'),
            getAttr(el, 'placeholder')
        ];
        for (var j = 0; j < hints.length; j++) {
            if (hints[j] && SENSITIVE_PATTERN.test(hints[j])) {
                return true;
            }
        }
        return false;
    }

    function getElementRoot(el, doc) {
        if (el && typeof el.getRootNode === 'function') {
            var root = el.getRootNode();
            if (root) {
                return root;
            }
        }
        return doc;
    }

    function findLabelText(el, doc) {
        var id = getAttr(el, 'id');
        var root = getElementRoot(el, doc);
        if (id && root && typeof root.querySelectorAll === 'function') {
            var labels = root.querySelectorAll('label');
            for (var i = 0; i < labels.length; i++) {
                if (getAttr(labels[i], 'for') === id) {
                    return labels[i].textContent || '';
                }
            }
        }
        if (typeof el.closest === 'function') {
            var parentLabel = el.closest('label');
            if (parentLabel) {
                return parentLabel.textContent || '';
            }
        }
        return null;
    }

    function computeAccessibleName(el, doc, role, maxLen, sensitive) {
        var ariaLabel = truncateText(getAttr(el, 'aria-label'), maxLen);
        if (ariaLabel) {
            return ariaLabel;
        }
        var labelledBy = getAttr(el, 'aria-labelledby');
        if (labelledBy) {
            var root = getElementRoot(el, doc);
            var lookup = root && typeof root.getElementById === 'function'
                ? root
                : (doc && typeof doc.getElementById === 'function' ? doc : null);
            if (lookup) {
                var parts = [];
                var ids = labelledBy.trim().split(/\s+/);
                for (var i = 0; i < ids.length; i++) {
                    var target = lookup.getElementById(ids[i]);
                    if (target && target.textContent) {
                        parts.push(target.textContent);
                    }
                }
                var joined = truncateText(parts.join(' '), maxLen);
                if (joined) {
                    return joined;
                }
            }
        }
        var labelText = truncateText(findLabelText(el, doc), maxLen);
        if (labelText) {
            return labelText;
        }
        var altOrPlaceholder = truncateText(
            getAttr(el, 'alt') || getAttr(el, 'placeholder') || getAttr(el, 'title'),
            maxLen
        );
        if (altOrPlaceholder) {
            return altOrPlaceholder;
        }
        if (!sensitive && TEXT_ROLES[role]) {
            return truncateText(el.textContent, maxLen);
        }
        return null;
    }

    function registerElement(el, doc, frameMeta) {
        while (state.registry.size >= state.maxRegistrySize) {
            var oldestKey = state.registry.keys().next().value;
            if (oldestKey === undefined) {
                break;
            }
            state.registry.delete(oldestKey);
        }
        var bridgeId = 'b_' + String(state.nextId++);
        state.registry.set(bridgeId, {
            el: el,
            doc: doc || global.document || null,
            frameMeta: frameMeta || null
        });
        return bridgeId;
    }

    function isFrameActive(frameMeta) {
        if (!frameMeta || frameMeta.invalidated || !frameMeta.frameEl || frameMeta.frameEl.isConnected === false) {
            return false;
        }
        var activeDoc = null;
        try {
            activeDoc = frameMeta.frameEl.contentDocument
                || (frameMeta.frameEl.contentWindow && frameMeta.frameEl.contentWindow.document)
                || null;
        } catch (_err) {
            return false;
        }
        if (activeDoc !== frameMeta.doc || frameMeta.doc.defaultView === null) {
            frameMeta.invalidated = true;
            return false;
        }
        return true;
    }

    function resolveElement(elementId) {
        if (typeof elementId !== 'string' || !state.registry.has(elementId)) {
            return {
                ok: false,
                code: 'element_not_found',
                message: 'element not found in registry'
            };
        }
        var entry = state.registry.get(elementId);
        var el = entry && entry.el;
        if (!el || el.isConnected === false) {
            state.registry.delete(elementId);
            return {
                ok: false,
                code: 'element_not_interactable',
                message: 'element is detached from document'
            };
        }
        if (entry.frameMeta && !isFrameActive(entry.frameMeta)) {
            state.registry.delete(elementId);
            return {
                ok: false,
                code: 'element_not_interactable',
                message: 'element frame was reloaded or detached'
            };
        }
        return {
            ok: true,
            element: el,
            doc: entry.doc,
            frameMeta: entry.frameMeta || null,
            frameEl: entry.frameMeta ? entry.frameMeta.frameEl : null,
            parentDoc: entry.frameMeta ? entry.frameMeta.parentDoc : null
        };
    }

    function resolveInteractableElement(elementId) {
        var resolved = resolveElement(elementId);
        if (!resolved.ok) {
            return resolved;
        }
        if (
            (resolved.frameEl && !isVisible(resolved.frameEl, resolved.parentDoc))
            || !isVisible(resolved.element, resolved.doc)
            || !isEnabled(resolved.element)
        ) {
            return {
                ok: false,
                code: 'element_not_interactable',
                message: 'element is not visible or enabled'
            };
        }
        return resolved;
    }

    function buildRawElement(el, doc, role, maxTextLen, ancestorHidden, frameMeta) {
        var sensitive = isSensitiveElement(el);
        var inputType = getInputType(el);
        var name = computeAccessibleName(el, doc, role, maxTextLen, sensitive);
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

    function pushNodesReverse(stack, list, depth, ancestorHidden, doc, frameMeta, frameDepth) {
        if (!list || !list.length) {
            return;
        }
        for (var i = list.length - 1; i >= 0; i--) {
            stack.push({
                node: list[i],
                depth: depth,
                ancestorHidden: ancestorHidden,
                doc: doc,
                frameMeta: frameMeta,
                frameDepth: frameDepth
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

    function enqueueElementChildren(stack, el, item, selfHidden, warnings, frameState) {
        var nextDepth = item.depth + 1;
        var tag = getTagName(el);
        var assigned = tag === 'SLOT' && typeof el.assignedElements === 'function'
            ? el.assignedElements({ flatten: true })
            : null;
        if (assigned && assigned.length > 0) {
            pushNodesReverse(stack, assigned, nextDepth, selfHidden, item.doc, item.frameMeta, item.frameDepth);
        } else {
            pushNodesReverse(stack, el.children, nextDepth, selfHidden, item.doc, item.frameMeta, item.frameDepth);
        }
        if (el.shadowRoot && el.shadowRoot.children && el.shadowRoot.children.length) {
            pushNodesReverse(stack, el.shadowRoot.children, nextDepth, selfHidden, item.doc, item.frameMeta, item.frameDepth);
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
                ancestorHidden: hasHiddenAncestor(resolvedRoot.element, rootDoc),
                doc: rootDoc,
                frameMeta: resolvedRoot.frameMeta || null,
                frameDepth: resolvedRoot.frameMeta ? 1 : 0
            });
        } else {
            var root = doc.body || doc.documentElement;
            if (root) {
                stack.push({ node: root, depth: 0, ancestorHidden: false, doc: doc, frameMeta: null, frameDepth: 0 });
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
            if (depth > maxDepth) {
                truncated = true;
                pushWarningOnce(warnings, 'max depth reached');
                continue;
            }
            var selfHidden = item.ancestorHidden || !isVisible(el, item.doc);
            var role = inferRole(el);
            var interactive = isInteractive(el, role);
            if ((interactive || (includeNonInteractive && el !== item.doc.body)) && (!viewportOnly || isInViewport(el, item.doc, item.frameMeta))) {
                if (elements.length >= maxElements) {
                    truncated = true;
                    pushWarningOnce(warnings, 'element limit reached');
                    break;
                }
                elements.push(buildRawElement(el, item.doc, role, maxTextLen, item.ancestorHidden, item.frameMeta));
            }
            enqueueElementChildren(stack, el, item, selfHidden, warnings, frameState);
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
