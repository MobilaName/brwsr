(function initAgentBridge(global) {
    'use strict';

    var PROTOCOL_VERSION = 1;
    var DEFAULT_MAX_REGISTRY_SIZE = 2000;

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
        mutationPending: false
    };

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
        var tabindex = getAttr(el, 'tabindex');
        if (tabindex !== null && !isNaN(Number(tabindex)) && Number(tabindex) >= 0) {
            return true;
        }
        return Boolean(INTERACTIVE_ROLES[role]);
    }

    function isVisible(el) {
        if (!el || el.hidden || getAttr(el, 'aria-hidden') === 'true') {
            return false;
        }
        if (el.style && (el.style.display === 'none' || el.style.visibility === 'hidden')) {
            return false;
        }
        if (typeof global.getComputedStyle === 'function') {
            var style = global.getComputedStyle(el);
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

    function findLabelText(el, doc) {
        var id = getAttr(el, 'id');
        if (id && doc && typeof doc.querySelectorAll === 'function') {
            var labels = doc.querySelectorAll('label');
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
        if (labelledBy && doc && typeof doc.getElementById === 'function') {
            var parts = [];
            var ids = labelledBy.trim().split(/\s+/);
            for (var i = 0; i < ids.length; i++) {
                var target = doc.getElementById(ids[i]);
                if (target && target.textContent) {
                    parts.push(target.textContent);
                }
            }
            var joined = truncateText(parts.join(' '), maxLen);
            if (joined) {
                return joined;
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

    function registerElement(el) {
        while (state.registry.size >= state.maxRegistrySize) {
            var oldestKey = state.registry.keys().next().value;
            if (oldestKey === undefined) {
                break;
            }
            state.registry.delete(oldestKey);
        }
        var bridgeId = 'b_' + String(state.nextId++);
        state.registry.set(bridgeId, el);
        return bridgeId;
    }

    function resolveElement(elementId) {
        if (typeof elementId !== 'string' || !state.registry.has(elementId)) {
            return {
                ok: false,
                code: 'element_not_found',
                message: 'element not found in registry'
            };
        }
        var el = state.registry.get(elementId);
        if (!el || el.isConnected === false) {
            state.registry.delete(elementId);
            return {
                ok: false,
                code: 'element_not_interactable',
                message: 'element is detached from document'
            };
        }
        return { ok: true, element: el };
    }

    function resolveInteractableElement(elementId) {
        var resolved = resolveElement(elementId);
        if (!resolved.ok) {
            return resolved;
        }
        if (!isVisible(resolved.element) || !isEnabled(resolved.element)) {
            return {
                ok: false,
                code: 'element_not_interactable',
                message: 'element is not visible or enabled'
            };
        }
        return resolved;
    }

    function buildRawElement(el, doc, role, maxTextLen, ancestorHidden) {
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
        return {
            bridge_id: registerElement(el),
            role: role,
            name: name,
            text: text,
            visible: !ancestorHidden && isVisible(el),
            enabled: isEnabled(el),
            checked: checked,
            selected: selected,
            sensitive: sensitive,
            input_type: inputType,
            value: value
        };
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

    function collectSnapshot(req) {
        var doc = global.document;
        if (!doc) {
            return makeErrorResult('internal', 'document is unavailable');
        }
        state.registry.clear();
        var maxElements = Math.max(1, Math.min(Number(req.max_elements) || 500, state.maxRegistrySize));
        var maxTextLen = Math.max(1, Number(req.max_text_len) || 200);
        var maxDepth = Math.max(1, Number(req.max_depth) || 16);
        var includeNonInteractive = Boolean(req.include_non_interactive);

        if (isNonHtmlDocument(doc)) {
            return collectNonHtmlSnapshot(doc, maxElements, maxTextLen);
        }

        var elements = [];
        var truncated = false;
        var root = doc.body || doc.documentElement;
        var stack = root ? [{ node: root, depth: 0, ancestorHidden: false }] : [];

        while (stack.length > 0) {
            var item = stack.pop();
            var el = item.node;
            var depth = item.depth;
            if (!el || SKIP_TAGS[getTagName(el)] || (getTagName(el) === 'INPUT' && getInputType(el) === 'hidden')) {
                continue;
            }
            if (depth > maxDepth) {
                truncated = true;
                continue;
            }
            var selfHidden = item.ancestorHidden || !isVisible(el);
            var role = inferRole(el);
            var interactive = isInteractive(el, role);
            if (interactive || (includeNonInteractive && el !== doc.body)) {
                if (elements.length >= maxElements) {
                    truncated = true;
                    break;
                }
                elements.push(buildRawElement(el, doc, role, maxTextLen, item.ancestorHidden));
            }
            var children = el.children;
            if (children && children.length) {
                for (var i = children.length - 1; i >= 0; i--) {
                    stack.push({ node: children[i], depth: depth + 1, ancestorHidden: selfHidden });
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

    function dispatchInputEvents(el) {
        if (typeof el.dispatchEvent !== 'function' || typeof global.Event !== 'function') {
            return;
        }
        el.dispatchEvent(new global.Event('input', { bubbles: true }));
        el.dispatchEvent(new global.Event('change', { bubbles: true }));
    }

    function handleClick(req) {
        var resolved = resolveInteractableElement(req.element_id);
        if (!resolved.ok) {
            return makeErrorResult(resolved.code, resolved.message);
        }
        var el = resolved.element;
        var beforeUrl = currentUrl(global.document);
        if (typeof el.scrollIntoView === 'function') {
            el.scrollIntoView({ block: 'center', inline: 'nearest' });
        }
        if (typeof el.focus === 'function') {
            el.focus();
        }
        if (typeof el.click === 'function') {
            el.click();
        }
        var afterUrl = currentUrl(global.document);
        return {
            status: 'action',
            performed: true,
            navigation_observed: beforeUrl !== afterUrl,
            dom_changed: false
        };
    }

    function handleType(req) {
        if (typeof req.text !== 'string') {
            return makeErrorResult('invalid_request', 'type text must be a string');
        }
        var resolved = resolveInteractableElement(req.element_id);
        if (!resolved.ok) {
            return makeErrorResult(resolved.code, resolved.message);
        }
        var el = resolved.element;
        var inputType = getInputType(el);
        var isEditableInput = inputType === 'textarea' || (getTagName(el) === 'INPUT' && !NON_TEXT_INPUT_TYPES[inputType]);
        if (!isEditableInput && !el.isContentEditable) {
            return makeErrorResult('element_not_interactable', 'element does not accept text input');
        }
        if (typeof el.focus === 'function') {
            el.focus();
        }
        if (el.isContentEditable) {
            el.textContent = req.clear_first ? req.text : String(el.textContent || '') + req.text;
        } else {
            el.value = req.clear_first ? req.text : String(el.value || '') + req.text;
        }
        dispatchInputEvents(el);
        return {
            status: 'action',
            performed: true,
            navigation_observed: false,
            dom_changed: true
        };
    }

    var VALID_MODIFIERS = {
        Control: 'ctrlKey',
        Alt: 'altKey',
        Shift: 'shiftKey',
        Meta: 'metaKey'
    };

    function keyToCode(key) {
        if (key === ' ') {
            return 'Space';
        }
        if (/^[a-zA-Z]$/.test(key)) {
            return 'Key' + key.toUpperCase();
        }
        if (/^[0-9]$/.test(key)) {
            return 'Digit' + key;
        }
        return key;
    }

    function handlePressKey(req) {
        if (typeof req.key !== 'string' || req.key.length === 0) {
            return makeErrorResult('invalid_request', 'press_key key must be a non-empty string');
        }
        var modFlags = { ctrlKey: false, altKey: false, shiftKey: false, metaKey: false };
        if (req.modifiers !== undefined && req.modifiers !== null) {
            if (!Array.isArray(req.modifiers)) {
                return makeErrorResult('invalid_request', 'press_key modifiers must be an array');
            }
            for (var i = 0; i < req.modifiers.length; i += 1) {
                var prop = VALID_MODIFIERS[req.modifiers[i]];
                if (!prop) {
                    return makeErrorResult('invalid_request', 'unsupported key modifier');
                }
                modFlags[prop] = true;
            }
        }
        var doc = global.document;
        var target = null;
        if (req.element_id !== undefined && req.element_id !== null) {
            var resolved = resolveInteractableElement(req.element_id);
            if (!resolved.ok) {
                return makeErrorResult(resolved.code, resolved.message);
            }
            target = resolved.element;
            if (typeof target.focus === 'function') {
                target.focus();
            }
        } else {
            target = (doc && doc.activeElement) || (doc && doc.body) || (doc && doc.documentElement) || global;
        }
        var beforeUrl = currentUrl(doc);
        var eventKey = req.key === 'Space' ? ' ' : req.key;
        var EventCtor = typeof global.KeyboardEvent === 'function' ? global.KeyboardEvent : global.Event;
        if (target && typeof target.dispatchEvent === 'function' && typeof EventCtor === 'function') {
            var init = {
                key: eventKey,
                code: keyToCode(eventKey),
                bubbles: true,
                cancelable: true,
                composed: true,
                ctrlKey: modFlags.ctrlKey,
                altKey: modFlags.altKey,
                shiftKey: modFlags.shiftKey,
                metaKey: modFlags.metaKey
            };
            var eventTypes = ['keydown', 'keypress', 'keyup'];
            for (var j = 0; j < eventTypes.length; j += 1) {
                target.dispatchEvent(new EventCtor(eventTypes[j], init));
            }
        }
        var afterUrl = currentUrl(doc);
        return {
            status: 'action',
            performed: true,
            navigation_observed: beforeUrl !== afterUrl,
            dom_changed: false
        };
    }

    function handleScroll(req) {
        var amount = Number(req.amount);
        if (!Number.isFinite(amount) || amount < 0) {
            return makeErrorResult('invalid_request', 'scroll amount must be a non-negative number');
        }
        var deltaMap = {
            up: [0, -amount],
            down: [0, amount],
            left: [-amount, 0],
            right: [amount, 0]
        };
        var delta = deltaMap[req.direction];
        if (!delta) {
            return makeErrorResult('invalid_request', 'unsupported scroll direction');
        }
        if (typeof global.scrollBy === 'function') {
            global.scrollBy(delta[0], delta[1]);
        } else if (global.document && global.document.scrollingElement) {
            global.document.scrollingElement.scrollLeft += delta[0];
            global.document.scrollingElement.scrollTop += delta[1];
        }
        return {
            status: 'action',
            performed: true,
            navigation_observed: false,
            dom_changed: false
        };
    }

    function checkWaitCondition(condition) {
        var doc = global.document;
        if (!condition || typeof condition.condition !== 'string') {
            return { ok: false, code: 'invalid_request', message: 'invalid wait condition' };
        }
        if (condition.condition === 'dom_ready') {
            var ready = Boolean(doc && (doc.readyState === 'interactive' || doc.readyState === 'complete'));
            return { ok: true, satisfied: ready };
        }
        if (condition.condition === 'navigation_complete') {
            var complete = Boolean(doc && doc.readyState === 'complete');
            return { ok: true, satisfied: complete };
        }
        if (condition.condition === 'element_visible') {
            var resolved = resolveElement(condition.element_id);
            if (!resolved.ok) {
                return { ok: true, satisfied: false };
            }
            return { ok: true, satisfied: isVisible(resolved.element) };
        }
        return { ok: false, code: 'invalid_request', message: 'unsupported wait condition' };
    }

    // Performs a single synchronous condition check; bounded wait polling lives in Rust (T19).
    function handleWaitSync(req) {
        var check = checkWaitCondition(req.condition);
        if (!check.ok) {
            return makeErrorResult(check.code, check.message);
        }
        if (check.satisfied) {
            return {
                status: 'action',
                performed: true,
                navigation_observed: false,
                dom_changed: false
            };
        }
        return makeErrorResult('timeout', 'wait condition timed out');
    }

    function makeErrorResult(code, message) {
        return {
            status: 'error',
            code: code,
            message: String(message)
        };
    }

    function wrapResponse(requestId, result) {
        return {
            version: PROTOCOL_VERSION,
            payload: {
                kind: 'response',
                request_id: String(requestId || ''),
                revision: state.revision,
                result: result
            }
        };
    }

    function emitEvent(eventPayload) {
        var msg = {
            version: PROTOCOL_VERSION,
            payload: {
                kind: 'event',
                revision: state.revision,
                event: eventPayload
            }
        };
        state.postMessage(JSON.stringify(msg));
        return msg;
    }

    function parseIncomingMessage(rawOrObj) {
        if (typeof rawOrObj === 'string') {
            try {
                return JSON.parse(rawOrObj);
            } catch (_err) {
                return null;
            }
        }
        return rawOrObj && typeof rawOrObj === 'object' ? rawOrObj : null;
    }

    function validateEnvelope(msg) {
        if (!msg || msg.version !== PROTOCOL_VERSION || !msg.payload || msg.payload.kind !== 'request') {
            return { ok: false, requestId: '', result: makeErrorResult('invalid_request', 'invalid bridge request envelope') };
        }
        var req = msg.payload;
        if (typeof req.request_id !== 'string' || !req.op || typeof req.op.op !== 'string') {
            return { ok: false, requestId: String(req.request_id || ''), result: makeErrorResult('invalid_request', 'missing request_id or op') };
        }
        if (req.revision !== state.revision) {
            return { ok: false, requestId: req.request_id, result: makeErrorResult('stale_revision', 'document revision mismatch') };
        }
        return { ok: true, request: req };
    }

    function dispatchOp(op) {
        switch (op.op) {
            case 'snapshot':
                return collectSnapshot(op);
            case 'click':
                return handleClick(op);
            case 'type':
                return handleType(op);
            case 'press_key':
                return handlePressKey(op);
            case 'scroll':
                return handleScroll(op);
            case 'wait':
                return handleWaitSync(op);
            default:
                return makeErrorResult('unsupported', 'unsupported bridge operation');
        }
    }

    function handleRequest(rawOrObj) {
        var parsed = parseIncomingMessage(rawOrObj);
        var check = validateEnvelope(parsed);
        if (!check.ok) {
            return JSON.stringify(wrapResponse(check.requestId, check.result));
        }
        var result;
        try {
            result = dispatchOp(check.request.op);
        } catch (_err) {
            result = makeErrorResult('internal', 'internal bridge error');
        }
        return JSON.stringify(wrapResponse(check.request.request_id, result));
    }

    function setRevision(revision) {
        if (typeof revision === 'number' && Number.isInteger(revision) && revision >= 1) {
            state.revision = revision;
            state.registry.clear();
        }
    }

    function emitDomReady(doc) {
        emitEvent({
            event: 'dom_ready',
            url: currentUrl(doc),
            title: String((doc && doc.title) || '')
        });
    }

    function installLifecycleListeners() {
        var doc = global.document;
        if (doc && typeof doc.addEventListener === 'function') {
            if (doc.readyState === 'interactive' || doc.readyState === 'complete') {
                emitDomReady(doc);
            } else {
                doc.addEventListener('DOMContentLoaded', function () {
                    emitDomReady(doc);
                });
            }
        }
        if (typeof global.addEventListener === 'function') {
            global.addEventListener('beforeunload', function () {
                emitEvent({ event: 'navigation_started', url: currentUrl(doc) });
            });
        }
        if (typeof global.MutationObserver === 'function' && doc && (doc.body || doc.documentElement)) {
            var observer = new global.MutationObserver(function (mutations) {
                if (state.mutationPending) {
                    return;
                }
                state.mutationPending = true;
                var significant = false;
                for (var i = 0; i < mutations.length; i++) {
                    if (mutations[i].type === 'childList') {
                        significant = true;
                        break;
                    }
                }
                var flush = function () {
                    state.mutationPending = false;
                    emitEvent({ event: 'dom_mutated', significant: significant });
                };
                if (typeof global.queueMicrotask === 'function') {
                    global.queueMicrotask(flush);
                } else {
                    flush();
                }
            });
            observer.observe(doc.body || doc.documentElement, { childList: true, subtree: true });
        }
    }

    function init(options) {
        var opts = options || {};
        if (typeof opts.postMessage === 'function') {
            state.postMessage = opts.postMessage;
        }
        if (typeof opts.maxRegistrySize === 'number' && Number.isInteger(opts.maxRegistrySize) && opts.maxRegistrySize >= 1) {
            state.maxRegistrySize = opts.maxRegistrySize;
        }
        if (opts.revision !== undefined) {
            setRevision(opts.revision);
        }
        if (!state.initialized) {
            state.initialized = true;
            emitEvent({
                event: 'bridge_ready',
                url: currentUrl(global.document)
            });
            installLifecycleListeners();
        }
    }

    global.__agentBridge = {
        PROTOCOL_VERSION: PROTOCOL_VERSION,
        DEFAULT_MAX_REGISTRY_SIZE: DEFAULT_MAX_REGISTRY_SIZE,
        init: init,
        setRevision: setRevision,
        handleRequest: handleRequest,
        registrySize: function () {
            return state.registry.size;
        },
        getRevision: function () {
            return state.revision;
        }
    };
})(typeof globalThis !== 'undefined' ? globalThis : window);
