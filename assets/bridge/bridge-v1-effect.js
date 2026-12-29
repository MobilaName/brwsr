    var MAX_EFFECT_ARIA_CHANGES = 16;
    var MAX_EFFECT_NEW_POPUPS = 8;
    var MAX_EFFECT_TEXT_LEN = 256;
    var MAX_POPUP_SCAN_NODES = 1000;
    var TRACKED_ARIA_ATTRS = [
        'aria-selected',
        'aria-expanded',
        'aria-pressed',
        'aria-checked',
        'aria-current',
        'aria-disabled',
        'aria-hidden'
    ];
    var POPUP_ROLES = {
        dialog: true,
        alertdialog: true,
        listbox: true,
        menu: true,
        grid: true
    };

    function clampEffectText(val) {
        if (val === null || val === undefined) {
            return null;
        }
        var s = String(val);
        return s.length > MAX_EFFECT_TEXT_LEN ? s.slice(0, MAX_EFFECT_TEXT_LEN) : s;
    }

    function readRawTargetValue(el) {
        if (!el) {
            return null;
        }
        if (el.isContentEditable) {
            return String(el.textContent || '');
        }
        return typeof el.value === 'string' ? el.value : null;
    }

    function readSafeValueAfter(el) {
        if (!el || (typeof isSensitiveElement === 'function' && isSensitiveElement(el))) {
            return null;
        }
        var tag = getTagName(el);
        var inputType = getInputType(el);
        if (el.isContentEditable) {
            return clampEffectText(el.textContent || '');
        }
        var isValueControl = (tag === 'INPUT' && !NON_TEXT_INPUT_TYPES[inputType]) || tag === 'TEXTAREA' || tag === 'SELECT';
        if (!isValueControl || typeof el.value !== 'string') {
            return null;
        }
        return clampEffectText(el.value);
    }

    function readTrackedAttrs(el) {
        var out = {};
        if (!el) {
            return out;
        }
        for (var i = 0; i < TRACKED_ARIA_ATTRS.length; i += 1) {
            var attr = TRACKED_ARIA_ATTRS[i];
            out[attr] = getAttr(el, attr);
        }
        return out;
    }

    function isElementAttached(el, doc) {
        if (!el || el.isConnected === false) {
            return false;
        }
        var root = doc && (doc.body || doc.documentElement);
        if (!root) {
            return true;
        }
        if (typeof root.contains === 'function') {
            return root.contains(el);
        }
        var stack = [root];
        var visited = 0;
        while (stack.length > 0 && visited < 2000) {
            var node = stack.pop();
            visited += 1;
            if (node === el) {
                return true;
            }
            if (node && node.children && node.children.length) {
                for (var i = node.children.length - 1; i >= 0; i -= 1) {
                    stack.push(node.children[i]);
                }
            }
        }
        return visited >= 2000;
    }

    function readTargetSnapshot(el, doc) {
        if (!el) {
            return null;
        }
        return {
            isConnected: isElementAttached(el, doc),
            checked: typeof el.checked === 'boolean' ? el.checked : null,
            selected: typeof el.selected === 'boolean' ? el.selected : null,
            selectedIndex: typeof el.selectedIndex === 'number' ? el.selectedIndex : null,
            disabled: Boolean(el.disabled),
            value: readRawTargetValue(el),
            attrs: readTrackedAttrs(el)
        };
    }

    function isPopupElement(node) {
        var role = (getAttr(node, 'role') || '').toLowerCase();
        if (POPUP_ROLES[role]) {
            return true;
        }
        if (getTagName(node) === 'DIALOG' && node.open) {
            return true;
        }
        return getAttr(node, 'aria-modal') === 'true';
    }

    function collectVisiblePopups(doc) {
        var root = doc && (doc.body || doc.documentElement);
        if (!root) {
            return [];
        }
        var popups = [];
        var stack = [root];
        var visited = 0;
        while (stack.length > 0 && visited < MAX_POPUP_SCAN_NODES) {
            var node = stack.pop();
            visited += 1;
            if (!node) {
                continue;
            }
            if (isPopupElement(node) && (typeof isVisible !== 'function' || isVisible(node, doc))) {
                popups.push(node);
            }
            if (node.children && node.children.length) {
                for (var i = node.children.length - 1; i >= 0; i -= 1) {
                    stack.push(node.children[i]);
                }
            }
        }
        return popups;
    }

    function describePopup(node, doc) {
        var role = (getAttr(node, 'role') || '').toLowerCase() || getTagName(node).toLowerCase();
        var name = typeof computeAccessibleName === 'function'
            ? computeAccessibleName(node, doc, role, 128, false)
            : getAttr(node, 'aria-label');
        return clampEffectText(name ? role + ': ' + name : role);
    }

    function captureActionBaseline(el, doc, extraNodes) {
        var extraSnapshots = [];
        if (extraNodes && extraNodes.length) {
            for (var i = 0; i < extraNodes.length; i += 1) {
                extraSnapshots.push({
                    node: extraNodes[i],
                    attrs: readTrackedAttrs(extraNodes[i])
                });
            }
        }
        return {
            beforeActive: doc ? doc.activeElement : null,
            beforeTarget: readTargetSnapshot(el, doc),
            beforeExtra: extraSnapshots,
            beforePopups: collectVisiblePopups(doc),
            observer: createDomMutationObserver(el || (doc && doc.body), doc)
        };
    }

    function didTargetStateChange(before, el, doc) {
        if (!before || !el) {
            return false;
        }
        var after = readTargetSnapshot(el, doc);
        if (before.isConnected !== after.isConnected) {
            return true;
        }
        if (before.checked !== after.checked || before.selected !== after.selected ||
            before.selectedIndex !== after.selectedIndex || before.disabled !== after.disabled ||
            before.value !== after.value) {
            return true;
        }
        for (var i = 0; i < TRACKED_ARIA_ATTRS.length; i += 1) {
            var attr = TRACKED_ARIA_ATTRS[i];
            if (before.attrs[attr] !== after.attrs[attr]) {
                return true;
            }
        }
        return false;
    }

    function pushAriaChange(changes, seen, targetNode, attr, beforeVal, afterVal, doc) {
        if (changes.length >= MAX_EFFECT_ARIA_CHANGES || beforeVal === afterVal) {
            return;
        }
        var targetLabel = describePopup(targetNode, doc);
        var key = (targetLabel || '') + '|' + attr + '|' + String(afterVal);
        if (seen[key]) {
            return;
        }
        seen[key] = true;
        changes.push({
            target: targetLabel,
            attribute: clampEffectText(attr),
            before: clampEffectText(beforeVal),
            after: clampEffectText(afterVal)
        });
    }

    function collectAriaChanges(baseline, el, records, doc) {
        var changes = [];
        var seen = {};
        if (baseline.beforeTarget && el) {
            for (var i = 0; i < TRACKED_ARIA_ATTRS.length; i += 1) {
                var attr = TRACKED_ARIA_ATTRS[i];
                pushAriaChange(changes, seen, el, attr, baseline.beforeTarget.attrs[attr], getAttr(el, attr), doc);
            }
        }
        for (var j = 0; j < baseline.beforeExtra.length; j += 1) {
            var entry = baseline.beforeExtra[j];
            for (var k = 0; k < TRACKED_ARIA_ATTRS.length; k += 1) {
                var exAttr = TRACKED_ARIA_ATTRS[k];
                pushAriaChange(changes, seen, entry.node, exAttr, entry.attrs[exAttr], getAttr(entry.node, exAttr), doc);
            }
        }
        for (var r = 0; r < records.length; r += 1) {
            var rec = records[r];
            if (!rec || rec.type !== 'attributes' || !rec.attributeName || rec.attributeName.indexOf('aria-') !== 0) {
                continue;
            }
            if (typeof isSensitiveElement === 'function' && isSensitiveElement(rec.target)) {
                continue;
            }
            pushAriaChange(changes, seen, rec.target, rec.attributeName, rec.oldValue || null, getAttr(rec.target, rec.attributeName), doc);
        }
        return changes;
    }

    function collectNewPopups(baseline, doc) {
        var afterPopups = collectVisiblePopups(doc);
        var out = [];
        for (var i = 0; i < afterPopups.length && out.length < MAX_EFFECT_NEW_POPUPS; i += 1) {
            if (baseline.beforePopups.indexOf(afterPopups[i]) === -1) {
                out.push(describePopup(afterPopups[i], doc));
            }
        }
        return out;
    }

    function finalizeActionEffect(baseline, el, doc, forceDomChanged) {
        var records = [];
        if (baseline.observer) {
            if (typeof baseline.observer.takeRecords === 'function') {
                records = baseline.observer.takeRecords() || [];
            }
            if (typeof baseline.observer.disconnect === 'function') {
                baseline.observer.disconnect();
            }
        }
        var targetStateChanged = didTargetStateChange(baseline.beforeTarget, el, doc);
        var domChanged = records.length > 0 || Boolean(forceDomChanged);
        return {
            domChanged: domChanged,
            effect: {
                target_state_changed: targetStateChanged,
                aria_changes: collectAriaChanges(baseline, el, records, doc),
                value_after: readSafeValueAfter(el),
                focus_changed: (doc ? doc.activeElement : null) !== baseline.beforeActive,
                new_popups: collectNewPopups(baseline, doc)
            }
        };
    }
