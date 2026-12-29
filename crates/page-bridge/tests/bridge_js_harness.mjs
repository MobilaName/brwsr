import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const bridgePath = path.resolve(__dirname, '../../../assets/bridge/bridge-v1.js');
const snapshotPath = path.resolve(__dirname, '../../../assets/bridge/bridge-v1-snapshot.js');
const screenshotPath = path.resolve(__dirname, '../../../assets/bridge/bridge-v1-screenshot.js');
const effectPath = path.resolve(__dirname, '../../../assets/bridge/bridge-v1-effect.js');
const interactionsPath = path.resolve(__dirname, '../../../assets/bridge/bridge-v1-interactions.js');
const bridgeSource =
    fs.readFileSync(bridgePath, 'utf8') +
    '\n' +
    fs.readFileSync(snapshotPath, 'utf8') +
    '\n' +
    fs.readFileSync(screenshotPath, 'utf8') +
    '\n' +
    fs.readFileSync(effectPath, 'utf8') +
    '\n' +
    fs.readFileSync(interactionsPath, 'utf8');

class MockElement {
    attachShadow(init) {
        const root = { children: [], querySelectorAll() { return []; }, getElementById() { return null; } };
        if (!init || init.mode === 'open') {
            this.shadowRoot = root;
        }
        return root;
    }
}

function createElement(tagName, attrs = {}, props = {}) {
    const el = Object.assign(new MockElement(), {
        tagName: tagName.toUpperCase(),
        attributes: { ...attrs },
        children: [],
        style: {},
        dataset: props.dataset || {},
        hidden: Boolean(props.hidden),
        disabled: Boolean(props.disabled),
        checked: Boolean(props.checked),
        selected: Boolean(props.selected),
        isConnected: props.isConnected !== undefined ? props.isConnected : true,
        isContentEditable: Boolean(props.isContentEditable),
        type: props.type || attrs.type || '',
        value: props.value !== undefined ? props.value : '',
        textContent: props.textContent || '',
        multiple: Boolean(props.multiple),
        clickedCount: 0,
        focused: false,
        scrolledIntoView: false,
        dispatchedEvents: [],
        dispatchedEventObjects: [],
        getAttribute(name) {
            return Object.prototype.hasOwnProperty.call(this.attributes, name)
                ? String(this.attributes[name])
                : null;
        },
        setAttribute(name, value) {
            this.attributes[name] = String(value);
        },
        hasAttribute(name) {
            return Object.prototype.hasOwnProperty.call(this.attributes, name);
        },
        closest() {
            return null;
        },
        scrollIntoView() {
            this.scrolledIntoView = true;
        },
        focus() {
            this.focused = true;
        },
        click() {
            this.clickedCount += 1;
        },
        dispatchEvent(ev) {
            this.dispatchedEvents.push(ev.type);
            this.dispatchedEventObjects.push(ev);
        },
        appendChild(child) {
            this.children.push(child);
            return child;
        },
    // Close the object literal
    });
    return el;
}

const listeners = new Map();
let mutationCallback = null;
const emitted = [];

const heading = createElement('h1', { id: 'title-lbl' }, { textContent: 'Checkout Form' });
const emailLabel = createElement('label', { for: 'email-input' }, { textContent: 'Email Address' });
const emailInput = createElement(
    'input',
    { id: 'email-input', type: 'email', name: 'email' },
    { value: 'alice@example.test' }
);
const passwordInput = createElement(
    'input',
    { id: 'pw', type: 'password', name: 'password' },
    { value: 'hunter2-secret' }
);
const cardInput = createElement(
    'input',
    { id: 'cc', type: 'text', autocomplete: 'cc-number' },
    { value: '4111222233334444' }
);
const cvvInput = createElement(
    'input',
    { id: 'cvv', type: 'text', name: 'cvv' },
    { value: '999-cvv' }
);
const underscorePwInput = createElement(
    'input',
    { id: 'u_pw', type: 'text', name: 'user_password' },
    { value: 'underscore-secret-pw' }
);
const underscoreCvvInput = createElement(
    'input',
    { id: 'card_cvv', type: 'text', name: 'card_cvv' },
    { value: 'underscore-secret-cvv' }
);
const sensitiveParagraph = createElement(
    'p',
    { id: 'secret-p' },
    { textContent: 'top-secret-pin-4321', dataset: { sensitive: 'true' } }
);
const throwingBtn = createElement(
    'button',
    { id: 'throwing-btn' },
    { textContent: 'Explode' }
);
throwingBtn.click = () => {
    throw new Error('page script threw boom at secret_stack_frame');
};
const hiddenParent = createElement('div', { 'aria-hidden': 'true' });
const nestedHiddenBtn = createElement(
    'button',
    { id: 'nested-hidden-btn' },
    { textContent: 'Nested Hidden' }
);
hiddenParent.appendChild(nestedHiddenBtn);
const rememberCheckbox = createElement(
    'input',
    { id: 'remember', type: 'checkbox', 'aria-label': 'Remember me' },
    { checked: true }
);
const disabledBtn = createElement(
    'button',
    { id: 'disabled-btn' },
    { textContent: 'Disabled', disabled: true }
);
const hiddenBtn = createElement(
    'button',
    { id: 'hidden-btn', 'aria-hidden': 'true' },
    { textContent: 'Hidden' }
);
const submitBtn = createElement(
    'button',
    { id: 'submit-btn' },
    { textContent: 'Pay Now' }
);
const countrySelectOpt0 = createElement('option', { value: 'us' }, { value: 'us', text: 'United States', textContent: 'United States', selected: true });
const countrySelectOpt1 = createElement('option', { value: 'ca' }, { value: 'ca', text: 'Canada', textContent: 'Canada', selected: false });
const countrySelectOpt2 = createElement('option', { value: 'uk' }, { value: 'uk', text: 'United Kingdom', textContent: 'United Kingdom', selected: false });
const countrySelect = createElement(
    'select',
    { id: 'country-select', 'aria-label': 'Country' },
    {
        value: 'us',
        selectedIndex: 0,
        multiple: false,
        options: [countrySelectOpt0, countrySelectOpt1, countrySelectOpt2],
    }
);
countrySelect.appendChild(countrySelectOpt0);
countrySelect.appendChild(countrySelectOpt1);
countrySelect.appendChild(countrySelectOpt2);

const listboxOpt0 = createElement('div', { role: 'option', 'data-value': 'sm', 'aria-selected': 'true' }, { textContent: 'Small' });
const listboxOpt1 = createElement('div', { role: 'option', 'data-value': 'md', 'aria-selected': 'false' }, { textContent: 'Medium' });
const listboxOpt2 = createElement('div', { role: 'option', 'data-value': 'lg', 'aria-selected': 'false' }, { textContent: 'Large' });
const sizeListbox = createElement('div', { id: 'size-listbox', role: 'listbox', 'aria-label': 'Size' });
sizeListbox.appendChild(listboxOpt0);
sizeListbox.appendChild(listboxOpt1);
sizeListbox.appendChild(listboxOpt2);

const hiddenInput = createElement('input', { type: 'hidden', name: 'csrf' }, { value: 'tok' });
const scriptTag = createElement('script', {}, { textContent: 'console.log(1);' });

const body = createElement('body');
for (const child of [
    heading,
    emailLabel,
    emailInput,
    passwordInput,
    cardInput,
    cvvInput,
    underscorePwInput,
    underscoreCvvInput,
    sensitiveParagraph,
    throwingBtn,
    hiddenParent,
    rememberCheckbox,
    disabledBtn,
    hiddenBtn,
    submitBtn,
    countrySelect,
    sizeListbox,
    hiddenInput,
    scriptTag,
]) {
    body.appendChild(child);
}

const allElements = [
    body,
    heading,
    emailLabel,
    emailInput,
    passwordInput,
    cardInput,
    cvvInput,
    underscorePwInput,
    underscoreCvvInput,
    sensitiveParagraph,
    throwingBtn,
    hiddenParent,
    nestedHiddenBtn,
    rememberCheckbox,
    disabledBtn,
    hiddenBtn,
    submitBtn,
    countrySelect,
    sizeListbox,
    hiddenInput,
    scriptTag,
];

const sandbox = {
    Map,
    Set,
    WeakSet,
    Element: MockElement,
    Number,
    String,
    Boolean,
    Array,
    Object,
    JSON,
    Math,
    location: { href: 'https://checkout.example.test/pay' },
    scrollCalls: [],
    scrollBy(dx, dy) {
        this.scrollCalls.push([dx, dy]);
    },
    Event: class MockEvent {
        constructor(type, opts) {
            this.type = type;
            this.opts = opts;
        }
    },
    KeyboardEvent: class MockKeyboardEvent {
        constructor(type, opts = {}) {
            this.type = type;
            this.key = opts.key || '';
            this.code = opts.code || '';
            this.ctrlKey = Boolean(opts.ctrlKey);
            this.altKey = Boolean(opts.altKey);
            this.shiftKey = Boolean(opts.shiftKey);
            this.metaKey = Boolean(opts.metaKey);
            this.bubbles = Boolean(opts.bubbles);
            this.cancelable = Boolean(opts.cancelable);
        }
    },
    PointerEvent: class MockPointerEvent {
        constructor(type, opts = {}) {
            this.type = type;
            this.bubbles = Boolean(opts.bubbles);
            this.cancelable = Boolean(opts.cancelable);
            this.composed = Boolean(opts.composed);
            this.clientX = opts.clientX || 0;
            this.clientY = opts.clientY || 0;
        }
    },
    MouseEvent: class MockMouseEvent {
        constructor(type, opts = {}) {
            this.type = type;
            this.bubbles = Boolean(opts.bubbles);
            this.cancelable = Boolean(opts.cancelable);
            this.composed = Boolean(opts.composed);
            this.clientX = opts.clientX || 0;
            this.clientY = opts.clientY || 0;
        }
    },
    MutationObserver: class MockMutationObserver {
        constructor(cb) {
            mutationCallback = cb;
            this.records = [];
            sandbox.__activeHoverObserver = this;
        }
        observe() {}
        takeRecords() {
            return this.records.splice(0, this.records.length);
        }
        disconnect() {}
    },
    addEventListener(name, fn) {
        listeners.set(name, fn);
    },
    queueMicrotask(fn) {
        fn();
    },
    document: {
        URL: 'https://checkout.example.test/pay',
        title: 'Checkout',
        readyState: 'complete',
        body,
        documentElement: body,
        getElementById(id) {
            return allElements.find((e) => e.getAttribute('id') === id) || null;
        },
        querySelectorAll(sel) {
            return allElements.filter((e) => e.tagName.toLowerCase() === sel.toLowerCase());
        },
        addEventListener(name, fn) {
            listeners.set(`doc:${name}`, fn);
        },
    },
};
sandbox.globalThis = sandbox;

vm.runInNewContext(bridgeSource, sandbox);
const bridge = sandbox.__agentBridge;
assert.ok(bridge, '__agentBridge must be attached to global');

bridge.init({
    revision: 1,
    postMessage(raw) {
        emitted.push(raw);
    },
});

// Trigger mutation and beforeunload events.
assert.ok(mutationCallback, 'MutationObserver should be registered');
mutationCallback([{ type: 'childList' }]);
listeners.get('beforeunload')();

// 1. Snapshot with include_non_interactive: false
const snapRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_snap_1',
        revision: 1,
        op: {
            op: 'snapshot',
            include_non_interactive: false,
            max_elements: 50,
            max_text_len: 100,
            max_depth: 10,
        },
    },
});
emitted.push(snapRaw);
const snapMsg = JSON.parse(snapRaw);
const elements = snapMsg.payload.result.elements;
assert.equal(elements.length, 17, 'hidden input and script must be excluded');

const byName = Object.fromEntries(elements.map((e) => [e.name, e]));
assert.equal(byName['Email Address'].sensitive, false);
assert.equal(byName['Email Address'].value, 'alice@example.test');
assert.equal(byName['Email Address'].role, 'textbox');

// Sensitive masking assertions (including underscore-separated names/ids)
const pwElem = elements.find((e) => e.input_type === 'password');
assert.ok(pwElem, 'password element must be discovered');
assert.equal(pwElem.sensitive, true);
assert.equal(pwElem.value, null);
assert.equal(pwElem.text, null);

const ccElem = elements.find((e) => e.bridge_id === elements[2].bridge_id);
assert.equal(ccElem.sensitive, true);
assert.equal(ccElem.value, null);

const cvvElem = elements.find((e) => e.bridge_id === elements[3].bridge_id);
assert.equal(cvvElem.sensitive, true);
assert.equal(cvvElem.value, null);

const uPwElem = elements.find((e) => e.bridge_id === elements[4].bridge_id);
assert.equal(uPwElem.sensitive, true);
assert.equal(uPwElem.value, null);

const uCvvElem = elements.find((e) => e.bridge_id === elements[5].bridge_id);
assert.equal(uCvvElem.sensitive, true);
assert.equal(uCvvElem.value, null);

assert.equal(byName['Nested Hidden'].visible, false);

assert.equal(byName['Remember me'].checked, true);
assert.equal(byName['Disabled'].enabled, false);
assert.equal(byName['Hidden'].visible, false);

// 2. Click interaction
const clickRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_click_1',
        revision: 1,
        op: { op: 'click', element_id: byName['Pay Now'].bridge_id },
    },
});
emitted.push(clickRaw);
assert.equal(submitBtn.clickedCount, 1);

// 3. Type interaction
const typeRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_type_1',
        revision: 1,
        op: {
            op: 'type',
            element_id: byName['Email Address'].bridge_id,
            text: 'bob@example.test',
            clear_first: true,
        },
    },
});
emitted.push(typeRaw);
assert.equal(emailInput.value, 'bob@example.test');
assert.deepEqual(emailInput.dispatchedEvents, ['input', 'change']);

// 3b. PressKey interaction (targeted element + modifiers, and focused element without element_id)
emailInput.focused = false;
emailInput.dispatchedEvents = [];
emailInput.dispatchedEventObjects = [];
const pressKeyTargetRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_press_key_1',
        revision: 1,
        op: {
            op: 'press_key',
            key: 'Enter',
            modifiers: ['Meta', 'Shift'],
            element_id: byName['Email Address'].bridge_id,
        },
    },
});
emitted.push(pressKeyTargetRaw);
assert.equal(JSON.parse(pressKeyTargetRaw).payload.result.status, 'action');
assert.equal(emailInput.focused, true);
assert.deepEqual(emailInput.dispatchedEvents, ['keydown', 'keypress', 'keyup']);
assert.equal(emailInput.dispatchedEventObjects[0].key, 'Enter');
assert.equal(emailInput.dispatchedEventObjects[0].metaKey, true);
assert.equal(emailInput.dispatchedEventObjects[0].shiftKey, true);
assert.equal(emailInput.dispatchedEventObjects[0].ctrlKey, false);
assert.equal(emailInput.dispatchedEventObjects[0].altKey, false);

sandbox.document.activeElement = submitBtn;
submitBtn.dispatchedEvents = [];
submitBtn.dispatchedEventObjects = [];
const pressKeyActiveRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_press_key_2',
        revision: 1,
        op: {
            op: 'press_key',
            key: 'Escape',
        },
    },
});
emitted.push(pressKeyActiveRaw);
assert.equal(JSON.parse(pressKeyActiveRaw).payload.result.status, 'action');
assert.deepEqual(submitBtn.dispatchedEvents, ['keydown', 'keypress', 'keyup']);
assert.equal(submitBtn.dispatchedEventObjects[0].key, 'Escape');
assert.equal(submitBtn.dispatchedEventObjects[0].metaKey, false);

submitBtn.dispatchedEvents = [];
submitBtn.dispatchedEventObjects = [];
const pressKeySpaceRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_press_key_space',
        revision: 1,
        op: {
            op: 'press_key',
            key: 'Space',
        },
    },
});
emitted.push(pressKeySpaceRaw);
assert.equal(JSON.parse(pressKeySpaceRaw).payload.result.status, 'action');
assert.deepEqual(submitBtn.dispatchedEvents, ['keydown', 'keypress', 'keyup']);
assert.equal(submitBtn.dispatchedEventObjects[0].key, ' ');
assert.equal(submitBtn.dispatchedEventObjects[0].code, 'Space');
sandbox.document.activeElement = null;

// 4. Scroll interaction
const scrollRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_scroll_1',
        revision: 1,
        op: { op: 'scroll', direction: 'down', amount: 250 },
    },
});
emitted.push(scrollRaw);
assert.deepEqual(sandbox.scrollCalls, [[0, 250]]);

// 4b. Select interactions (<select> by value, label, index; [role="listbox"]; errors)
countrySelect.dispatchedEvents = [];
const selectByValueRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_select_val',
        revision: 1,
        op: { op: 'select', element_id: byName['Country'].bridge_id, value: 'ca' },
    },
});
emitted.push(selectByValueRaw);
assert.equal(JSON.parse(selectByValueRaw).payload.result.status, 'action');
assert.equal(countrySelect.value, 'ca');
assert.equal(countrySelect.selectedIndex, 1);
assert.equal(countrySelectOpt1.selected, true);
assert.equal(countrySelectOpt0.selected, false);
assert.deepEqual(countrySelect.dispatchedEvents, ['input', 'change']);

countrySelect.dispatchedEvents = [];
const selectByLabelRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_select_lbl',
        revision: 1,
        op: { op: 'select', element_id: byName['Country'].bridge_id, label: 'United Kingdom' },
    },
});
emitted.push(selectByLabelRaw);
assert.equal(JSON.parse(selectByLabelRaw).payload.result.status, 'action');
assert.equal(countrySelect.value, 'uk');
assert.equal(countrySelect.selectedIndex, 2);
assert.deepEqual(countrySelect.dispatchedEvents, ['input', 'change']);

countrySelect.dispatchedEvents = [];
const selectByIndexRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_select_idx',
        revision: 1,
        op: { op: 'select', element_id: byName['Country'].bridge_id, index: 0 },
    },
});
emitted.push(selectByIndexRaw);
assert.equal(JSON.parse(selectByIndexRaw).payload.result.status, 'action');
assert.equal(countrySelect.value, 'us');
assert.equal(countrySelect.selectedIndex, 0);
assert.deepEqual(countrySelect.dispatchedEvents, ['input', 'change']);

sizeListbox.dispatchedEvents = [];
const selectListboxRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_select_listbox',
        revision: 1,
        op: { op: 'select', element_id: byName['Size'].bridge_id, label: 'Large' },
    },
});
emitted.push(selectListboxRaw);
assert.equal(JSON.parse(selectListboxRaw).payload.result.status, 'action');
assert.equal(listboxOpt0.getAttribute('aria-selected'), 'false');
assert.equal(listboxOpt2.getAttribute('aria-selected'), 'true');
assert.deepEqual(sizeListbox.dispatchedEvents, ['input', 'change']);

const selectBadOptionRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_select_bad_opt',
        revision: 1,
        op: { op: 'select', element_id: byName['Country'].bridge_id, value: 'mars' },
    },
});
emitted.push(selectBadOptionRaw);
assert.equal(JSON.parse(selectBadOptionRaw).payload.result.status, 'error');

const selectNonSelectRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_select_non_select',
        revision: 1,
        op: { op: 'select', element_id: byName['Pay Now'].bridge_id, index: 0 },
    },
});
emitted.push(selectNonSelectRaw);
assert.equal(JSON.parse(selectNonSelectRaw).payload.result.status, 'error');
assert.equal(JSON.parse(selectNonSelectRaw).payload.result.code, 'element_not_interactable');

// 5. Wait interactions (satisfied + timeout)
const waitOkRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_wait_1',
        revision: 1,
        op: { op: 'wait', condition: { condition: 'dom_ready' }, timeout_ms: 1000 },
    },
});
emitted.push(waitOkRaw);
assert.equal(JSON.parse(waitOkRaw).payload.result.status, 'action');

const waitTimeoutRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_wait_2',
        revision: 1,
        op: {
            op: 'wait',
            condition: { condition: 'element_visible', element_id: byName['Hidden'].bridge_id },
            timeout_ms: 10,
        },
    },
});
emitted.push(waitTimeoutRaw);
assert.equal(JSON.parse(waitTimeoutRaw).payload.result.code, 'timeout');

// 6. Non-interactable & stale revision & invalid request errors
const disabledClickRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_err_disabled',
        revision: 1,
        op: { op: 'click', element_id: byName['Disabled'].bridge_id },
    },
});
emitted.push(disabledClickRaw);
assert.equal(JSON.parse(disabledClickRaw).payload.result.code, 'element_not_interactable');

const staleRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_err_stale',
        revision: 99,
        op: { op: 'scroll', direction: 'up', amount: 10 },
    },
});
emitted.push(staleRaw);
assert.equal(JSON.parse(staleRaw).payload.result.code, 'stale_revision');

// Throwing page element must be caught and returned as structured internal error without stack traces
const throwRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_err_throw',
        revision: 1,
        op: { op: 'click', element_id: byName['Explode'].bridge_id },
    },
});
emitted.push(throwRaw);
const throwResp = JSON.parse(throwRaw);
assert.equal(throwResp.payload.result.status, 'error');
assert.equal(throwResp.payload.result.code, 'internal');
assert.ok(!throwResp.payload.result.message.includes('secret_stack_frame'));

// Snapshot including non-interactive elements: data-sensitive <p> must not leak textContent in name or text
const nonInteractiveSnapRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_snap_non_interactive',
        revision: 1,
        op: {
            op: 'snapshot',
            include_non_interactive: true,
            max_elements: 50,
            max_text_len: 100,
            max_depth: 10,
        },
    },
});
emitted.push(nonInteractiveSnapRaw);
const nonInteractiveElems = JSON.parse(nonInteractiveSnapRaw).payload.result.elements;
const sensitivePElem = nonInteractiveElems.find((e) => e.role === 'paragraph' && e.sensitive);
assert.ok(sensitivePElem, 'sensitive paragraph must be present');
assert.equal(sensitivePElem.name, null);
assert.equal(sensitivePElem.text, null);
assert.equal(sensitivePElem.value, null);
assert.equal(
    nonInteractiveElems.some((e) => e.input_type === 'hidden' || e.value === 'tok'),
    false,
    'input[type=hidden] must never be collected even when include_non_interactive is true'
);

// 7. Bounded registry size enforcement
bridge.init({ maxRegistrySize: 3 });
const boundedSnapRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_bounded',
        revision: 1,
        op: {
            op: 'snapshot',
            include_non_interactive: false,
            max_elements: 10,
            max_text_len: 100,
            max_depth: 10,
        },
    },
});
emitted.push(boundedSnapRaw);
const boundedSnap = JSON.parse(boundedSnapRaw);
assert.equal(boundedSnap.payload.result.elements.length, 3);
assert.equal(boundedSnap.payload.result.truncated, true);
assert.equal(bridge.registrySize(), 3);

// 8. Revision bump invalidates registry
bridge.setRevision(2);
assert.equal(bridge.registrySize(), 0);
const afterBumpRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_not_found',
        revision: 2,
        op: { op: 'click', element_id: boundedSnap.payload.result.elements[0].bridge_id },
    },
});
emitted.push(afterBumpRaw);
assert.equal(JSON.parse(afterBumpRaw).payload.result.code, 'element_not_found');

// 9. Non-HTML formats (JSON, YAML, XML)
sandbox.XMLSerializer = class MockXMLSerializer {
    serializeToString(node) {
        return node.outerHTML || node.textContent || '';
    }
};

// 9a. JSON wrapped in <pre> with include_non_interactive: false
const jsonPre = createElement('pre', {}, { textContent: '{\n  "status": "ok",\n  "count": 42\n}' });
const jsonBody = createElement('body', {}, {});
jsonBody.appendChild(jsonPre);
const originalDoc = sandbox.document;
sandbox.document = {
    contentType: 'application/json',
    title: '',
    URL: 'https://api.example.test/data.json',
    body: jsonBody,
    documentElement: createElement('html', {}, {}),
    getElementById() { return null; },
};
bridge.init({ maxRegistrySize: 100 });
const jsonSnapRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_json_snap',
        revision: 2,
        op: {
            op: 'snapshot',
            include_non_interactive: false,
            max_elements: 50,
            max_text_len: 100,
            max_depth: 10,
        },
    },
});
emitted.push(jsonSnapRaw);
const jsonSnap = JSON.parse(jsonSnapRaw).payload.result;
assert.equal(jsonSnap.elements.length, 4);
assert.deepEqual(
    jsonSnap.elements.map((e) => e.text),
    ['{', '  "status": "ok",', '  "count": 42', '}']
);
assert.ok(jsonSnap.elements.every((e) => e.role === 'code' && e.visible === true && e.enabled === false));

// 9b. YAML wrapped in <pre> with long-line chunking
const yamlPre = createElement('pre', {}, { textContent: 'service: brwsr\nnotes: ' + 'x'.repeat(25) });
const yamlBody = createElement('body', {}, {});
yamlBody.appendChild(yamlPre);
sandbox.document = {
    contentType: 'text/yaml; charset=utf-8',
    title: '',
    URL: 'https://api.example.test/config.yml',
    body: yamlBody,
    documentElement: createElement('html', {}, {}),
    getElementById() { return null; },
};
const yamlSnapRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_yaml_snap',
        revision: 2,
        op: {
            op: 'snapshot',
            include_non_interactive: false,
            max_elements: 50,
            max_text_len: 20,
            max_depth: 10,
        },
    },
});
emitted.push(yamlSnapRaw);
const yamlSnap = JSON.parse(yamlSnapRaw).payload.result;
assert.deepEqual(
    yamlSnap.elements.map((e) => e.text),
    ['service: brwsr', 'notes: ' + 'x'.repeat(13), 'x'.repeat(12)]
);

// 9c. XML document with non-HTML documentElement
const xmlRoot = createElement('catalog', {}, {
    textContent: 'Rust',
});
xmlRoot.outerHTML = '<catalog>\n  <book id="1">Rust</book>\n</catalog>';
sandbox.document = {
    contentType: 'application/xml',
    title: '',
    URL: 'https://api.example.test/feed.xml',
    body: null,
    documentElement: xmlRoot,
    getElementById() { return null; },
};
const xmlSnapRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_xml_snap',
        revision: 2,
        op: {
            op: 'snapshot',
            include_non_interactive: false,
            max_elements: 50,
            max_text_len: 100,
            max_depth: 10,
        },
    },
});
emitted.push(xmlSnapRaw);
const xmlSnap = JSON.parse(xmlSnapRaw).payload.result;
assert.deepEqual(
    xmlSnap.elements.map((e) => e.text),
    ['<catalog>', '  <book id="1">Rust</book>', '</catalog>']
);

sandbox.document = originalDoc;

// 10. Hover dispatches pointer/mouse events, scrolls into view, and detects dom_changed
const hoverTarget = allElements.find((e) => e.getAttribute('id') === 'submit-btn') || submitBtn;
hoverTarget.scrolledIntoView = false;
hoverTarget.dispatchedEvents.length = 0;
hoverTarget.dispatchedEventObjects.length = 0;
hoverTarget.getBoundingClientRect = () => ({ left: 10, top: 20, width: 100, height: 40 });

const hoverSnapRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_hover_snap',
        revision: 2,
        op: {
            op: 'snapshot',
            include_non_interactive: false,
            max_elements: 50,
            max_text_len: 100,
            max_depth: 10,
        },
    },
});
const hoverSnap = JSON.parse(hoverSnapRaw).payload.result;
const submitHoverEl = hoverSnap.elements.find((e) => e.name === 'Pay Now');
assert.ok(submitHoverEl, 'submit button must be present in snapshot for hover');

const hoverNoChangeRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_hover_1',
        revision: 2,
        op: { op: 'hover', element_id: submitHoverEl.bridge_id },
    },
});
emitted.push(hoverNoChangeRaw);
const hoverNoChange = JSON.parse(hoverNoChangeRaw).payload.result;
assert.equal(hoverNoChange.status, 'action', JSON.stringify(hoverNoChange));
assert.equal(hoverNoChange.performed, true);
assert.equal(hoverNoChange.dom_changed, false);
assert.equal(hoverTarget.scrolledIntoView, true);
assert.deepEqual(
    hoverTarget.dispatchedEvents,
    ['pointerover', 'pointerenter', 'mouseover', 'mouseenter', 'mousemove']
);
assert.equal(hoverTarget.dispatchedEventObjects[0].bubbles, true);
assert.equal(hoverTarget.dispatchedEventObjects[1].bubbles, false);
assert.equal(hoverTarget.dispatchedEventObjects[2].bubbles, true);
assert.equal(hoverTarget.dispatchedEventObjects[3].bubbles, false);
assert.equal(hoverTarget.dispatchedEventObjects[4].bubbles, true);
assert.equal(hoverTarget.dispatchedEventObjects[0].clientX, 60);
assert.equal(hoverTarget.dispatchedEventObjects[0].clientY, 40);

// Hover that triggers a DOM mutation reports dom_changed: true
const origDispatch = hoverTarget.dispatchEvent.bind(hoverTarget);
hoverTarget.dispatchEvent = (ev) => {
    origDispatch(ev);
    if (ev.type === 'mouseenter' && sandbox.__activeHoverObserver) {
        sandbox.__activeHoverObserver.records.push({ type: 'childList' });
    }
};
const hoverChangedRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_hover_2',
        revision: 2,
        op: { op: 'hover', element_id: submitHoverEl.bridge_id },
    },
});
emitted.push(hoverChangedRaw);
const hoverChanged = JSON.parse(hoverChangedRaw).payload.result;
assert.equal(hoverChanged.status, 'action');
assert.equal(hoverChanged.performed, true);
assert.equal(hoverChanged.dom_changed, true);

// Hover on unknown element_id returns element_not_found
const hoverMissingRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_hover_missing',
        revision: 2,
        op: { op: 'hover', element_id: 'b_nonexistent' },
    },
});
emitted.push(hoverMissingRaw);
assert.equal(JSON.parse(hoverMissingRaw).payload.result.code, 'element_not_found');

// 11. Drag-and-drop: target_element_id and delta_x/delta_y slider
const dragSource = createElement('div', { id: 'drag-src', draggable: 'true', 'aria-label': 'Card A' }, { textContent: 'Card A' });
dragSource.getBoundingClientRect = () => ({ left: 10, top: 10, width: 80, height: 30 });
const dragTarget = createElement('div', { id: 'drag-dst', role: 'region', 'aria-label': 'Drop Zone', tabindex: '0' }, { textContent: 'Done' });
dragTarget.getBoundingClientRect = () => ({ left: 200, top: 10, width: 100, height: 100 });
const rangeSlider = createElement('input', { id: 'vol-slider', type: 'range', min: '0', max: '100', step: '5' }, { value: '20' });
rangeSlider.getBoundingClientRect = () => ({ left: 0, top: 150, width: 200, height: 20 });

originalDoc.body.appendChild(dragSource);
originalDoc.body.appendChild(dragTarget);
originalDoc.body.appendChild(rangeSlider);

const dragSnapRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_drag_snap',
        revision: 2,
        op: {
            op: 'snapshot',
            include_non_interactive: false,
            max_elements: 50,
            max_text_len: 100,
            max_depth: 10,
        },
    },
});
const dragSnap = JSON.parse(dragSnapRaw).payload.result;
const dragSrcSnap = dragSnap.elements.find((e) => e.name === 'Card A' || e.text === 'Card A');
const dragDstSnap = dragSnap.elements.find((e) => e.name === 'Drop Zone');
const sliderSnap = dragSnap.elements.find((e) => e.role === 'slider');
assert.ok(dragSrcSnap, 'draggable element must be included in interactive snapshot');
assert.ok(dragDstSnap, 'drop target must be in snapshot');
assert.ok(sliderSnap, 'slider must be in snapshot');

// Drag source -> target
dragSource.dispatchedEvents.length = 0;
dragTarget.dispatchedEvents.length = 0;
const dragToTargetRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_drag_target',
        revision: 2,
        op: {
            op: 'drag',
            source_element_id: dragSrcSnap.bridge_id,
            target_element_id: dragDstSnap.bridge_id,
        },
    },
});
emitted.push(dragToTargetRaw);
const dragToTarget = JSON.parse(dragToTargetRaw).payload.result;
assert.equal(dragToTarget.status, 'action', JSON.stringify(dragToTarget));
assert.equal(dragToTarget.performed, true);
assert.ok(dragSource.dispatchedEvents.includes('pointerdown'));
assert.ok(dragSource.dispatchedEvents.includes('dragstart'));
assert.ok(dragSource.dispatchedEvents.includes('dragend'));
assert.ok(dragTarget.dispatchedEvents.includes('dragenter'));
assert.ok(dragTarget.dispatchedEvents.includes('dragover'));
assert.ok(dragTarget.dispatchedEvents.includes('drop'));
assert.ok(dragTarget.dispatchedEvents.includes('pointerup'));

// Drag slider by delta_x = 50 on 200px width (min=0, max=100, step=5) -> 20 + 25 = 45
rangeSlider.dispatchedEvents.length = 0;
const dragSliderRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_drag_slider',
        revision: 2,
        op: {
            op: 'drag',
            source_element_id: sliderSnap.bridge_id,
            delta_x: 50,
        },
    },
});
emitted.push(dragSliderRaw);
const dragSlider = JSON.parse(dragSliderRaw).payload.result;
assert.equal(dragSlider.status, 'action', JSON.stringify(dragSlider));
assert.equal(dragSlider.performed, true);
assert.equal(dragSlider.dom_changed, true);
assert.equal(rangeSlider.value, '45');
assert.ok(rangeSlider.dispatchedEvents.includes('input'));
assert.ok(rangeSlider.dispatchedEvents.includes('change'));

// Invalid drag combinations -> invalid_request
for (const badOp of [
    { op: 'drag', source_element_id: dragSrcSnap.bridge_id },
    { op: 'drag', source_element_id: dragSrcSnap.bridge_id, target_element_id: dragDstSnap.bridge_id, delta_x: 10 },
    { op: 'drag', source_element_id: dragSrcSnap.bridge_id, delta_x: 4001 },
]) {
    const badRaw = bridge.handleRequest({
        version: 1,
        payload: { kind: 'request', request_id: 'req_drag_bad', revision: 2, op: badOp },
    });
    assert.equal(JSON.parse(badRaw).payload.result.code, 'invalid_request');
}

// Stale revision -> stale_revision
const dragStaleRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_drag_stale',
        revision: 1,
        op: { op: 'drag', source_element_id: dragSrcSnap.bridge_id, delta_x: 10 },
    },
});
assert.equal(JSON.parse(dragStaleRaw).payload.result.code, 'stale_revision');

// 12. Open Shadow DOM traversal (nested shadow roots, slotted elements without duplicates, shadow label lookup)
const slottedActionBtn = createElement('button', { slot: 'action' }, { textContent: 'Slotted Action' });
const shadowHost = createElement('my-widget', { id: 'widget-host' });
shadowHost.appendChild(slottedActionBtn);

const shadowLabel = createElement('label', { for: 'shadow-user' }, { textContent: 'Shadow User' });
const shadowUserInput = createElement('input', { id: 'shadow-user', type: 'text' }, { value: '' });
const shadowPwInput = createElement('input', { id: 'shadow-pw', type: 'password', name: 'password' }, { value: 'shadow-secret-pw' });
const shadowSelectOpt0 = createElement('option', { value: 'a' }, { value: 'a', text: 'Alpha', textContent: 'Alpha', selected: true });
const shadowSelectOpt1 = createElement('option', { value: 'b' }, { value: 'b', text: 'Beta', textContent: 'Beta', selected: false });
const shadowSelect = createElement('select', { id: 'shadow-select', 'aria-label': 'Shadow Choice' }, {
    value: 'a',
    selectedIndex: 0,
    multiple: false,
    options: [shadowSelectOpt0, shadowSelectOpt1],
});
shadowSelect.appendChild(shadowSelectOpt0);
shadowSelect.appendChild(shadowSelectOpt1);
const shadowHoverBtn = createElement('button', { id: 'shadow-hover-btn' }, { textContent: 'Shadow Hover' });
const nestedShadowHost = createElement('nested-panel', {});
const nestedShadowBtn = createElement('button', {}, { textContent: 'Nested Shadow Btn' });
const nestedShadowRoot = {
    children: [nestedShadowBtn],
    querySelectorAll() { return []; },
    getElementById() { return null; },
};
nestedShadowHost.shadowRoot = nestedShadowRoot;
nestedShadowBtn.getRootNode = () => nestedShadowRoot;

const actionSlot = createElement('slot', { name: 'action' });
actionSlot.assignedElements = () => [slottedActionBtn];

const shadowRoot = {
    children: [actionSlot, shadowLabel, shadowUserInput, shadowPwInput, shadowSelect, shadowHoverBtn, nestedShadowHost],
    querySelectorAll(selector) {
        return selector === 'label' ? [shadowLabel] : [];
    },
    getElementById(id) {
        return id === 'shadow-user' ? shadowUserInput : null;
    },
};
shadowHost.shadowRoot = shadowRoot;
shadowLabel.getRootNode = () => shadowRoot;
shadowUserInput.getRootNode = () => shadowRoot;
shadowPwInput.getRootNode = () => shadowRoot;
shadowSelect.getRootNode = () => shadowRoot;
shadowHoverBtn.getRootNode = () => shadowRoot;
nestedShadowHost.getRootNode = () => shadowRoot;
actionSlot.getRootNode = () => shadowRoot;
slottedActionBtn.getRootNode = () => originalDoc;

const closedShadowHost = createElement('closed-widget', { id: 'closed-host' });
closedShadowHost.attachShadow({ mode: 'closed' });

originalDoc.body.appendChild(shadowHost);
originalDoc.body.appendChild(closedShadowHost);

const shadowSnapRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_shadow_snap',
        revision: 2,
        op: {
            op: 'snapshot',
            include_non_interactive: false,
            max_elements: 100,
            max_text_len: 100,
            max_depth: 16,
        },
    },
});
emitted.push(shadowSnapRaw);
const shadowSnap = JSON.parse(shadowSnapRaw).payload.result;
const slottedMatches = shadowSnap.elements.filter((e) => e.name === 'Slotted Action');
assert.equal(slottedMatches.length, 1, 'slotted element must be registered exactly once');
const shadowUserEl = shadowSnap.elements.find((e) => e.name === 'Shadow User');
assert.ok(shadowUserEl, 'input inside shadowRoot must resolve label from shadowRoot');
const nestedShadowBtnEl = shadowSnap.elements.find((e) => e.name === 'Nested Shadow Btn');
assert.ok(nestedShadowBtnEl, 'button inside nested shadowRoot must be discovered');
const shadowPwEl = shadowSnap.elements.find((e) => e.input_type === 'password');
assert.ok(shadowPwEl && shadowPwEl.sensitive === true && shadowPwEl.value === null, 'password inside shadowRoot must be masked');
assert.ok(!shadowSnapRaw.includes('shadow-secret-pw'), 'shadow password value must never appear in bridge output');
assert.ok(shadowSnap.warnings.includes('closed shadow DOM skipped'), 'closed shadow host must emit non-fatal warning');

// Interactions inside open shadowRoot: type, click, select, hover
const shadowTypeRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_shadow_type',
        revision: 2,
        op: { op: 'type', element_id: shadowUserEl.bridge_id, text: 'alice-shadow', clear_first: true },
    },
});
emitted.push(shadowTypeRaw);
assert.equal(JSON.parse(shadowTypeRaw).payload.result.performed, true);
assert.equal(shadowUserInput.value, 'alice-shadow');

nestedShadowBtn.clickedCount = 0;
const shadowClickRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_shadow_click',
        revision: 2,
        op: { op: 'click', element_id: nestedShadowBtnEl.bridge_id },
    },
});
emitted.push(shadowClickRaw);
assert.equal(JSON.parse(shadowClickRaw).payload.result.performed, true);
assert.equal(nestedShadowBtn.clickedCount, 1);

const shadowSelectEl = shadowSnap.elements.find((e) => e.name === 'Shadow Choice');
assert.ok(shadowSelectEl, 'select inside shadowRoot must be in snapshot');
const shadowSelectRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_shadow_select',
        revision: 2,
        op: { op: 'select', element_id: shadowSelectEl.bridge_id, label: 'Beta' },
    },
});
emitted.push(shadowSelectRaw);
assert.equal(JSON.parse(shadowSelectRaw).payload.result.performed, true);
assert.equal(shadowSelect.value, 'b');

const shadowHoverEl = shadowSnap.elements.find((e) => e.name === 'Shadow Hover');
assert.ok(shadowHoverEl, 'hover button inside shadowRoot must be in snapshot');
let observedRootDuringHover = null;
const origMO = sandbox.MutationObserver;
sandbox.MutationObserver = class ShadowTrackingObserver extends origMO {
    observe(target, opts) {
        observedRootDuringHover = target;
        super.observe(target, opts);
    }
};
const origShadowHoverDispatch = shadowHoverBtn.dispatchEvent.bind(shadowHoverBtn);
shadowHoverBtn.dispatchEvent = (ev) => {
    origShadowHoverDispatch(ev);
    if (ev.type === 'mouseenter' && sandbox.__activeHoverObserver) {
        sandbox.__activeHoverObserver.records.push({ type: 'childList' });
    }
};
const shadowHoverRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_shadow_hover',
        revision: 2,
        op: { op: 'hover', element_id: shadowHoverEl.bridge_id },
    },
});
sandbox.MutationObserver = origMO;
emitted.push(shadowHoverRaw);
assert.equal(JSON.parse(shadowHoverRaw).payload.result.dom_changed, true);
assert.equal(observedRootDuringHover, shadowRoot, 'hover observer must observe element rootNode (shadowRoot)');

// Host limits inside shadow DOM: max_depth and max_elements emit warnings
const depthLimitSnapRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_shadow_depth_limit',
        revision: 2,
        op: { op: 'snapshot', include_non_interactive: false, max_elements: 100, max_text_len: 100, max_depth: 1 },
    },
});
const depthLimitSnap = JSON.parse(depthLimitSnapRaw).payload.result;
assert.equal(depthLimitSnap.truncated, true);
assert.ok(depthLimitSnap.warnings.includes('max depth reached'), 'max_depth truncation must emit warning');

const elemLimitSnapRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_shadow_elem_limit',
        revision: 2,
        op: { op: 'snapshot', include_non_interactive: false, max_elements: 2, max_text_len: 100, max_depth: 16 },
    },
});
const elemLimitSnap = JSON.parse(elemLimitSnapRaw).payload.result;
assert.equal(elemLimitSnap.truncated, true);
assert.ok(elemLimitSnap.warnings.includes('element limit reached'), 'max_elements truncation must emit warning');

// 13. Same-origin and cross-origin iframe traversal, interactions, depth bound, and reload invalidation
const frameListeners = new Map();
function createFrameDocument(url, title, children = []) {
    const frameBody = createElement('body');
    for (const child of children) {
        frameBody.appendChild(child);
    }
    const fDoc = {
        URL: url,
        title,
        readyState: 'complete',
        body: frameBody,
        documentElement: frameBody,
        defaultView: {
            getComputedStyle: sandbox.getComputedStyle,
            MutationObserver: sandbox.MutationObserver,
            Event: sandbox.Event,
            MouseEvent: sandbox.MouseEvent,
            PointerEvent: sandbox.PointerEvent,
        },
        querySelectorAll(selector) {
            if (selector === 'label') {
                return children.filter((c) => c.tagName === 'LABEL');
            }
            return [];
        },
        getElementById(id) {
            return children.find((c) => c.attributes && c.attributes.id === id) || null;
        },
    };
    for (const child of children) {
        child.ownerDocument = fDoc;
        child.getRootNode = () => fDoc;
    }
    return fDoc;
}

const frameLabel = createElement('label', { for: 'frame-name' }, { textContent: 'Frame Name' });
const frameNameInput = createElement('input', { id: 'frame-name', type: 'text' }, { value: '' });
const framePwInput = createElement('input', { id: 'frame-pw', type: 'password', name: 'password' }, { value: 'frame-secret-pw' });
const frameSelectOpt0 = createElement('option', { value: 'x' }, { value: 'x', text: 'X-Ray', textContent: 'X-Ray', selected: true });
const frameSelectOpt1 = createElement('option', { value: 'y' }, { value: 'y', text: 'Yankee', textContent: 'Yankee', selected: false });
const frameSelect = createElement('select', { id: 'frame-select', 'aria-label': 'Frame Choice' }, {
    value: 'x',
    selectedIndex: 0,
    multiple: false,
    options: [frameSelectOpt0, frameSelectOpt1],
});
frameSelect.appendChild(frameSelectOpt0);
frameSelect.appendChild(frameSelectOpt1);
const frameHoverBtn = createElement('button', { id: 'frame-hover-btn' }, { textContent: 'Frame Hover' });
const frameWaitBtn = createElement('button', { id: 'frame-wait-btn' }, { textContent: 'Frame Wait', hidden: true });
const nestedFrameBtn = createElement('button', { id: 'nested-frame-btn' }, { textContent: 'Nested Frame Btn' });
const nestedFrameDoc = createFrameDocument('https://checkout.example.test/nested-frame', 'Nested Frame', [nestedFrameBtn]);
const nestedIframeEl = createElement('iframe', { id: 'nested-frame' });
nestedIframeEl.contentDocument = nestedFrameDoc;

// Build depth 3 -> 4 -> 5 chain to test MAX_FRAME_DEPTH = 4
const depth5Btn = createElement('button', { id: 'depth5-btn' }, { textContent: 'Depth 5 Hidden' });
const depth5Doc = createFrameDocument('https://checkout.example.test/d5', 'D5', [depth5Btn]);
const depth5Iframe = createElement('iframe', { id: 'd5-frame' });
depth5Iframe.contentDocument = depth5Doc;

const depth4Btn = createElement('button', { id: 'depth4-btn' }, { textContent: 'Depth 4 Visible' });
const depth4Doc = createFrameDocument('https://checkout.example.test/d4', 'D4', [depth4Btn, depth5Iframe]);
const depth4Iframe = createElement('iframe', { id: 'd4-frame' });
depth4Iframe.contentDocument = depth4Doc;

const depth3Doc = createFrameDocument('https://checkout.example.test/d3', 'D3', [depth4Iframe]);
const depth3Iframe = createElement('iframe', { id: 'd3-frame' });
depth3Iframe.contentDocument = depth3Doc;
nestedFrameDoc.body.appendChild(depth3Iframe);
depth3Iframe.ownerDocument = nestedFrameDoc;

const sameFrameDoc = createFrameDocument('https://checkout.example.test/frame1', 'Frame 1', [
    frameLabel,
    frameNameInput,
    framePwInput,
    frameSelect,
    frameHoverBtn,
    frameWaitBtn,
    nestedIframeEl,
]);
const sameIframeEl = createElement('iframe', { id: 'same-frame' });
sameIframeEl.contentDocument = sameFrameDoc;
sameIframeEl.addEventListener = (ev, cb) => {
    frameListeners.set(ev, cb);
};

// Cross-origin iframes: one with null contentDocument, one throwing SecurityError
const crossNullIframe = createElement('iframe', { id: 'cross-null' });
crossNullIframe.contentDocument = null;
const crossThrowIframe = createElement('iframe', { id: 'cross-throw' });
Object.defineProperty(crossThrowIframe, 'contentDocument', {
    get() {
        throw new Error('Blocked a frame with origin "https://evil.example" from accessing a cross-origin frame.');
    },
});

originalDoc.body.appendChild(sameIframeEl);
originalDoc.body.appendChild(crossNullIframe);
originalDoc.body.appendChild(crossThrowIframe);

const iframeSnapRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_iframe_snap',
        revision: 2,
        op: {
            op: 'snapshot',
            include_non_interactive: false,
            max_elements: 200,
            max_text_len: 100,
            max_depth: 32,
        },
    },
});
emitted.push(iframeSnapRaw);
const iframeSnap = JSON.parse(iframeSnapRaw).payload.result;

assert.ok(
    iframeSnap.warnings.includes('cross_origin_iframe_skipped: 2'),
    `expected cross_origin_iframe_skipped: 2 warning, got: ${JSON.stringify(iframeSnap.warnings)}`
);
assert.ok(
    iframeSnap.warnings.includes('max frame depth reached'),
    `expected max frame depth reached warning, got: ${JSON.stringify(iframeSnap.warnings)}`
);
assert.equal(iframeSnap.truncated, true);

const frameNameEl = iframeSnap.elements.find((e) => e.name === 'Frame Name');
assert.ok(frameNameEl && frameNameEl.frame_id, 'input inside iframe must have frame_id');
const framePwEl = iframeSnap.elements.find((e) => e.input_type === 'password' && e.frame_id === frameNameEl.frame_id);
assert.ok(framePwEl && framePwEl.sensitive === true && framePwEl.value === null, 'password in iframe must be masked');
assert.ok(!iframeSnapRaw.includes('frame-secret-pw'), 'iframe password value must never appear in bridge output');

const nestedFrameBtnEl = iframeSnap.elements.find((e) => e.name === 'Nested Frame Btn');
assert.ok(nestedFrameBtnEl && nestedFrameBtnEl.frame_id !== frameNameEl.frame_id, 'nested iframe must have distinct frame_id');

const depth4El = iframeSnap.elements.find((e) => e.name === 'Depth 4 Visible');
assert.ok(depth4El, 'depth 4 iframe element must be traversed');
const depth5El = iframeSnap.elements.find((e) => e.name === 'Depth 5 Hidden');
assert.equal(depth5El, undefined, 'depth 5 iframe element must not be traversed');

// Interactions inside same-origin iframe: type, select, click, hover, wait(element_visible)
const frameTypeRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_iframe_type',
        revision: 2,
        op: { op: 'type', element_id: frameNameEl.bridge_id, text: 'bob-frame', clear_first: true },
    },
});
assert.equal(JSON.parse(frameTypeRaw).payload.result.performed, true);
assert.equal(frameNameInput.value, 'bob-frame');

const frameSelectEl = iframeSnap.elements.find((e) => e.name === 'Frame Choice');
const frameSelectRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_iframe_select',
        revision: 2,
        op: { op: 'select', element_id: frameSelectEl.bridge_id, label: 'Yankee' },
    },
});
assert.equal(JSON.parse(frameSelectRaw).payload.result.performed, true);
assert.equal(frameSelect.value, 'y');

nestedFrameBtn.clickedCount = 0;
const frameClickRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_iframe_click',
        revision: 2,
        op: { op: 'click', element_id: nestedFrameBtnEl.bridge_id },
    },
});
assert.equal(JSON.parse(frameClickRaw).payload.result.performed, true);
assert.equal(nestedFrameBtn.clickedCount, 1);

const frameHoverEl = iframeSnap.elements.find((e) => e.name === 'Frame Hover');
let observedFrameHoverRoot = null;
const origMO2 = sandbox.MutationObserver;
sandbox.MutationObserver = class FrameTrackingObserver extends origMO2 {
    observe(target, opts) {
        observedFrameHoverRoot = target;
        super.observe(target, opts);
    }
};
const origFrameHoverDispatch = frameHoverBtn.dispatchEvent.bind(frameHoverBtn);
frameHoverBtn.dispatchEvent = (ev) => {
    origFrameHoverDispatch(ev);
    if (ev.type === 'mouseenter' && sandbox.__activeHoverObserver) {
        sandbox.__activeHoverObserver.records.push({ type: 'childList' });
    }
};
const frameHoverRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_iframe_hover',
        revision: 2,
        op: { op: 'hover', element_id: frameHoverEl.bridge_id },
    },
});
sandbox.MutationObserver = origMO2;
assert.equal(JSON.parse(frameHoverRaw).payload.result.dom_changed, true);
assert.equal(observedFrameHoverRoot, sameFrameDoc.body, 'hover observer must observe iframe document body');

const frameWaitEl = iframeSnap.elements.find((e) => e.name === 'Frame Wait');
const frameWaitHiddenRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_iframe_wait_hidden',
        revision: 2,
        op: { op: 'wait', condition: { condition: 'element_visible', element_id: frameWaitEl.bridge_id }, timeout_ms: 10 },
    },
});
assert.equal(JSON.parse(frameWaitHiddenRaw).payload.result.code, 'timeout');
frameWaitBtn.hidden = false;
const frameWaitVisibleRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_iframe_wait_visible',
        revision: 2,
        op: { op: 'wait', condition: { condition: 'element_visible', element_id: frameWaitEl.bridge_id }, timeout_ms: 10 },
    },
});
assert.equal(JSON.parse(frameWaitVisibleRaw).payload.result.performed, true);

// Invalidation on iframe reload/navigation: replace contentDocument
sameIframeEl.contentDocument = createFrameDocument('https://checkout.example.test/frame2', 'Frame 2', []);
const staleFrameClickRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_iframe_stale_click',
        revision: 2,
        op: { op: 'click', element_id: frameHoverEl.bridge_id },
    },
});
assert.equal(JSON.parse(staleFrameClickRaw).payload.result.code, 'element_not_interactable');

const staleFrameWaitRaw = bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_iframe_stale_wait',
        revision: 2,
        op: { op: 'wait', condition: { condition: 'element_visible', element_id: frameWaitEl.bridge_id }, timeout_ms: 10 },
    },
});
assert.equal(JSON.parse(staleFrameWaitRaw).payload.result.code, 'timeout');

// --- Task 8: Extended page_wait conditions + fetch/XHR in-flight counter ---
// 1. text_present & text_gone
sandbox.document.body.textContent = 'Loading spinner...';
const textPresentFail = JSON.parse(bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_text_present_fail',
        revision: 2,
        op: { op: 'wait', condition: { condition: 'text_present', text: 'Dashboard Ready' }, timeout_ms: 10 },
    },
}));
assert.equal(textPresentFail.payload.result.code, 'timeout');

const textGoneFail = JSON.parse(bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_text_gone_fail',
        revision: 2,
        op: { op: 'wait', condition: { condition: 'text_gone', text: 'Loading spinner...' }, timeout_ms: 10 },
    },
}));
assert.equal(textGoneFail.payload.result.code, 'timeout');

sandbox.document.body.textContent = 'Dashboard Ready';
const textPresentOk = JSON.parse(bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_text_present_ok',
        revision: 2,
        op: { op: 'wait', condition: { condition: 'text_present', text: 'Dashboard Ready' }, timeout_ms: 10 },
    },
}));
assert.equal(textPresentOk.payload.result.performed, true);

const textGoneOk = JSON.parse(bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_text_gone_ok',
        revision: 2,
        op: { op: 'wait', condition: { condition: 'text_gone', text: 'Loading spinner...' }, timeout_ms: 10 },
    },
}));
assert.equal(textGoneOk.payload.result.performed, true);

// 2. url_matches (substring/prefix)
const urlFail = JSON.parse(bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_url_fail',
        revision: 2,
        op: { op: 'wait', condition: { condition: 'url_matches', pattern: '/dashboard' }, timeout_ms: 10 },
    },
}));
assert.equal(urlFail.payload.result.code, 'timeout');

sandbox.location.href = 'https://checkout.example.test/dashboard?tab=1';
const urlOk = JSON.parse(bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_url_ok',
        revision: 2,
        op: { op: 'wait', condition: { condition: 'url_matches', pattern: '/dashboard' }, timeout_ms: 10 },
    },
}));
assert.equal(urlOk.payload.result.performed, true);

// 3. element_enabled
const waitDisabledBtn = createElement('button', { id: 'btn-en' }, { textContent: 'Submit', disabled: true });
sandbox.document.body.appendChild(waitDisabledBtn);
const snapForEnabled = JSON.parse(bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_snap_enabled',
        revision: 2,
        op: { op: 'snapshot', include_non_interactive: false, max_elements: 200, max_text_len: 200, max_depth: 16 },
    },
})).payload.result;
const enabledTarget = snapForEnabled.elements.find((e) => e.name === 'Submit');
assert.ok(enabledTarget);

const enabledFail = JSON.parse(bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_el_enabled_fail',
        revision: 2,
        op: { op: 'wait', condition: { condition: 'element_enabled', element_id: enabledTarget.bridge_id }, timeout_ms: 10 },
    },
}));
assert.equal(enabledFail.payload.result.code, 'timeout');

waitDisabledBtn.disabled = false;
const enabledOk = JSON.parse(bridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_el_enabled_ok',
        revision: 2,
        op: { op: 'wait', condition: { condition: 'element_enabled', element_id: enabledTarget.bridge_id }, timeout_ms: 10 },
    },
}));
assert.equal(enabledOk.payload.result.performed, true);

// 4. fetch & XMLHttpRequest in-flight counter + network_idle
assert.equal(typeof bridge.getNetworkState, 'function');
assert.equal(bridge.getNetworkState().in_flight, 0);

// Test fetch counter (pending -> resolve) without reading body/headers
let resolveFetch;
let bodyRead = false;
const netSandbox = {
    document: { readyState: 'complete', body: createElement('body', {}, {}), URL: 'https://net.test/' },
    location: { href: 'https://net.test/' },
    Date: { now: () => fakeNow },
    fetch: () => new Promise((res) => { resolveFetch = res; }),
    XMLHttpRequest: class FakeXHR {
        constructor() { this._listeners = {}; }
        addEventListener(type, fn) { (this._listeners[type] ||= []).push(fn); }
        removeEventListener(type, fn) {
            this._listeners[type] = (this._listeners[type] || []).filter((f) => f !== fn);
        }
        send() {}
        _emit(type) { for (const fn of (this._listeners[type] || [])) fn(); }
    },
    ipc: { postMessage() {} },
};
let fakeNow = 1000;
vm.runInNewContext(bridgeSource, netSandbox);
const netBridge = netSandbox.__agentBridge;
netBridge.init({ revision: 1 });
assert.equal(netBridge.getNetworkState().in_flight, 0);

// At t=1000 (just initialized), network_idle(500) is not yet satisfied
const idleEarly = JSON.parse(netBridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_idle_early',
        revision: 1,
        op: { op: 'wait', condition: { condition: 'network_idle', idle_ms: 500 }, timeout_ms: 100 },
    },
}));
assert.equal(idleEarly.payload.result.code, 'timeout');

// Advance t=1600 -> satisfied
fakeNow = 1600;
const idleOk1 = JSON.parse(netBridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_idle_ok1',
        revision: 1,
        op: { op: 'wait', condition: { condition: 'network_idle', idle_ms: 500 }, timeout_ms: 100 },
    },
}));
assert.equal(idleOk1.payload.result.performed, true);

// Start fetch + XHR -> in_flight == 2
const fetchPromise = netSandbox.fetch('https://net.test/api', { headers: { Authorization: 'Bearer secret' } });
assert.equal(netBridge.getNetworkState().in_flight, 1);
const xhr = new netSandbox.XMLHttpRequest();
xhr.send('secret-body');
assert.equal(netBridge.getNetworkState().in_flight, 2);

const idleBusy = JSON.parse(netBridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_idle_busy',
        revision: 1,
        op: { op: 'wait', condition: { condition: 'network_idle', idle_ms: 500 }, timeout_ms: 100 },
    },
}));
assert.equal(idleBusy.payload.result.code, 'timeout');

fakeNow = 2000;
resolveFetch({ get body() { bodyRead = true; return null; }, get headers() { bodyRead = true; return {}; } });
await fetchPromise;
assert.equal(bodyRead, false, 'fetch wrapper must not read response body or headers');
assert.equal(netBridge.getNetworkState().in_flight, 1);

xhr._emit('loadend');
assert.equal(netBridge.getNetworkState().in_flight, 0);

// Just finished at t=2000, so at t=2200 (< 500ms) still not idle
fakeNow = 2200;
const idleCooldown = JSON.parse(netBridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_idle_cooldown',
        revision: 1,
        op: { op: 'wait', condition: { condition: 'network_idle', idle_ms: 500 }, timeout_ms: 100 },
    },
}));
assert.equal(idleCooldown.payload.result.code, 'timeout');

// At t=2500 (>= 500ms) -> idle!
fakeNow = 2500;
const idleOk2 = JSON.parse(netBridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'req_idle_ok2',
        revision: 1,
        op: { op: 'wait', condition: { condition: 'network_idle', idle_ms: 500 }, timeout_ms: 100 },
    },
}));
assert.equal(idleOk2.payload.result.performed, true);

// 17. React-style controlled input uses native HTMLInputElement.prototype.value setter + InputEvent
{
    function FakeHTMLInputElement() {}
    let internalValue = '';
    Object.defineProperty(FakeHTMLInputElement.prototype, 'value', {
        configurable: true,
        get() { return internalValue; },
        set(v) { internalValue = String(v); },
    });
    class FakeInputEvent {
        constructor(type, opts = {}) {
            this.type = type;
            this.bubbles = Boolean(opts.bubbles);
            this.inputType = opts.inputType || '';
            this.data = opts.data !== undefined ? opts.data : null;
        }
    }
    let trackedValue = '';
    let reactOnChangeCalls = 0;
    const controlledInput = Object.assign(new FakeHTMLInputElement(), {
        tagName: 'INPUT',
        type: 'text',
        isConnected: true,
        hidden: false,
        disabled: false,
        style: {},
        attributes: { type: 'text', 'aria-label': 'Controlled Input' },
        dispatchedEvents: [],
        getAttribute(name) {
            return Object.prototype.hasOwnProperty.call(this.attributes, name)
                ? String(this.attributes[name])
                : null;
        },
        hasAttribute(name) {
            return Object.prototype.hasOwnProperty.call(this.attributes, name);
        },
        closest() { return null; },
        focus() {},
        dispatchEvent(ev) {
            this.dispatchedEvents.push(ev);
            if (ev.type === 'input' && trackedValue !== this.value) {
                trackedValue = this.value;
                reactOnChangeCalls += 1;
            }
        },
    });
    const protoDesc = Object.getOwnPropertyDescriptor(FakeHTMLInputElement.prototype, 'value');
    Object.defineProperty(controlledInput, 'value', {
        configurable: true,
        get() { return protoDesc.get.call(this); },
        set(v) {
            trackedValue = String(v);
            protoDesc.set.call(this, v);
        },
    });
    const reactDoc = {
        readyState: 'complete',
        location: { href: 'https://react.test/login' },
        title: 'React Login',
        body: { children: [controlledInput] },
        documentElement: { children: [] },
        querySelectorAll() { return []; },
        getElementById() { return null; },
        addEventListener() {},
    };
    const reactSandbox = vm.createContext({
        document: reactDoc,
        window: null,
        location: reactDoc.location,
        HTMLInputElement: FakeHTMLInputElement,
        InputEvent: FakeInputEvent,
        Event: class Event { constructor(type, opts = {}) { this.type = type; this.bubbles = Boolean(opts.bubbles); } },
        Element: MockElement,
        getComputedStyle: () => ({ display: 'block', visibility: 'visible', opacity: '1' }),
    });
    reactSandbox.window = reactSandbox;
    vm.runInContext(bridgeSource, reactSandbox);
    const reactBridge = reactSandbox.__agentBridge;
    const snap = JSON.parse(reactBridge.handleRequest({
        version: 1,
        payload: {
            kind: 'request',
            request_id: 'req_react_snap',
            revision: 1,
            op: { op: 'snapshot', include_non_interactive: false, max_elements: 50 },
        },
    }));
    const inputEl = snap.payload.result.elements.find((e) => e.name === 'Controlled Input');
    assert.ok(inputEl, 'controlled input should appear in snapshot');
    const typeRes = JSON.parse(reactBridge.handleRequest({
        version: 1,
        payload: {
            kind: 'request',
            request_id: 'req_react_type',
            revision: 1,
            op: { op: 'type', element_id: inputEl.bridge_id, text: 'larchanka', clear_first: true },
        },
    }));
    assert.equal(typeRes.payload.result.performed, true);
    assert.equal(controlledInput.value, 'larchanka');
    assert.equal(reactOnChangeCalls, 1, 'React value tracker must detect change via native prototype setter');
    assert.equal(controlledInput.dispatchedEvents[0].type, 'input');
    assert.equal(controlledInput.dispatchedEvents[0].inputType, 'insertText');
    assert.equal(controlledInput.dispatchedEvents[0].data, 'larchanka');
    assert.equal(controlledInput.dispatchedEvents[1].type, 'change');
}

// Scoped snapshot filtering: root_element_id and viewport_only
{
    function makeScopedEl(tag, attrs = {}, text = '', rect = null) {
        const el = {
            tagName: tag.toUpperCase(),
            attributes: { ...attrs },
            children: [],
            textContent: text,
            isConnected: true,
            style: {},
            getAttribute(name) {
                return Object.prototype.hasOwnProperty.call(this.attributes, name)
                    ? String(this.attributes[name])
                    : null;
            },
            hasAttribute(name) {
                return Object.prototype.hasOwnProperty.call(this.attributes, name);
            },
            closest() { return null; },
            getBoundingClientRect() {
                return rect || { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 };
            },
        };
        return el;
    }

    const headerBtn = makeScopedEl('button', {}, 'Header Action', { left: 10, top: 10, right: 110, bottom: 40, width: 100, height: 30 });
    const modalTitle = makeScopedEl('h2', {}, 'Confirm Action', { left: 100, top: 100, right: 300, bottom: 130, width: 200, height: 30 });
    const modalConfirmBtn = makeScopedEl('button', {}, 'Modal Confirm', { left: 100, top: 150, right: 200, bottom: 180, width: 100, height: 30 });
    const modalOffscreenBtn = makeScopedEl('button', {}, 'Modal Offscreen', { left: 100, top: 900, right: 200, bottom: 930, width: 100, height: 30 });
    const modal = makeScopedEl('div', { role: 'dialog', 'aria-label': 'Confirm Dialog' }, '', { left: 80, top: 80, right: 400, bottom: 950, width: 320, height: 870 });
    modal.children = [modalTitle, modalConfirmBtn, modalOffscreenBtn];

    const partialBtn = makeScopedEl('button', {}, 'Partial Bottom', { left: 10, top: 750, right: 110, bottom: 790, width: 100, height: 40 });
    const aboveBtn = makeScopedEl('button', {}, 'Above Viewport', { left: 10, top: -60, right: 110, bottom: -20, width: 100, height: 40 });
    const belowBtn = makeScopedEl('button', {}, 'Below Viewport', { left: 10, top: 800, right: 110, bottom: 840, width: 100, height: 40 });
    const zeroBtn = makeScopedEl('button', {}, 'Zero Sized', { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 });

    const scopedBody = makeScopedEl('body', {}, '');
    scopedBody.children = [headerBtn, modal, partialBtn, aboveBtn, belowBtn, zeroBtn];

    const scopedDoc = {
        readyState: 'complete',
        URL: 'https://scoped.test/page',
        title: 'Scoped Test',
        body: scopedBody,
        documentElement: scopedBody,
        querySelectorAll() { return []; },
        getElementById() { return null; },
        addEventListener() {},
    };
    const scopedSandbox = vm.createContext({
        document: scopedDoc,
        window: null,
        innerWidth: 1024,
        innerHeight: 768,
        location: { href: 'https://scoped.test/page' },
        Element: MockElement,
        getComputedStyle: () => ({ display: 'block', visibility: 'visible', opacity: '1' }),
    });
    scopedSandbox.window = scopedSandbox;
    vm.runInContext(bridgeSource, scopedSandbox);
    const scopedBridge = scopedSandbox.__agentBridge;

    // 1. Full snapshot to obtain modal's bridge_id
    const fullSnap = JSON.parse(scopedBridge.handleRequest({
        version: 1,
        payload: {
            kind: 'request',
            request_id: 'req_scoped_full',
            revision: 1,
            op: { op: 'snapshot', include_non_interactive: true, max_elements: 50 },
        },
    }));
    const modalEl = fullSnap.payload.result.elements.find((e) => e.name === 'Confirm Dialog');
    assert.ok(modalEl, 'modal dialog should be in full snapshot');

    // 2. Scoped to root_element_id (modal subtree only)
    const subtreeSnap = JSON.parse(scopedBridge.handleRequest({
        version: 1,
        payload: {
            kind: 'request',
            request_id: 'req_scoped_subtree',
            revision: 1,
            op: {
                op: 'snapshot',
                include_non_interactive: true,
                max_elements: 50,
                root_element_id: modalEl.bridge_id,
            },
        },
    }));
    const subtreeNames = subtreeSnap.payload.result.elements.map((e) => e.name);
    assert.ok(subtreeNames.includes('Confirm Action'), 'modal heading should be included');
    assert.ok(subtreeNames.includes('Modal Confirm'), 'modal confirm button should be included');
    assert.ok(subtreeNames.includes('Modal Offscreen'), 'modal offscreen button should be included when viewport_only is false');
    assert.ok(!subtreeNames.includes('Header Action'), 'header button outside modal must be excluded');
    assert.ok(!subtreeNames.includes('Below Viewport'), 'below-viewport button outside modal must be excluded');

    // 3. Unknown root_element_id returns element_not_found error
    const missingRootRes = JSON.parse(scopedBridge.handleRequest({
        version: 1,
        payload: {
            kind: 'request',
            request_id: 'req_scoped_missing',
            revision: 1,
            op: {
                op: 'snapshot',
                include_non_interactive: false,
                max_elements: 50,
                root_element_id: 'b_nonexistent',
            },
        },
    }));
    assert.equal(missingRootRes.payload.result.status, 'error');
    assert.equal(missingRootRes.payload.result.code, 'element_not_found');

    // 4. viewport_only: true filters to elements intersecting [0, 0, 1024, 768]
    const vpSnap = JSON.parse(scopedBridge.handleRequest({
        version: 1,
        payload: {
            kind: 'request',
            request_id: 'req_scoped_vp',
            revision: 1,
            op: {
                op: 'snapshot',
                include_non_interactive: false,
                max_elements: 50,
                viewport_only: true,
            },
        },
    }));
    const vpNames = vpSnap.payload.result.elements.map((e) => e.name);
    assert.ok(vpNames.includes('Header Action'), 'in-viewport button must be included');
    assert.ok(vpNames.includes('Modal Confirm'), 'in-viewport modal button must be included');
    assert.ok(vpNames.includes('Partial Bottom'), 'partially intersecting button must be included');
    assert.ok(!vpNames.includes('Modal Offscreen'), 'offscreen modal button must be excluded');
    assert.ok(!vpNames.includes('Above Viewport'), 'above-viewport button must be excluded');
    assert.ok(!vpNames.includes('Below Viewport'), 'below-viewport button must be excluded');
    assert.ok(!vpNames.includes('Zero Sized'), 'zero-sized element must be excluded');

    // 5. screenshot_metrics returns scroll dimensions and element bounding rect
    const firstEl = vpSnap.payload.result.elements[0];
    const metricsRaw = scopedBridge.handleRequest({
        version: 1,
        payload: {
            kind: 'request',
            request_id: 'req_screenshot_metrics',
            revision: 1,
            op: {
                op: 'screenshot_metrics',
                element_id: firstEl.bridge_id,
            },
        },
    });
    emitted.push(metricsRaw);
    const metricsRes = JSON.parse(metricsRaw);
    assert.equal(metricsRes.payload.result.status, 'screenshot_metrics');
    assert.equal(metricsRes.payload.result.viewport_width, 1024);
    assert.equal(metricsRes.payload.result.viewport_height, 768);
    assert.ok(metricsRes.payload.result.element_rect);
    assert.ok(metricsRes.payload.result.element_rect.width > 0);

    const missingMetricsRaw = scopedBridge.handleRequest({
        version: 1,
        payload: {
            kind: 'request',
            request_id: 'req_screenshot_metrics_missing',
            revision: 1,
            op: {
                op: 'screenshot_metrics',
                element_id: 'b_nonexistent',
            },
        },
    });
    emitted.push(missingMetricsRaw);
    const missingMetricsRes = JSON.parse(missingMetricsRaw);
    assert.equal(missingMetricsRes.payload.result.status, 'error');
    assert.equal(missingMetricsRes.payload.result.code, 'element_not_found');

    // 6. screenshot_metrics with annotate_element_ids returns bounding rects without mutating DOM
    const annotateIds = vpSnap.payload.result.elements.slice(0, 2).map((el) => el.bridge_id);
    const annotateRaw = scopedBridge.handleRequest({
        version: 1,
        payload: {
            kind: 'request',
            request_id: 'req_screenshot_annotate',
            revision: 1,
            op: {
                op: 'screenshot_metrics',
                annotate_element_ids: [...annotateIds, 'b_nonexistent'],
            },
        },
    });
    emitted.push(annotateRaw);
    const annotateRes = JSON.parse(annotateRaw);
    assert.equal(annotateRes.payload.result.status, 'screenshot_metrics');
    assert.equal(annotateRes.payload.result.annotate_rects.length, annotateIds.length);
    for (let i = 0; i < annotateIds.length; i++) {
        assert.equal(annotateRes.payload.result.annotate_rects[i].element_id, annotateIds[i]);
        assert.ok(annotateRes.payload.result.annotate_rects[i].rect.width > 0);
        assert.ok(annotateRes.payload.result.annotate_rects[i].rect.height > 0);
    }
}

// --- T4: Stable bridge_id across snapshots via WeakMap; no ID reuse on replacement ---
{
    const { bridge, makeDpEl, dpBody } = createDatepickerBridgeSandbox();
    const ephemeral = makeDpEl('button', { id: 'ephemeral-btn', type: 'button' }, { textContent: 'Ephemeral' });
    dpBody.appendChild(ephemeral);

    const s1 = JSON.parse(bridge.handleRequest({
        version: 1,
        payload: {
            kind: 'request',
            request_id: 't4_snap_1',
            revision: 1,
            op: { op: 'snapshot', include_non_interactive: false, max_elements: 100, max_depth: 32 },
        },
    }));
    const s2 = JSON.parse(bridge.handleRequest({
        version: 1,
        payload: {
            kind: 'request',
            request_id: 't4_snap_2',
            revision: 1,
            op: { op: 'snapshot', include_non_interactive: false, max_elements: 100, max_depth: 32 },
        },
    }));

    const search1 = s1.payload.result.elements.find((e) => e.name === 'Search');
    const search2 = s2.payload.result.elements.find((e) => e.name === 'Search');
    const eph1 = s1.payload.result.elements.find((e) => e.name === 'Ephemeral');
    const eph2 = s2.payload.result.elements.find((e) => e.name === 'Ephemeral');
    assert.ok(search1 && search2 && eph1 && eph2, 'T4 setup: elements must exist in both snapshots');
    assert.equal(search2.bridge_id, search1.bridge_id, 'T4: same attached DOM node must keep bridge_id across snapshots');
    assert.equal(eph2.bridge_id, eph1.bridge_id, 'T4: same attached ephemeral node must keep bridge_id across snapshots');

    // Detach ephemeral node and replace with a brand new button with identical attributes/text
    ephemeral.isConnected = false;
    dpBody.children = dpBody.children.filter((c) => c !== ephemeral);
    const replacement = makeDpEl('button', { id: 'ephemeral-btn', type: 'button' }, { textContent: 'Ephemeral' });
    dpBody.appendChild(replacement);

    const clickDetached = JSON.parse(bridge.handleRequest({
        version: 1,
        payload: {
            kind: 'request',
            request_id: 't4_click_detached',
            revision: 1,
            op: { op: 'click', element_id: eph1.bridge_id },
        },
    }));
    assert.equal(clickDetached.payload.result.status, 'error', 'T4: clicking detached node must fail');

    const s3 = JSON.parse(bridge.handleRequest({
        version: 1,
        payload: {
            kind: 'request',
            request_id: 't4_snap_3',
            revision: 1,
            op: { op: 'snapshot', include_non_interactive: false, max_elements: 100, max_depth: 32 },
        },
    }));
    const search3 = s3.payload.result.elements.find((e) => e.name === 'Search');
    const eph3 = s3.payload.result.elements.find((e) => e.name === 'Ephemeral');
    assert.equal(search3.bridge_id, search1.bridge_id, 'T4: untouched Search button must still keep bridge_id');
    assert.notEqual(eph3.bridge_id, eph1.bridge_id, 'T4: different DOM node must not reuse detached node bridge_id');
}

for (const msg of emitted) {
    process.stdout.write(`${msg}\n`);
}

function createDatepickerBridgeSandbox() {
    const fixturePath = path.resolve(__dirname, '../../../tests/fixtures/datepicker.html');
    const fixtureHtml = fs.readFileSync(fixturePath, 'utf8');
    assert.ok(fixtureHtml.includes('id="datepicker-dialog"'), 'datepicker.html must define datepicker-dialog');
    assert.ok(fixtureHtml.includes('January 17, 2026'), 'datepicker.html must define January 17, 2026');

    const rect17 = { left: 200, top: 300, right: 240, bottom: 332, width: 40, height: 32 };
    const defaultRect = { left: 10, top: 10, right: 110, bottom: 40, width: 100, height: 30 };
    function makeDpEl(tag, attrs = {}, props = {}) {
        const el = createElement(tag, attrs, props);
        el.getBoundingClientRect = () => props.rect || defaultRect;
        el.focus = () => {
            el.focused = true;
            dpDoc.activeElement = el;
        };
        return el;
    }

    const destInput = makeDpEl('input', {
        id: 'dest-input',
        type: 'text',
        role: 'combobox',
        'aria-label': 'Destination',
        'aria-expanded': 'false',
    });
    const optAms = makeDpEl('div', { role: 'option', 'data-value': 'Amsterdam', 'aria-selected': 'false' }, { textContent: 'Amsterdam' });
    const destListbox = makeDpEl('div', { id: 'dest-listbox', role: 'listbox', 'aria-label': 'Destination suggestions' });
    destListbox.appendChild(optAms);

    const noopBtn = makeDpEl('button', { id: 'noop-btn', type: 'button' }, { textContent: 'No-op filter' });
    const clearBtnSvgTitle = makeDpEl('title', {}, { textContent: 'Clear' });
    const clearBtnSvg = makeDpEl('svg', { width: '14', height: '14', 'aria-hidden': 'true' });
    clearBtnSvg.appendChild(clearBtnSvgTitle);
    const clearBtn = makeDpEl('button', { id: 'clear-btn', type: 'button', title: 'Clear search' });
    clearBtn.appendChild(clearBtnSvg);
    const searchBtn = makeDpEl('button', { id: 'search-btn', type: 'button' }, { textContent: 'Search' });
    const dialog = makeDpEl('div', { id: 'datepicker-dialog', role: 'dialog', 'aria-label': 'Choose dates' });
    const tabpanel = makeDpEl('div', { role: 'tabpanel', 'aria-label': 'January 2026' });
    dialog.appendChild(tabpanel);

    // 18 nested wrappers (>16 levels deep from body)
    let deepParent = tabpanel;
    for (let i = 1; i <= 18; i += 1) {
        const wrapper = makeDpEl('div', { class: `dp-l${i}` });
        deepParent.appendChild(wrapper);
        deepParent = wrapper;
    }

    const grid = makeDpEl('table', { id: 'calendar-grid', role: 'grid', 'aria-label': 'January 2026' });
    const tbody = makeDpEl('tbody', { id: 'calendar-body' });
    grid.appendChild(tbody);
    deepParent.appendChild(grid);

    let selectedDays = [];
    let currentBtn17 = null;
    const dpListeners = new Map();
    const dpMutationObservers = [];

    function renderCalendar() {
        for (const child of tbody.children) {
            child.isConnected = false;
        }
        tbody.children = [];
        const row = makeDpEl('tr', { role: 'row' });
        for (const info of [
            { day: 16, label: 'January 16, 2026' },
            { day: 17, label: 'January 17, 2026', rect: rect17 },
            { day: 18, label: 'January 18, 2026' },
        ]) {
            const isSelected = selectedDays.includes(info.day);
            const td = makeDpEl('td', {
                role: 'cell',
                tabindex: '0',
                'aria-label': info.label,
            }, { rect: info.rect });
            const btn = makeDpEl('button', {
                type: 'button',
                role: 'gridcell',
                'aria-label': info.label,
                'aria-selected': isSelected ? 'true' : 'false',
            }, { textContent: String(info.day), rect: info.rect });
            btn.click = () => {
                btn.clickedCount += 1;
                if (!selectedDays.includes(info.day)) {
                    selectedDays.push(info.day);
                }
                renderCalendar();
            };
            if (info.day === 17) {
                currentBtn17 = btn;
            }
            td.appendChild(btn);
            row.appendChild(td);
        }
        tbody.appendChild(row);
        for (const obs of dpMutationObservers) {
            obs.records.push({ type: 'childList', target: tbody });
            if (typeof obs.cb === 'function') {
                obs.cb(obs.records);
            }
        }
    }
    renderCalendar();

    const dpBody = makeDpEl('body');
    dpBody.appendChild(destInput);
    dpBody.appendChild(destListbox);
    dpBody.appendChild(noopBtn);
    dpBody.appendChild(clearBtn);
    dpBody.appendChild(searchBtn);
    dpBody.appendChild(dialog);

    const dpDoc = {
        readyState: 'complete',
        URL: 'https://fixture.test/datepicker',
        title: 'Datepicker & Combobox Fixture',
        body: dpBody,
        documentElement: dpBody,
        activeElement: dpBody,
        querySelectorAll() { return []; },
        getElementById(id) {
            if (id === 'calendar-grid') return grid;
            if (id === 'search-btn') return searchBtn;
            if (id === 'noop-btn') return noopBtn;
            return null;
        },
        addEventListener(type, fn) {
            dpListeners.set(type, fn);
        },
    };

    class FakeMutationObserver {
        constructor(cb) {
            this.cb = cb;
            this.records = [];
            dpMutationObservers.push(this);
        }
        observe() {}
        disconnect() {}
        takeRecords() {
            const out = this.records.slice();
            this.records = [];
            return out;
        }
    }

    const dpSandbox = vm.createContext({
        Map,
        Set,
        WeakSet,
        WeakMap,
        Element: MockElement,
        Number,
        String,
        Boolean,
        Array,
        Object,
        JSON,
        Math,
        Date,
        RegExp,
        Error,
        MutationObserver: FakeMutationObserver,
        Event: class Event { constructor(type, opts = {}) { this.type = type; this.bubbles = Boolean(opts.bubbles); } },
        MouseEvent: class MouseEvent { constructor(type, opts = {}) { this.type = type; this.bubbles = Boolean(opts.bubbles); } },
        PointerEvent: class PointerEvent { constructor(type, opts = {}) { this.type = type; this.bubbles = Boolean(opts.bubbles); } },
        document: dpDoc,
        window: null,
        location: { href: 'https://fixture.test/datepicker' },
        innerWidth: 1024,
        innerHeight: 768,
        getComputedStyle: () => ({ display: 'block', visibility: 'visible', opacity: '1' }),
    });
    dpSandbox.window = dpSandbox;
    vm.runInContext(bridgeSource, dpSandbox);
    dpSandbox.__agentBridge.init({ revision: 1 });
    return {
        bridge: dpSandbox.__agentBridge,
        getCurrentBtn17: () => currentBtn17,
        makeDpEl,
        dpBody,
    };
}

function runDatepickerRepro(filter) {
    const all = !filter || filter === 'all';

    // F1: Deeply nested date-picker cells (>16 levels) missing from default snapshot
    if (all || filter === 'f1') {
        const { bridge } = createDatepickerBridgeSandbox();
        const snap = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f1',
                revision: 1,
                op: { op: 'snapshot', include_non_interactive: false, max_elements: 100 },
            },
        }));
        const res = snap.payload.result;
        const jan17 = res.elements.find((e) => e.name === 'January 17, 2026');
        assert.ok(jan17, 'F1: default snapshot must include deeply nested January 17, 2026 cell');
        assert.ok(
            !res.warnings.includes('max depth reached'),
            'F1: default snapshot must not truncate open popup with "max depth reached"',
        );

        // focus: "popup" returns only the topmost open popup subtree
        const popupSnap = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f1_focus_popup',
                revision: 1,
                op: { op: 'snapshot', include_non_interactive: false, max_elements: 100, focus: 'popup' },
            },
        }));
        const popupRes = popupSnap.payload.result;
        assert.ok(
            popupRes.elements.some((e) => e.name === 'January 17, 2026'),
            'F1 focus:popup must include January 17, 2026 from topmost open dialog',
        );
        assert.ok(
            !popupRes.elements.some((e) => e.name === 'Search' || e.name === 'No-op filter' || e.name === 'Destination' || e.name === 'Amsterdam'),
            'F1 focus:popup must exclude elements outside the topmost open popup',
        );

        // focus: "popup" still respects max_elements bounding
        const boundedPopupSnap = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f1_focus_popup_bounded',
                revision: 1,
                op: { op: 'snapshot', include_non_interactive: false, max_elements: 2, focus: 'popup' },
            },
        }));
        const boundedPopupRes = boundedPopupSnap.payload.result;
        assert.ok(boundedPopupRes.elements.length <= 2, 'F1 focus:popup must respect max_elements');
        assert.equal(boundedPopupRes.truncated, true, 'F1 focus:popup with max_elements=2 must be truncated');
        assert.ok(
            boundedPopupRes.warnings.includes('element limit reached'),
            'F1 focus:popup with max_elements=2 must emit element limit reached warning',
        );
    }

    // F2: Stable element IDs across snapshots & document_revision bumps on DOM re-render
    if (all || filter === 'f2') {
        const { bridge } = createDatepickerBridgeSandbox();
        const snap1 = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f2_1',
                revision: 1,
                op: { op: 'snapshot', include_non_interactive: false, max_elements: 100, max_depth: 32 },
            },
        }));
        const rev1 = snap1.payload.revision;
        const search1 = snap1.payload.result.elements.find((e) => e.name === 'Search');
        const jan17_1 = snap1.payload.result.elements.find((e) => e.name === 'January 17, 2026' && e.role === 'gridcell');
        assert.ok(search1 && jan17_1, 'F2 setup: Search and January 17, 2026 must be present when max_depth=32');

        const snap2 = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f2_2',
                revision: rev1,
                op: { op: 'snapshot', include_non_interactive: false, max_elements: 100, max_depth: 32 },
            },
        }));
        const search2 = snap2.payload.result.elements.find((e) => e.name === 'Search');
        const jan17_2 = snap2.payload.result.elements.find((e) => e.name === 'January 17, 2026' && e.role === 'gridcell');
        assert.equal(snap2.payload.revision, rev1, 'F2: revision must not change when DOM is unchanged');
        assert.equal(search2.bridge_id, search1.bridge_id, 'F2: unchanged Search button must keep stable bridge_id');
        assert.equal(jan17_2.bridge_id, jan17_1.bridge_id, 'F2: unchanged Jan 17 button must keep stable bridge_id');

        bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f2_click',
                revision: rev1,
                op: { op: 'click', element_id: jan17_2.bridge_id },
            },
        });

        const snap3 = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f2_3',
                revision: rev1,
                op: { op: 'snapshot', include_non_interactive: false, max_elements: 100, max_depth: 32 },
            },
        }));
        const search3 = snap3.payload.result.elements.find((e) => e.name === 'Search');
        assert.ok(snap3.payload.revision > rev1, 'F2: revision must bump after calendar DOM re-render');
        assert.equal(search3.bridge_id, search1.bridge_id, 'F2: untouched attached Search button must keep bridge_id across re-render');
    }

    // F3: Click reports accurate dom_changed and effect
    if (all || filter === 'f3') {
        const { bridge, makeDpEl, dpBody } = createDatepickerBridgeSandbox();
        const pwInput = makeDpEl('input', { type: 'password', 'aria-label': 'Passcode' });
        const sizeListbox = makeDpEl('div', { role: 'listbox', 'aria-label': 'Size' });
        const optSmall = makeDpEl('div', { role: 'option', 'aria-selected': 'true' }, { textContent: 'Small' });
        const optMedium = makeDpEl('div', { role: 'option', 'aria-selected': 'false' }, { textContent: 'Medium' });
        sizeListbox.appendChild(optSmall);
        sizeListbox.appendChild(optMedium);
        const openPopupBtn = makeDpEl('button', { type: 'button' }, { textContent: 'Open Modal' });
        openPopupBtn.click = () => {
            const modal = makeDpEl('div', { role: 'dialog', 'aria-label': 'Confirm Booking' });
            dpBody.appendChild(modal);
        };
        dpBody.appendChild(pwInput);
        dpBody.appendChild(sizeListbox);
        dpBody.appendChild(openPopupBtn);

        const snap = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f3_snap',
                revision: 1,
                op: { op: 'snapshot', include_non_interactive: false, max_elements: 100, max_depth: 32 },
            },
        }));
        const jan17 = snap.payload.result.elements.find((e) => e.name === 'January 17, 2026' && e.role === 'gridcell');
        const noopBtn = snap.payload.result.elements.find((e) => e.name === 'No-op filter');
        assert.ok(jan17 && noopBtn, 'F3 setup: Jan 17 and No-op filter must be present');

        const clickJan17 = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f3_click_17',
                revision: 1,
                op: { op: 'click', element_id: jan17.bridge_id },
            },
        }));
        assert.equal(clickJan17.payload.result.dom_changed, true, 'F3: click causing calendar re-render must report dom_changed: true');
        assert.ok(clickJan17.payload.result.effect, 'F3: click result must include effect report');
        assert.equal(clickJan17.payload.result.effect.target_state_changed, true, 'F3: calendar re-render must report target_state_changed: true');

        const clickNoop = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f3_click_noop',
                revision: 1,
                op: { op: 'click', element_id: noopBtn.bridge_id },
            },
        }));
        assert.equal(clickNoop.payload.result.dom_changed, false, 'F3: no-op click must report dom_changed: false');
        assert.ok(clickNoop.payload.result.effect, 'F3: no-op click result must include effect report');
        assert.equal(clickNoop.payload.result.effect.target_state_changed, false, 'F3: no-op click must report target_state_changed: false');
        assert.deepEqual(clickNoop.payload.result.effect.aria_changes, []);
        assert.deepEqual(clickNoop.payload.result.effect.new_popups, []);

        // Type into non-sensitive combobox -> value_after populated, focus_changed true
        const destEl = snap.payload.result.elements.find((e) => e.name === 'Destination');
        assert.ok(destEl, 'F3 setup: Destination input must be present');
        const typeDest = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f3_type_dest',
                revision: 1,
                op: { op: 'type', element_id: destEl.bridge_id, text: 'Amsterdam', clear_first: true },
            },
        }));
        assert.equal(typeDest.payload.result.effect.target_state_changed, true);
        assert.equal(typeDest.payload.result.effect.value_after, 'Amsterdam');
        assert.equal(typeDest.payload.result.effect.focus_changed, true);

        // Type into password field -> value_after MUST be null (masked)
        const pwEl = snap.payload.result.elements.find((e) => e.input_type === 'password');
        assert.ok(pwEl, 'F3 setup: password field must exist');
        const typePw = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f3_type_pw',
                revision: 1,
                op: { op: 'type', element_id: pwEl.bridge_id, text: 'super-secret-pw', clear_first: true },
            },
        }));
        assert.equal(typePw.payload.result.effect.target_state_changed, true);
        assert.equal(typePw.payload.result.effect.focus_changed, true);
        assert.equal(typePw.payload.result.effect.value_after, null, 'F3: password value_after must be masked as null');

        // Select option in listbox -> aria_changes reports aria-selected change
        const lbEl = snap.payload.result.elements.find((e) => e.role === 'listbox' && e.name === 'Size');
        assert.ok(lbEl, 'F3 setup: Size listbox must exist');
        const selectMedium = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f3_select_medium',
                revision: 1,
                op: { op: 'select', element_id: lbEl.bridge_id, label: 'Medium' },
            },
        }));
        assert.equal(selectMedium.payload.result.dom_changed, true);
        assert.ok(
            selectMedium.payload.result.effect.aria_changes.some((c) => c.attribute === 'aria-selected' && c.after === 'true'),
            'F3: listbox select must report aria-selected change'
        );

        // Press key without DOM mutation -> dom_changed: false
        const pressNoop = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f3_press_noop',
                revision: 1,
                op: { op: 'press_key', key: 'Escape', modifiers: [] },
            },
        }));
        assert.equal(pressNoop.payload.result.dom_changed, false);
        assert.ok(pressNoop.payload.result.effect);

        // Click opening a dialog -> new_popups populated
        const modalBtn = snap.payload.result.elements.find((e) => e.name === 'Open Modal');
        const clickModal = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f3_click_modal',
                revision: 1,
                op: { op: 'click', element_id: modalBtn.bridge_id },
            },
        }));
        assert.ok(
            clickModal.payload.result.effect.new_popups.some((p) => p.includes('Confirm Booking')),
            'F3: opening a dialog must report it in effect.new_popups'
        );
    }

    // F4: Duplicate cell + gridcell collapsed to one element per date
    if (all || filter === 'f4') {
        const { bridge, makeDpEl, dpBody } = createDatepickerBridgeSandbox();
        const snap = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f4_snap',
                revision: 1,
                op: { op: 'snapshot', include_non_interactive: false, max_elements: 100, max_depth: 32 },
            },
        }));
        const jan17Matches = snap.payload.result.elements.filter((e) => e.name === 'January 17, 2026');
        assert.equal(jan17Matches.length, 1, `F4: expected 1 element for January 17, 2026, got ${jan17Matches.length} (cell + gridcell duplicated)`);
        assert.equal(jan17Matches[0].role, 'gridcell', 'F4: collapsed date cell must keep the interactive gridcell button');

        // Reverse wrapping: non-interactive gridcell wrapping interactive cell with same name/bounds -> keep interactive cell
        const revRect = { left: 300, top: 300, right: 340, bottom: 332, width: 40, height: 32 };
        const outerGridcell = makeDpEl('div', { role: 'gridcell', 'aria-label': 'Reverse Date' }, { rect: revRect });
        const innerCellBtn = makeDpEl('button', { type: 'button', role: 'cell', 'aria-label': 'Reverse Date' }, { textContent: '20', rect: revRect });
        outerGridcell.appendChild(innerCellBtn);
        dpBody.appendChild(outerGridcell);

        // Non-duplicate nested roles must remain untouched:
        // 1) cell wrapping button (role 'button', not 'gridcell') with same name & bounds
        const actionRect = { left: 350, top: 300, right: 390, bottom: 332, width: 40, height: 32 };
        const actionCell = makeDpEl('td', { role: 'cell', tabindex: '0', 'aria-label': 'Nested Action' }, { rect: actionRect });
        const actionBtn = makeDpEl('button', { type: 'button' }, { textContent: 'Nested Action', rect: actionRect });
        actionCell.appendChild(actionBtn);
        dpBody.appendChild(actionCell);

        // 2) cell wrapping gridcell with different name
        const diffNameRect = { left: 400, top: 300, right: 440, bottom: 332, width: 40, height: 32 };
        const diffNameCell = makeDpEl('td', { role: 'cell', tabindex: '0', 'aria-label': 'Cell Label A' }, { rect: diffNameRect });
        const diffNameGridcell = makeDpEl('button', { type: 'button', role: 'gridcell', 'aria-label': 'Gridcell Label B' }, { textContent: '21', rect: diffNameRect });
        diffNameCell.appendChild(diffNameGridcell);
        dpBody.appendChild(diffNameCell);

        // 3) cell wrapping gridcell with different bounds
        const diffBoundsCell = makeDpEl('td', { role: 'cell', tabindex: '0', 'aria-label': 'Diff Bounds' }, { rect: { left: 450, top: 300, right: 550, bottom: 332, width: 100, height: 32 } });
        const diffBoundsGridcell = makeDpEl('button', { type: 'button', role: 'gridcell', 'aria-label': 'Diff Bounds' }, { textContent: '22', rect: { left: 450, top: 300, right: 490, bottom: 332, width: 40, height: 32 } });
        diffBoundsCell.appendChild(diffBoundsGridcell);
        dpBody.appendChild(diffBoundsCell);

        const snap2 = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f4_snap_2',
                revision: 1,
                op: { op: 'snapshot', include_non_interactive: true, max_elements: 100, max_depth: 32 },
            },
        }));
        const revMatches = snap2.payload.result.elements.filter((e) => e.name === 'Reverse Date');
        assert.equal(revMatches.length, 1, 'F4: gridcell wrapping cell with same name/bounds must collapse to 1');
        assert.equal(revMatches[0].role, 'cell', 'F4: collapsed reverse wrapper must keep the interactive cell');

        const nestedActionMatches = snap2.payload.result.elements.filter((e) => e.name === 'Nested Action');
        assert.equal(nestedActionMatches.length, 2, 'F4: non-duplicate nested roles (cell + button) must remain untouched');

        const diffNameA = snap2.payload.result.elements.filter((e) => e.name === 'Cell Label A');
        const diffNameB = snap2.payload.result.elements.filter((e) => e.name === 'Gridcell Label B');
        assert.equal(diffNameA.length, 1, 'F4: cell with different name must remain');
        assert.equal(diffNameB.length, 1, 'F4: gridcell with different name must remain');

        const diffBoundsMatches = snap2.payload.result.elements.filter((e) => e.name === 'Diff Bounds');
        assert.equal(diffBoundsMatches.length, 2, 'F4: cell + gridcell with different bounds must remain untouched');
    }

    // F6: max_elements honoured + unnamed icon buttons get accessible names
    if (all || filter === 'f6') {
        const { bridge, makeDpEl, dpBody } = createDatepickerBridgeSandbox();

        const imgIcon = makeDpEl('img', { src: 'close.png', alt: 'Close dialog' });
        const imgBtn = makeDpEl('button', { id: 'img-icon-btn', type: 'button' });
        imgBtn.appendChild(imgIcon);

        const svgTitle = makeDpEl('title', {}, { textContent: 'Next month' });
        const svgEl = makeDpEl('svg', { width: '16', height: '16' });
        svgEl.appendChild(svgTitle);
        const svgBtn = makeDpEl('button', { id: 'svg-icon-btn', type: 'button' });
        svgBtn.appendChild(svgEl);

        const svgAria = makeDpEl('svg', { 'aria-label': 'Previous month' });
        const svgAriaBtn = makeDpEl('button', { id: 'svg-aria-btn', type: 'button' });
        svgAriaBtn.appendChild(svgAria);

        const submitInput = makeDpEl('input', { id: 'apply-input', type: 'submit', value: 'Apply' }, { value: 'Apply' });

        dpBody.appendChild(imgBtn);
        dpBody.appendChild(svgBtn);
        dpBody.appendChild(svgAriaBtn);
        dpBody.appendChild(submitInput);

        // Add enough extra buttons so total interactive elements > 20
        for (let i = 1; i <= 15; i += 1) {
            dpBody.appendChild(makeDpEl('button', { type: 'button' }, { textContent: `Extra ${i}` }));
        }

        const fullSnap = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f6_names',
                revision: 1,
                op: { op: 'snapshot', include_non_interactive: false, max_elements: 100 },
            },
        }));
        const els = fullSnap.payload.result.elements;
        assert.ok(els.length > 20, 'F6 setup: expected > 20 interactive elements');

        const clearEl = els.find((e) => e.name === 'Clear search');
        assert.ok(clearEl, 'F6: #clear-btn must derive name from title attribute');
        assert.ok(els.some((e) => e.name === 'Close dialog'), 'F6: button with child img[alt] must derive name');
        assert.ok(els.some((e) => e.name === 'Next month'), 'F6: button with child svg > title must derive name');
        assert.ok(els.some((e) => e.name === 'Previous month'), 'F6: button with child svg[aria-label] must derive name');
        assert.ok(els.some((e) => e.name === 'Apply' && e.role === 'button'), 'F6: input[type=submit] must derive name from value');

        const boundedSnap = JSON.parse(bridge.handleRequest({
            version: 1,
            payload: {
                kind: 'request',
                request_id: 'repro_f6_max_elements',
                revision: 1,
                op: { op: 'snapshot', include_non_interactive: false, max_elements: 20 },
            },
        }));
        const bounded = boundedSnap.payload.result;
        assert.ok(bounded.elements.length <= 20, `F6: max_elements:20 must return <= 20 elements, got ${bounded.elements.length}`);
        assert.equal(bounded.truncated, true, 'F6: max_elements:20 on >20 elements must set truncated: true');
        assert.ok(
            bounded.warnings.includes('element limit reached'),
            'F6: max_elements:20 truncation must emit element limit reached warning',
        );
    }

    // F2 storm: rapid mutation storm must be rate-limited (no host flood, no polling)
    // and style/class-only mutations must not bump document_revision
    if (all || filter === 'f2_storm') {
        let fakeNow = 1000;
        let nextTimerId = 1;
        const scheduledTimers = new Map();
        const stormEvents = [];
        let stormObserverCb = null;

        const stormBody = createElement('body');
        const stormBtn = createElement('button', { id: 'storm-btn', type: 'button' }, { textContent: 'Stay' });
        stormBody.appendChild(stormBtn);

        const stormDoc = {
            readyState: 'complete',
            URL: 'https://fixture.test/storm',
            title: 'Storm Fixture',
            body: stormBody,
            documentElement: stormBody,
            activeElement: stormBody,
            querySelectorAll() { return []; },
            getElementById() { return null; },
            addEventListener() {},
        };

        class StormMutationObserver {
            constructor(cb) {
                stormObserverCb = cb;
            }
            observe() {}
            disconnect() {}
        }

        const FakeDate = class extends Date {
            static now() { return fakeNow; }
        };

        const stormSandbox = vm.createContext({
            Map,
            Set,
            WeakSet,
            WeakMap,
            Element: MockElement,
            Number,
            String,
            Boolean,
            Array,
            Object,
            JSON,
            Math,
            Date: FakeDate,
            RegExp,
            Error,
            MutationObserver: StormMutationObserver,
            setTimeout(fn, delay) {
                const id = nextTimerId++;
                scheduledTimers.set(id, { fn, at: fakeNow + (Number(delay) || 0) });
                return id;
            },
            clearTimeout(id) {
                scheduledTimers.delete(id);
            },
            document: stormDoc,
            window: null,
            location: { href: 'https://fixture.test/storm' },
            innerWidth: 1024,
            innerHeight: 768,
            getComputedStyle: () => ({ display: 'block', visibility: 'visible', opacity: '1' }),
        });
        stormSandbox.window = stormSandbox;
        vm.runInContext(bridgeSource, stormSandbox);
        const stormBridge = stormSandbox.__agentBridge;
        stormBridge.init({
            revision: 1,
            postMessage(raw) {
                const parsed = JSON.parse(raw);
                if (parsed.payload && parsed.payload.kind === 'event' && parsed.payload.event.event === 'dom_mutated') {
                    stormEvents.push(parsed.payload.event);
                }
            },
        });

        const s1 = JSON.parse(stormBridge.handleRequest({
            version: 1,
            payload: { kind: 'request', request_id: 'storm_s1', revision: 1, op: { op: 'snapshot', include_non_interactive: false, max_elements: 50 } },
        }));
        assert.equal(s1.payload.revision, 1);

        // Non-significant style/class mutation must NOT bump revision on next snapshot
        stormObserverCb([{ type: 'attributes', attributeName: 'class' }, { type: 'attributes', attributeName: 'style' }]);
        const s2 = JSON.parse(stormBridge.handleRequest({
            version: 1,
            payload: { kind: 'request', request_id: 'storm_s2', revision: 1, op: { op: 'snapshot', include_non_interactive: false, max_elements: 50 } },
        }));
        assert.equal(s2.payload.revision, 1, 'style/class-only mutation must not bump revision');

        // Advance past any cooldown, then fire 500 rapid childList mutations within 10ms
        fakeNow += 500;
        stormEvents.length = 0;
        for (let i = 0; i < 500; i += 1) {
            if (i % 50 === 0) fakeNow += 1;
            stormObserverCb([{ type: 'childList' }]);
        }
        assert.ok(stormEvents.length <= 2, `mutation storm must be throttled, emitted ${stormEvents.length} events immediately`);
        assert.ok(scheduledTimers.size <= 1, `at most 1 trailing timer should be scheduled, got ${scheduledTimers.size}`);

        // Flush the single trailing timer after throttle window
        fakeNow += 200;
        for (const [id, entry] of [...scheduledTimers.entries()]) {
            if (entry.at <= fakeNow) {
                scheduledTimers.delete(id);
                entry.fn();
            }
        }
        assert.ok(stormEvents.length <= 2, `total events for 500-mutation storm must be <= 2, got ${stormEvents.length}`);
        assert.equal(scheduledTimers.size, 0, 'no polling timers should remain when idle');
        assert.equal(stormEvents.every((e) => e.significant === true), true, 'coalesced storm event must preserve significant:true');

        // Next snapshot after storm must bump revision by 1 and preserve Stay button bridge_id
        const s3 = JSON.parse(stormBridge.handleRequest({
            version: 1,
            payload: { kind: 'request', request_id: 'storm_s3', revision: 1, op: { op: 'snapshot', include_non_interactive: false, max_elements: 50 } },
        }));
        assert.equal(s3.payload.revision, 2, 'revision must increment after significant mutation storm');
        assert.equal(s3.payload.result.elements[0].bridge_id, s1.payload.result.elements[0].bridge_id, 'attached element keeps bridge_id');
    }
}

const reproArg = process.argv.find((arg) => arg === '--repro' || arg.startsWith('--repro='));
if (reproArg) {
    const filter = reproArg.includes('=') ? reproArg.split('=')[1] : 'all';
    runDatepickerRepro(filter);
}
