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

    var POPUP_ROLES = {
        dialog: true,
        alertdialog: true,
        listbox: true,
        menu: true,
        grid: true,
        tabpanel: true
    };

    var TOP_POPUP_ROLES = {
        dialog: true,
        alertdialog: true,
        listbox: true,
        menu: true
    };

    function isPopupElement(el, role, rolesMap) {
        if (rolesMap[role]) {
            return true;
        }
        if (getTagName(el) === 'DIALOG' && getAttr(el, 'open') !== null) {
            return true;
        }
        return getAttr(el, 'aria-modal') === 'true';
    }

    function findTopmostOpenPopup(root, doc) {
        if (!root) {
            return null;
        }
        var stack = [root];
        var visited = typeof Set === 'function' ? new Set() : null;
        var topmost = null;
        while (stack.length > 0) {
            var el = stack.pop();
            if (!el || (visited && visited.has(el)) || SKIP_TAGS[getTagName(el)]) {
                continue;
            }
            if (visited) {
                visited.add(el);
            }
            if (!isVisible(el, doc)) {
                continue;
            }
            if (isPopupElement(el, inferRole(el), TOP_POPUP_ROLES)) {
                topmost = el;
            }
            var children = el.children;
            if (children && children.length) {
                for (var i = children.length - 1; i >= 0; i--) {
                    stack.push(children[i]);
                }
            }
            if (el.shadowRoot && el.shadowRoot.children && el.shadowRoot.children.length) {
                var sChildren = el.shadowRoot.children;
                for (var j = sChildren.length - 1; j >= 0; j--) {
                    stack.push(sChildren[j]);
                }
            }
        }
        return topmost;
    }

    var state = {
        revision: 1,
        nextId: 1,
        maxRegistrySize: DEFAULT_MAX_REGISTRY_SIZE,
        registry: new Map(),
        nodeIds: typeof global.WeakMap === 'function' ? new global.WeakMap() : null,
        postMessage: defaultPostMessage,
        initialized: false,
        initializedAt: Date.now(),
        hasSnapshotted: false,
        domDirty: false,
        mutationPending: false,
        mutationPendingSignificant: false,
        lastMutationEmitAt: 0,
        mutationThrottleTimer: null,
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

    function extractNodeFallbackName(node) {
        var tag = getTagName(node);
        var aria = getAttr(node, 'aria-label');
        if (aria) {
            return aria;
        }
        if (tag === 'IMG') {
            return getAttr(node, 'alt');
        }
        if (tag === 'SVG' && node.children) {
            for (var i = 0; i < node.children.length; i++) {
                if (getTagName(node.children[i]) === 'TITLE' && node.children[i].textContent) {
                    return node.children[i].textContent;
                }
            }
        }
        var title = getAttr(node, 'title');
        if (title) {
            return title;
        }
        if (getAttr(node, 'aria-hidden') !== 'true' && tag !== 'SVG' && node.textContent) {
            return node.textContent;
        }
        return null;
    }

    function deriveDescendantName(el, maxLen) {
        if (!el || !el.children || !el.children.length) {
            return null;
        }
        var stack = [];
        for (var i = el.children.length - 1; i >= 0; i--) {
            stack.push(el.children[i]);
        }
        var visited = 0;
        while (stack.length > 0 && visited < 32) {
            var node = stack.pop();
            visited += 1;
            var tag = getTagName(node);
            if (!node || SKIP_TAGS[tag]) {
                continue;
            }
            var candidate = truncateText(extractNodeFallbackName(node), maxLen);
            if (candidate) {
                return candidate;
            }
            if (node.children && node.children.length) {
                for (var j = node.children.length - 1; j >= 0; j--) {
                    stack.push(node.children[j]);
                }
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
        if (!sensitive && getTagName(el) === 'INPUT' && role === 'button') {
            var inputVal = truncateText(getAttr(el, 'value') || el.value, maxLen);
            if (inputVal) {
                return inputVal;
            }
        }
        if (!sensitive && (TEXT_ROLES[role] || role === 'gridcell')) {
            var ownText = truncateText(el.textContent, maxLen);
            if (ownText) {
                return ownText;
            }
            return deriveDescendantName(el, maxLen);
        }
        return null;
    }

    function evictRegistryIfFull() {
        while (state.registry.size >= state.maxRegistrySize) {
            var oldestKey = state.registry.keys().next().value;
            if (oldestKey === undefined) {
                break;
            }
            state.registry.delete(oldestKey);
        }
    }

    function canUseWeakMapKey(el) {
        return Boolean(state.nodeIds && el && (typeof el === 'object' || typeof el === 'function'));
    }

    function registerElement(el, doc, frameMeta) {
        var entry = {
            el: el,
            doc: doc || global.document || null,
            frameMeta: frameMeta || null
        };
        if (canUseWeakMapKey(el) && state.nodeIds.has(el)) {
            var existingId = state.nodeIds.get(el);
            if (state.registry.has(existingId)) {
                state.registry.delete(existingId);
            } else {
                evictRegistryIfFull();
            }
            state.registry.set(existingId, entry);
            return existingId;
        }
        evictRegistryIfFull();
        var bridgeId = 'b_' + String(state.nextId++);
        state.registry.set(bridgeId, entry);
        if (canUseWeakMapKey(el)) {
            state.nodeIds.set(el, bridgeId);
        }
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
            if (canUseWeakMapKey(el)) {
                state.nodeIds.delete(el);
            }
            return {
                ok: false,
                code: 'element_not_interactable',
                message: 'element is detached from document'
            };
        }
        if (entry.frameMeta && !isFrameActive(entry.frameMeta)) {
            state.registry.delete(elementId);
            if (canUseWeakMapKey(el)) {
                state.nodeIds.delete(el);
            }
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

