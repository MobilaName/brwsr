import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const bridgePath = path.resolve(__dirname, '../../../assets/bridge/bridge-v1.js');
const interactionsPath = path.resolve(__dirname, '../../../assets/bridge/bridge-v1-interactions.js');
const bridgeSource =
    fs.readFileSync(bridgePath, 'utf8') + '\n' + fs.readFileSync(interactionsPath, 'utf8');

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

for (const msg of emitted) {
    process.stdout.write(`${msg}\n`);
}
