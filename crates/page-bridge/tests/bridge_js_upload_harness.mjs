import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const bridgeSource = [
    '../../../assets/bridge/bridge-v1.js',
    '../../../assets/bridge/bridge-v1-snapshot.js',
    '../../../assets/bridge/bridge-v1-read.js',
    '../../../assets/bridge/bridge-v1-screenshot.js',
    '../../../assets/bridge/bridge-v1-upload.js',
    '../../../assets/bridge/bridge-v1-interactions.js',
]
    .map((rel) => fs.readFileSync(path.resolve(__dirname, rel), 'utf8'))
    .join('\n');

function makeNode(tagName, attrs = {}, props = {}) {
    const events = [];
    const node = {
        nodeType: 1,
        tagName: tagName.toUpperCase(),
        attributes: { ...attrs },
        children: [],
        childNodes: [],
        style: props.style || {},
        dataset: props.dataset || {},
        hidden: Boolean(props.hidden),
        disabled: Boolean(props.disabled),
        multiple: Boolean(props.multiple || Object.prototype.hasOwnProperty.call(attrs, 'multiple')),
        accept: props.accept || attrs.accept || '',
        isConnected: true,
        type: props.type || attrs.type || '',
        value: props.value || '',
        files: null,
        _events: events,
        getAttribute(name) {
            return Object.prototype.hasOwnProperty.call(this.attributes, name)
                ? String(this.attributes[name])
                : null;
        },
        hasAttribute(name) {
            return Object.prototype.hasOwnProperty.call(this.attributes, name);
        },
        appendChild(child) {
            this.childNodes.push(child);
            this.children.push(child);
            return child;
        },
        getBoundingClientRect() {
            return { left: 10, top: 10, width: 120, height: 32, right: 130, bottom: 42 };
        },
        dispatchEvent(ev) {
            events.push(ev.type);
            return true;
        },
    };
    return node;
}

class FakeFile {
    constructor(parts, name, options = {}) {
        this.parts = parts;
        this.name = name;
        this.type = options.type || '';
        this.size = parts.reduce((acc, p) => acc + (p.byteLength || p.length || 0), 0);
    }
}

class FakeDataTransfer {
    constructor() {
        const list = [];
        this._list = list;
        this.items = {
            add(file) {
                list.push(file);
            },
        };
    }
    get files() {
        return this._list;
    }
}

class FakeEvent {
    constructor(type, init = {}) {
        this.type = type;
        Object.assign(this, init);
    }
}

const body = makeNode('body');
const singleInput = makeNode('input', { id: 'single', type: 'file', accept: '.txt,image/*' });
const multiInput = makeNode('input', { id: 'multi', type: 'file', multiple: '' });
const textInput = makeNode('input', { id: 'txt', type: 'text' });
const disabledInput = makeNode('input', { id: 'dis', type: 'file', disabled: '' }, { disabled: true });
body.appendChild(singleInput);
body.appendChild(multiInput);
body.appendChild(textInput);
body.appendChild(disabledInput);

const document = {
    URL: 'https://upload.example.test/',
    title: 'Upload Harness',
    readyState: 'complete',
    body,
    documentElement: body,
    location: { href: 'https://upload.example.test/' },
    addEventListener() {},
};

const sandbox = {
    document,
    location: document.location,
    window: null,
    Event: FakeEvent,
    InputEvent: FakeEvent,
    File: FakeFile,
    DataTransfer: FakeDataTransfer,
    Uint8Array,
    atob: (b64) => Buffer.from(b64, 'base64').toString('binary'),
    getComputedStyle: () => ({ display: 'block', visibility: 'visible', opacity: '1' }),
};
sandbox.window = sandbox;
sandbox.globalThis = sandbox;
document.defaultView = sandbox;

vm.runInNewContext(bridgeSource, sandbox);
sandbox.__agentBridge.init({ revision: 1 });

const snapRaw = sandbox.__agentBridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'snap_1',
        revision: 1,
        op: { op: 'snapshot', include_non_interactive: false, max_elements: 50, max_text_len: 100, max_depth: 10 },
    },
});
console.log(snapRaw);
const snap = JSON.parse(snapRaw);
const byId = {};
for (const el of snap.payload.result.elements) {
    byId[el.bridge_id] = el;
}
const ids = snap.payload.result.elements.map((e) => e.bridge_id);
assert.equal(ids.length, 4);
const [singleId, multiId, textId, disabledId] = ids;

// 1. Valid single-file upload matching accept (.txt)
const okSingleRaw = sandbox.__agentBridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'up_1',
        revision: 1,
        op: {
            op: 'upload_file',
            element_id: singleId,
            files: [{ name: 'hello.txt', mime_type: 'text/plain', content_base64: Buffer.from('hello').toString('base64') }],
        },
    },
});
console.log(okSingleRaw);
const okSingle = JSON.parse(okSingleRaw);
assert.equal(okSingle.payload.result.status, 'action');
assert.equal(okSingle.payload.result.performed, true);
assert.equal(singleInput.files.length, 1);
assert.equal(singleInput.files[0].name, 'hello.txt');
assert.equal(singleInput.files[0].size, 5);
assert.deepEqual(singleInput._events, ['input', 'change']);

// 2. Reject multiple files on single-file input
const rejectMultiRaw = sandbox.__agentBridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'up_2',
        revision: 1,
        op: {
            op: 'upload_file',
            element_id: singleId,
            files: [
                { name: 'a.txt', mime_type: 'text/plain', content_base64: 'YQ==' },
                { name: 'b.txt', mime_type: 'text/plain', content_base64: 'Yg==' },
            ],
        },
    },
});
console.log(rejectMultiRaw);
const rejectMulti = JSON.parse(rejectMultiRaw);
assert.equal(rejectMulti.payload.result.status, 'error');
assert.equal(rejectMulti.payload.result.code, 'invalid_request');

// 3. Reject file violating accept attribute (.pdf not in .txt,image/*)
const rejectAcceptRaw = sandbox.__agentBridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'up_3',
        revision: 1,
        op: {
            op: 'upload_file',
            element_id: singleId,
            files: [{ name: 'doc.pdf', mime_type: 'application/pdf', content_base64: 'JXBERg==' }],
        },
    },
});
console.log(rejectAcceptRaw);
const rejectAccept = JSON.parse(rejectAcceptRaw);
assert.equal(rejectAccept.payload.result.status, 'error');
assert.equal(rejectAccept.payload.result.code, 'invalid_request');

// 4. Valid multi-file upload on <input type="file" multiple>
const okMultiRaw = sandbox.__agentBridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'up_4',
        revision: 1,
        op: {
            op: 'upload_file',
            element_id: multiId,
            files: [
                { name: 'one.txt', mime_type: 'text/plain', content_base64: 'MQ==' },
                { name: 'two.png', mime_type: 'image/png', content_base64: 'Mg==' },
            ],
        },
    },
});
console.log(okMultiRaw);
const okMulti = JSON.parse(okMultiRaw);
assert.equal(okMulti.payload.result.status, 'action');
assert.equal(multiInput.files.length, 2);
assert.deepEqual(multiInput._events, ['input', 'change']);

// 5. Reject non-file input (<input type="text">)
const rejectTextRaw = sandbox.__agentBridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'up_5',
        revision: 1,
        op: {
            op: 'upload_file',
            element_id: textId,
            files: [{ name: 'one.txt', mime_type: 'text/plain', content_base64: 'MQ==' }],
        },
    },
});
console.log(rejectTextRaw);
const rejectText = JSON.parse(rejectTextRaw);
assert.equal(rejectText.payload.result.status, 'error');
assert.equal(rejectText.payload.result.code, 'invalid_request');

// 6. Reject disabled file input
const rejectDisabledRaw = sandbox.__agentBridge.handleRequest({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'up_6',
        revision: 1,
        op: {
            op: 'upload_file',
            element_id: disabledId,
            files: [{ name: 'one.txt', mime_type: 'text/plain', content_base64: 'MQ==' }],
        },
    },
});
console.log(rejectDisabledRaw);
const rejectDisabled = JSON.parse(rejectDisabledRaw);
assert.equal(rejectDisabled.payload.result.status, 'error');
assert.equal(rejectDisabled.payload.result.code, 'element_not_interactable');
