    function setNativeValue(el, value) {
        var tag = getTagName(el);
        var win = (el && el.ownerDocument && el.ownerDocument.defaultView) || global;
        var proto = null;
        if (tag === 'INPUT') {
            var InputCtor = win.HTMLInputElement || global.HTMLInputElement;
            proto = InputCtor ? InputCtor.prototype : null;
        } else if (tag === 'TEXTAREA') {
            var TextareaCtor = win.HTMLTextAreaElement || global.HTMLTextAreaElement;
            proto = TextareaCtor ? TextareaCtor.prototype : null;
        } else if (tag === 'SELECT') {
            var SelectCtor = win.HTMLSelectElement || global.HTMLSelectElement;
            proto = SelectCtor ? SelectCtor.prototype : null;
        }
        var descriptor = proto && typeof Object.getOwnPropertyDescriptor === 'function'
            ? Object.getOwnPropertyDescriptor(proto, 'value')
            : null;
        if (descriptor && typeof descriptor.set === 'function') {
            descriptor.set.call(el, value);
        } else {
            el.value = value;
        }
    }

    function dispatchInputEvents(el, inputOpts) {
        if (typeof el.dispatchEvent !== 'function') {
            return;
        }
        var win = (el.ownerDocument && el.ownerDocument.defaultView) || global;
        var EventCtor = typeof win.Event === 'function' ? win.Event : global.Event;
        var InputEventCtor = typeof win.InputEvent === 'function'
            ? win.InputEvent
            : (typeof global.InputEvent === 'function' ? global.InputEvent : EventCtor);
        if (typeof InputEventCtor === 'function') {
            var inputInit = { bubbles: true, cancelable: false, composed: true };
            if (inputOpts && inputOpts.inputType) {
                inputInit.inputType = inputOpts.inputType;
            }
            if (inputOpts && inputOpts.data !== undefined && inputOpts.data !== null) {
                inputInit.data = inputOpts.data;
            }
            el.dispatchEvent(new InputEventCtor('input', inputInit));
        }
        if (typeof EventCtor === 'function') {
            el.dispatchEvent(new EventCtor('change', { bubbles: true }));
        }
    }

    function handleClick(req) {
        var resolved = resolveInteractableElement(req.element_id);
        if (!resolved.ok) {
            return makeErrorResult(resolved.code, resolved.message);
        }
        var el = resolved.element;
        var doc = resolved.doc || global.document;
        var beforeUrl = currentUrl(global.document);
        var beforeFrameUrl = currentUrl(doc);
        var baseline = captureActionBaseline(el, doc, null);
        if (typeof el.scrollIntoView === 'function') {
            el.scrollIntoView({ block: 'center', inline: 'nearest' });
        }
        if (typeof el.focus === 'function') {
            el.focus();
        }
        if (typeof el.click === 'function') {
            el.click();
        }
        var outcome = finalizeActionEffect(baseline, el, doc, false);
        var afterUrl = currentUrl(global.document);
        var afterFrameUrl = currentUrl(doc);
        return {
            status: 'action',
            performed: true,
            navigation_observed: beforeUrl !== afterUrl || beforeFrameUrl !== afterFrameUrl,
            dom_changed: outcome.domChanged,
            effect: outcome.effect
        };
    }

    function hoverTargetCoords(el) {
        if (typeof el.getBoundingClientRect !== 'function') {
            return { x: 0, y: 0 };
        }
        var rect = el.getBoundingClientRect();
        if (!rect) {
            return { x: 0, y: 0 };
        }
        return {
            x: Math.round((rect.left || 0) + (rect.width || 0) / 2),
            y: Math.round((rect.top || 0) + (rect.height || 0) / 2)
        };
    }

    function dispatchHoverEvents(el, coords) {
        if (typeof el.dispatchEvent !== 'function') {
            return;
        }
        var MouseCtor = typeof global.MouseEvent === 'function' ? global.MouseEvent : global.Event;
        var PointerCtor = typeof global.PointerEvent === 'function' ? global.PointerEvent : MouseCtor;
        if (typeof MouseCtor !== 'function') {
            return;
        }
        var specs = [
            { ctor: PointerCtor, type: 'pointerover', bubbles: true, cancelable: true },
            { ctor: PointerCtor, type: 'pointerenter', bubbles: false, cancelable: false },
            { ctor: MouseCtor, type: 'mouseover', bubbles: true, cancelable: true },
            { ctor: MouseCtor, type: 'mouseenter', bubbles: false, cancelable: false },
            { ctor: MouseCtor, type: 'mousemove', bubbles: true, cancelable: true }
        ];
        for (var i = 0; i < specs.length; i += 1) {
            var spec = specs[i];
            if (typeof spec.ctor !== 'function') {
                continue;
            }
            el.dispatchEvent(new spec.ctor(spec.type, {
                bubbles: spec.bubbles,
                cancelable: spec.cancelable,
                composed: true,
                clientX: coords.x,
                clientY: coords.y,
                view: global
            }));
        }
    }

    function createDomMutationObserver(el, doc) {
        if (typeof global.MutationObserver !== 'function') {
            return null;
        }
        var rootNode = el && typeof el.getRootNode === 'function' ? el.getRootNode() : null;
        var root = (rootNode && rootNode !== doc)
            ? rootNode
            : (doc && (doc.body || doc.documentElement));
        if (!root) {
            return null;
        }
        var observer = new global.MutationObserver(function () {});
        observer.observe(root, { childList: true, subtree: true, attributes: true, attributeOldValue: true });
        return observer;
    }

    function handleHover(req) {
        var resolved = resolveElement(req.element_id);
        if (!resolved.ok) {
            return makeErrorResult(resolved.code, resolved.message);
        }
        var el = resolved.element;
        var doc = resolved.doc || global.document;
        if ((resolved.frameEl && !isVisible(resolved.frameEl, resolved.parentDoc)) || !isVisible(el, doc)) {
            return makeErrorResult('element_not_interactable', 'element is not visible');
        }
        var beforeUrl = currentUrl(global.document);
        var beforeFrameUrl = currentUrl(doc);
        if (typeof el.scrollIntoView === 'function') {
            el.scrollIntoView({ block: 'center', inline: 'nearest' });
        }
        var observer = createDomMutationObserver(el, doc);
        var coords = hoverTargetCoords(el);
        dispatchHoverEvents(el, coords);
        var domChanged = false;
        if (observer) {
            if (typeof observer.takeRecords === 'function') {
                domChanged = observer.takeRecords().length > 0;
            }
            if (typeof observer.disconnect === 'function') {
                observer.disconnect();
            }
        }
        var afterUrl = currentUrl(global.document);
        var afterFrameUrl = currentUrl(doc);
        return {
            status: 'action',
            performed: true,
            navigation_observed: beforeUrl !== afterUrl || beforeFrameUrl !== afterFrameUrl,
            dom_changed: domChanged
        };
    }

    var MAX_DRAG_DELTA = 4000;

    function createDragDataTransfer() {
        if (typeof global.DataTransfer !== 'function') {
            return null;
        }
        try {
            return new global.DataTransfer();
        } catch (_err) {
            return null;
        }
    }

    function dispatchPointerOrMouse(el, type, coords) {
        if (!el || typeof el.dispatchEvent !== 'function') {
            return;
        }
        var MouseCtor = typeof global.MouseEvent === 'function' ? global.MouseEvent : global.Event;
        var isPointer = type.indexOf('pointer') === 0;
        var Ctor = isPointer && typeof global.PointerEvent === 'function' ? global.PointerEvent : MouseCtor;
        if (typeof Ctor !== 'function') {
            return;
        }
        el.dispatchEvent(new Ctor(type, {
            bubbles: true,
            cancelable: true,
            composed: true,
            clientX: coords.x,
            clientY: coords.y,
            button: 0,
            buttons: type === 'pointerup' || type === 'mouseup' ? 0 : 1,
            view: global
        }));
    }

    function dispatchDragEvent(el, type, coords, dataTransfer) {
        if (!el || typeof el.dispatchEvent !== 'function') {
            return;
        }
        var Ctor = typeof global.DragEvent === 'function'
            ? global.DragEvent
            : (typeof global.MouseEvent === 'function' ? global.MouseEvent : global.Event);
        if (typeof Ctor !== 'function') {
            return;
        }
        var init = {
            bubbles: true,
            cancelable: true,
            composed: true,
            clientX: coords.x,
            clientY: coords.y,
            view: global
        };
        if (dataTransfer) {
            init.dataTransfer = dataTransfer;
        }
        el.dispatchEvent(new Ctor(type, init));
    }

    function updateRangeSliderByDelta(el, dx, initialValue) {
        if (getTagName(el) !== 'INPUT' || getInputType(el) !== 'range' || dx === 0) {
            return false;
        }
        var rect = typeof el.getBoundingClientRect === 'function' ? el.getBoundingClientRect() : null;
        var width = rect && rect.width > 0 ? rect.width : 100;
        var minAttr = getAttr(el, 'min');
        var maxAttr = getAttr(el, 'max');
        var min = minAttr !== null && minAttr !== '' && Number.isFinite(Number(minAttr)) ? Number(minAttr) : 0;
        var max = maxAttr !== null && maxAttr !== '' && Number.isFinite(Number(maxAttr)) ? Number(maxAttr) : 100;
        if (max <= min) {
            return false;
        }
        var current = Number(initialValue !== undefined && initialValue !== null ? initialValue : el.value);
        if (!Number.isFinite(current)) {
            current = min + (max - min) / 2;
        }
        var next = current + (dx / width) * (max - min);
        var stepAttr = getAttr(el, 'step');
        var step = stepAttr !== null && stepAttr !== '' && stepAttr !== 'any' && Number(stepAttr) > 0
            ? Number(stepAttr)
            : 1;
        next = min + Math.round((next - min) / step) * step;
        next = Math.max(min, Math.min(max, next));
        var nextStr = String(next);
        if (String(el.value) === nextStr) {
            return false;
        }
        setNativeValue(el, nextStr);
        dispatchInputEvents(el);
        return true;
    }

    function validateDragParams(req) {
        var hasTarget = typeof req.target_element_id === 'string' && req.target_element_id.length > 0;
        if (req.target_element_id !== undefined && req.target_element_id !== null && !hasTarget) {
            return { ok: false, message: 'target_element_id must be a non-empty string' };
        }
        var hasDeltaX = req.delta_x !== undefined && req.delta_x !== null;
        var hasDeltaY = req.delta_y !== undefined && req.delta_y !== null;
        var hasDelta = hasDeltaX || hasDeltaY;
        if (hasTarget === hasDelta) {
            return { ok: false, message: 'drag requires either target_element_id or delta_x/delta_y' };
        }
        var dx = hasDeltaX ? req.delta_x : 0;
        var dy = hasDeltaY ? req.delta_y : 0;
        if (typeof dx !== 'number' || !Number.isInteger(dx) || dx < -MAX_DRAG_DELTA || dx > MAX_DRAG_DELTA) {
            return { ok: false, message: 'delta_x must be an integer between -4000 and 4000' };
        }
        if (typeof dy !== 'number' || !Number.isInteger(dy) || dy < -MAX_DRAG_DELTA || dy > MAX_DRAG_DELTA) {
            return { ok: false, message: 'delta_y must be an integer between -4000 and 4000' };
        }
        return { ok: true, hasTarget: hasTarget, dx: dx, dy: dy };
    }

    function handleDrag(req) {
        var params = validateDragParams(req);
        if (!params.ok) {
            return makeErrorResult('invalid_request', params.message);
        }
        var resolvedSource = resolveInteractableElement(req.source_element_id);
        if (!resolvedSource.ok) {
            return makeErrorResult(resolvedSource.code, resolvedSource.message);
        }
        var sourceEl = resolvedSource.element;
        var targetEl = null;
        if (params.hasTarget) {
            var resolvedTarget = resolveElement(req.target_element_id);
            if (!resolvedTarget.ok) {
                return makeErrorResult(resolvedTarget.code, resolvedTarget.message);
            }
            targetEl = resolvedTarget.element;
            if (!isVisible(targetEl)) {
                return makeErrorResult('element_not_interactable', 'target element is not visible');
            }
        }
        var doc = global.document;
        var beforeUrl = currentUrl(doc);
        if (typeof sourceEl.scrollIntoView === 'function') {
            sourceEl.scrollIntoView({ block: 'center', inline: 'nearest' });
        }
        var sourceCoords = hoverTargetCoords(sourceEl);
        var targetCoords = params.hasTarget
            ? hoverTargetCoords(targetEl)
            : { x: sourceCoords.x + params.dx, y: sourceCoords.y + params.dy };
        var dropTarget = params.hasTarget
            ? targetEl
            : ((doc && typeof doc.elementFromPoint === 'function'
                ? doc.elementFromPoint(targetCoords.x, targetCoords.y)
                : null) || sourceEl);

        var observer = createDomMutationObserver(sourceEl, doc);

        var initialSliderValue = getTagName(sourceEl) === 'INPUT' && getInputType(sourceEl) === 'range'
            ? sourceEl.value
            : null;
        var dataTransfer = createDragDataTransfer();
        dispatchPointerOrMouse(sourceEl, 'pointerdown', sourceCoords);
        dispatchPointerOrMouse(sourceEl, 'mousedown', sourceCoords);
        dispatchDragEvent(sourceEl, 'dragstart', sourceCoords, dataTransfer);
        dispatchPointerOrMouse(dropTarget, 'pointermove', targetCoords);
        dispatchPointerOrMouse(dropTarget, 'mousemove', targetCoords);
        dispatchDragEvent(dropTarget, 'dragenter', targetCoords, dataTransfer);
        dispatchDragEvent(dropTarget, 'dragover', targetCoords, dataTransfer);
        dispatchDragEvent(dropTarget, 'drop', targetCoords, dataTransfer);
        dispatchDragEvent(sourceEl, 'dragend', targetCoords, dataTransfer);
        dispatchPointerOrMouse(dropTarget, 'pointerup', targetCoords);
        dispatchPointerOrMouse(dropTarget, 'mouseup', targetCoords);

        var sliderChanged = updateRangeSliderByDelta(sourceEl, targetCoords.x - sourceCoords.x, initialSliderValue);
        var domChanged = sliderChanged;
        if (observer) {
            if (typeof observer.takeRecords === 'function' && observer.takeRecords().length > 0) {
                domChanged = true;
            }
            if (typeof observer.disconnect === 'function') {
                observer.disconnect();
            }
        }
        var afterUrl = currentUrl(doc);
        return {
            status: 'action',
            performed: true,
            navigation_observed: beforeUrl !== afterUrl,
            dom_changed: domChanged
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
        var doc = resolved.doc || global.document;
        var inputType = getInputType(el);
        var isEditableInput = inputType === 'textarea' || (getTagName(el) === 'INPUT' && !NON_TEXT_INPUT_TYPES[inputType]);
        if (!isEditableInput && !el.isContentEditable) {
            return makeErrorResult('element_not_interactable', 'element does not accept text input');
        }
        var baseline = captureActionBaseline(el, doc, null);
        if (typeof el.focus === 'function') {
            el.focus();
        }
        if (el.isContentEditable) {
            el.textContent = req.clear_first ? req.text : String(el.textContent || '') + req.text;
        } else {
            var nextValue = req.clear_first ? req.text : String(el.value || '') + req.text;
            setNativeValue(el, nextValue);
        }
        dispatchInputEvents(el, {
            inputType: req.clear_first && req.text.length === 0 ? 'deleteContentBackward' : 'insertText',
            data: req.text
        });
        var outcome = finalizeActionEffect(baseline, el, doc, true);
        return {
            status: 'action',
            performed: true,
            navigation_observed: false,
            dom_changed: outcome.domChanged,
            effect: outcome.effect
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
        var baseline = captureActionBaseline(target, doc, null);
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
        var outcome = finalizeActionEffect(baseline, target, doc, false);
        var afterUrl = currentUrl(doc);
        return {
            status: 'action',
            performed: true,
            navigation_observed: beforeUrl !== afterUrl,
            dom_changed: outcome.domChanged,
            effect: outcome.effect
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

    function collectSelectOptions(el, isSelect) {
        if (isSelect && el.options && typeof el.options.length === 'number') {
            return Array.prototype.slice.call(el.options);
        }
        var result = [];
        var stack = el.children ? Array.prototype.slice.call(el.children).reverse() : [];
        while (stack.length > 0) {
            var node = stack.pop();
            var role = (typeof node.getAttribute === 'function' ? node.getAttribute('role') : '') || '';
            if ((isSelect && getTagName(node) === 'OPTION') || (!isSelect && role.toLowerCase() === 'option')) {
                result.push(node);
            }
            if (node.children && node.children.length) {
                for (var j = node.children.length - 1; j >= 0; j -= 1) {
                    stack.push(node.children[j]);
                }
            }
        }
        return result;
    }

    function optionValue(opt) {
        if (typeof opt.value === 'string') {
            return opt.value;
        }
        if (typeof opt.getAttribute === 'function') {
            var v = opt.getAttribute('data-value');
            if (v === null || v === undefined) {
                v = opt.getAttribute('value');
            }
            if (v !== null && v !== undefined) {
                return String(v);
            }
        }
        return '';
    }

    function isOptionDisabled(opt) {
        return opt.disabled === true || (typeof opt.getAttribute === 'function' && (opt.getAttribute('aria-disabled') === 'true' || opt.getAttribute('disabled') !== null));
    }

    function findMatchingOptionIndex(options, req) {
        if (req.index !== undefined && req.index !== null) {
            return req.index < options.length ? req.index : -1;
        }
        var isValue = req.value !== undefined && req.value !== null;
        var target = isValue ? req.value : req.label.trim();
        for (var i = 0; i < options.length; i += 1) {
            var candidate = isValue ? optionValue(options[i]) : String(options[i].label || options[i].text || options[i].textContent || '').trim();
            if (candidate === target) {
                return i;
            }
        }
        return -1;
    }

    function handleSelect(req) {
        var hasValue = req.value !== undefined && req.value !== null;
        var hasLabel = req.label !== undefined && req.label !== null;
        var hasIndex = req.index !== undefined && req.index !== null;
        if ((hasValue ? 1 : 0) + (hasLabel ? 1 : 0) + (hasIndex ? 1 : 0) !== 1) {
            return makeErrorResult('invalid_request', 'select requires exactly one of value, label, or index');
        }
        if ((hasValue && typeof req.value !== 'string') || (hasLabel && typeof req.label !== 'string') || (hasIndex && (typeof req.index !== 'number' || !Number.isInteger(req.index) || req.index < 0))) {
            return makeErrorResult('invalid_request', 'invalid select criterion type');
        }
        var resolved = resolveInteractableElement(req.element_id);
        if (!resolved.ok) {
            return makeErrorResult(resolved.code, resolved.message);
        }
        var el = resolved.element;
        var isSelect = getTagName(el) === 'SELECT';
        var roleAttr = (typeof el.getAttribute === 'function' ? el.getAttribute('role') : null) || '';
        if (!isSelect && roleAttr.toLowerCase() !== 'listbox') {
            return makeErrorResult('element_not_interactable', 'element is not a select or listbox');
        }
        var options = collectSelectOptions(el, isSelect);
        var matchedIndex = findMatchingOptionIndex(options, req);
        if (matchedIndex < 0) {
            return makeErrorResult('invalid_request', 'matching option not found');
        }
        var matchedOpt = options[matchedIndex];
        if (isOptionDisabled(matchedOpt)) {
            return makeErrorResult('element_not_interactable', 'matched option is disabled');
        }
        var doc = resolved.doc || global.document;
        var baseline = captureActionBaseline(el, doc, options);
        if (isSelect) {
            if (!el.multiple) {
                for (var i = 0; i < options.length; i += 1) {
                    options[i].selected = i === matchedIndex;
                }
                el.selectedIndex = matchedIndex;
                setNativeValue(el, optionValue(matchedOpt));
            } else {
                matchedOpt.selected = true;
            }
        } else {
            var multiselect = typeof el.getAttribute === 'function' && el.getAttribute('aria-multiselectable') === 'true';
            for (var j = 0; j < options.length; j += 1) {
                if (typeof options[j].setAttribute === 'function' && (j === matchedIndex || !multiselect)) {
                    options[j].setAttribute('aria-selected', j === matchedIndex ? 'true' : 'false');
                }
            }
        }
        var beforeUrl = currentUrl(global.document);
        var beforeFrameUrl = currentUrl(doc);
        if (typeof el.focus === 'function') {
            el.focus();
        }
        dispatchInputEvents(el);
        var outcome = finalizeActionEffect(baseline, el, doc, true);
        var afterUrl = currentUrl(global.document);
        var afterFrameUrl = currentUrl(doc);
        return {
            status: 'action',
            performed: true,
            navigation_observed: beforeUrl !== afterUrl || beforeFrameUrl !== afterFrameUrl,
            dom_changed: outcome.domChanged,
            effect: outcome.effect
        };
    }

    function documentText(doc) {
        var root = doc ? (doc.body || doc.documentElement) : null;
        if (!root) {
            return null;
        }
        if (typeof root.innerText === 'string') {
            return root.innerText;
        }
        return typeof root.textContent === 'string' ? root.textContent : '';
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
            if (resolved.frameEl && !isVisible(resolved.frameEl, resolved.parentDoc)) {
                return { ok: true, satisfied: false };
            }
            return { ok: true, satisfied: isVisible(resolved.element, resolved.doc) };
        }
        if (condition.condition === 'element_enabled') {
            var resolvedEnabled = resolveElement(condition.element_id);
            if (!resolvedEnabled.ok) {
                return { ok: true, satisfied: false };
            }
            return { ok: true, satisfied: isEnabled(resolvedEnabled.element) };
        }
        if (condition.condition === 'text_present' || condition.condition === 'text_gone') {
            if (typeof condition.text !== 'string' || condition.text.trim().length === 0) {
                return { ok: false, code: 'invalid_request', message: 'text must not be empty' };
            }
            var pageText = documentText(doc);
            if (pageText === null) {
                return { ok: true, satisfied: false };
            }
            var found = pageText.indexOf(condition.text) !== -1;
            return {
                ok: true,
                satisfied: condition.condition === 'text_present' ? found : !found
            };
        }
        if (condition.condition === 'url_matches') {
            if (typeof condition.pattern !== 'string' || condition.pattern.trim().length === 0) {
                return { ok: false, code: 'invalid_request', message: 'pattern must not be empty' };
            }
            var url = currentUrl(doc);
            return { ok: true, satisfied: url.indexOf(condition.pattern) !== -1 };
        }
        if (condition.condition === 'network_idle') {
            var idleMs = condition.idle_ms === undefined ? 500 : Number(condition.idle_ms);
            if (!Number.isFinite(idleMs) || idleMs < 100 || idleMs > 5000) {
                return { ok: false, code: 'invalid_request', message: 'idle_ms out of bounds' };
            }
            if (state.inFlightRequests > 0) {
                return { ok: true, satisfied: false };
            }
            var idleSince = state.lastNetworkActivityAt || state.initializedAt;
            var elapsed = Date.now() - idleSince;
            return { ok: true, satisfied: elapsed >= idleMs };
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
            case 'hover':
                return handleHover(op);
            case 'drag':
                return handleDrag(op);
            case 'type':
                return handleType(op);
            case 'press_key':
                return handlePressKey(op);
            case 'scroll':
                return handleScroll(op);
            case 'select':
                return handleSelect(op);
            case 'upload_file':
                return handleUploadFile(op);
            case 'wait':
                return handleWaitSync(op);
            case 'read':
                return handleRead(op);
            case 'screenshot_metrics':
                return collectScreenshotMetrics(op);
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

    var MUTATION_THROTTLE_MS = 100;

    function clearPendingMutationState() {
        state.domDirty = false;
        state.mutationPending = false;
        state.mutationPendingSignificant = false;
        if (state.mutationThrottleTimer !== null) {
            if (typeof global.clearTimeout === 'function') {
                global.clearTimeout(state.mutationThrottleTimer);
            }
            state.mutationThrottleTimer = null;
        }
    }

    function setRevision(revision, preserveRegistry) {
        if (typeof revision === 'number' && Number.isInteger(revision) && revision >= 1) {
            state.revision = revision;
            clearPendingMutationState();
            if (!preserveRegistry) {
                state.registry.clear();
            }
        }
    }

    function isSignificantMutation(mutation) {
        if (!mutation) {
            return false;
        }
        if (mutation.type === 'childList') {
            return true;
        }
        if (mutation.type === 'attributes') {
            var attr = mutation.attributeName;
            return attr === 'hidden' || attr === 'disabled' || attr === 'aria-disabled' || attr === 'aria-hidden';
        }
        return false;
    }

    function flushMutationEvent() {
        var significant = state.mutationPendingSignificant;
        state.mutationPending = false;
        state.mutationPendingSignificant = false;
        state.lastMutationEmitAt = Date.now();
        emitEvent({ event: 'dom_mutated', significant: significant });
    }

    function scheduleMutationEvent(mutations) {
        if (mutations && mutations.length) {
            for (var i = 0; i < mutations.length; i++) {
                if (isSignificantMutation(mutations[i])) {
                    state.domDirty = true;
                    state.mutationPendingSignificant = true;
                    break;
                }
            }
        }
        if (state.mutationPending || state.mutationThrottleTimer !== null) {
            return;
        }
        var now = Date.now();
        var elapsed = state.lastMutationEmitAt === 0 ? MUTATION_THROTTLE_MS : now - state.lastMutationEmitAt;
        if (elapsed >= MUTATION_THROTTLE_MS) {
            state.mutationPending = true;
            if (typeof global.queueMicrotask === 'function') {
                global.queueMicrotask(flushMutationEvent);
            } else {
                flushMutationEvent();
            }
            return;
        }
        if (typeof global.setTimeout === 'function') {
            var delay = Math.max(1, MUTATION_THROTTLE_MS - elapsed);
            state.mutationThrottleTimer = global.setTimeout(function () {
                state.mutationThrottleTimer = null;
                flushMutationEvent();
            }, delay);
        }
    }

    function emitDomReady(doc) {
        emitEvent({
            event: 'dom_ready',
            url: currentUrl(doc),
            title: String((doc && doc.title) || '')
        });
    }

    function emitLoadComplete(doc) {
        emitEvent({
            event: 'load_complete',
            url: currentUrl(doc),
            title: String((doc && doc.title) || '')
        });
    }

    function installDocumentLifecycleListeners() {
        if (state.docListenersInstalled) {
            return;
        }
        state.docListenersInstalled = true;
        var doc = global.document;
        if (!doc || typeof doc.addEventListener !== 'function') {
            return;
        }
        if (doc.readyState === 'complete') {
            emitDomReady(doc);
            emitLoadComplete(doc);
            return;
        }
        if (doc.readyState === 'interactive') {
            emitDomReady(doc);
        } else {
            doc.addEventListener('DOMContentLoaded', function () {
                emitDomReady(doc);
            });
        }
        if (typeof global.addEventListener === 'function') {
            global.addEventListener('load', function () {
                emitLoadComplete(global.document);
            });
        }
    }

    function installLifecycleListeners() {
        installDocumentLifecycleListeners();
        var doc = global.document;
        if (typeof global.addEventListener === 'function') {
            global.addEventListener('beforeunload', function () {
                emitEvent({ event: 'navigation_started', url: currentUrl(doc) });
            });
        }
        if (typeof global.MutationObserver === 'function' && doc && (doc.body || doc.documentElement)) {
            var observer = new global.MutationObserver(function (mutations) {
                scheduleMutationEvent(mutations);
            });
            observer.observe(doc.body || doc.documentElement, {
                childList: true,
                subtree: true,
                attributes: true,
                attributeFilter: ['style', 'class', 'hidden', 'disabled', 'aria-disabled', 'aria-hidden']
            });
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
            setRevision(opts.revision, Boolean(opts.preserveRegistry));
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

    if (global.ipc && typeof global.ipc.postMessage === 'function') {
        installDocumentLifecycleListeners();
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
        },
        getNetworkState: function () {
            return {
                in_flight: state.inFlightRequests,
                last_activity_at: state.lastNetworkActivityAt
            };
        },
        getPageScrollDimensions: getPageScrollDimensions,
        getElementViewportRect: getElementViewportRect
    };
})(typeof globalThis !== 'undefined' ? globalThis : window);
