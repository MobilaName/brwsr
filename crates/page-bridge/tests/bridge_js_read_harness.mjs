import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const bridgePath = path.resolve(__dirname, '../../../assets/bridge/bridge-v1.js');
const snapshotPath = path.resolve(__dirname, '../../../assets/bridge/bridge-v1-snapshot.js');
const readPath = path.resolve(__dirname, '../../../assets/bridge/bridge-v1-read.js');
const screenshotPath = path.resolve(__dirname, '../../../assets/bridge/bridge-v1-screenshot.js');
const interactionsPath = path.resolve(__dirname, '../../../assets/bridge/bridge-v1-interactions.js');

const bridgeSource =
    fs.readFileSync(bridgePath, 'utf8') +
    '\n' +
    fs.readFileSync(snapshotPath, 'utf8') +
    '\n' +
    fs.readFileSync(readPath, 'utf8') +
    '\n' +
    fs.readFileSync(screenshotPath, 'utf8') +
    '\n' +
    fs.readFileSync(interactionsPath, 'utf8');

function makeNode(nodeType, tagName, attrs = {}, props = {}) {
    const node = {
        nodeType,
        tagName: tagName ? tagName.toUpperCase() : '',
        attributes: { ...attrs },
        children: [],
        childNodes: [],
        style: props.style || {},
        dataset: props.dataset || {},
        hidden: Boolean(props.hidden),
        isConnected: props.isConnected !== undefined ? props.isConnected : true,
        type: props.type || attrs.type || '',
        value: props.value !== undefined ? props.value : '',
        nodeValue: props.nodeValue !== undefined ? props.nodeValue : '',
        _textContent: props.textContent,
        get textContent() {
            if (this.nodeType === 3) return this.nodeValue;
            if (this._textContent !== undefined) return this._textContent;
            return this.childNodes.map((c) => c.textContent).join('');
        },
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
            if (child.nodeType === 1) {
                this.children.push(child);
            }
            return child;
        },
    };
    return node;
}

const el = (tag, attrs = {}, children = [], props = {}) => {
    const node = makeNode(1, tag, attrs, props);
    for (const child of children) {
        if (typeof child === 'string') {
            node.appendChild(makeNode(3, '', {}, { nodeValue: child }));
        } else {
            node.appendChild(child);
        }
    }
    return node;
};

const nav = el('nav', {}, [
    el('a', { href: '/home' }, ['Home']),
    el('a', { href: '/about' }, ['About']),
    el('a', { href: '/pricing' }, ['Pricing']),
]);

const table = el('table', {}, [
    el('thead', {}, [
        el('tr', {}, [el('th', {}, ['Plan']), el('th', {}, ['Price | Tier'])]),
    ]),
    el('tbody', {}, [
        el('tr', {}, [el('td', {}, ['Free']), el('td', {}, ['\\$0'])]),
        el('tr', {}, [el('td', {}, ['Pro']), el('td', {}, ['$20'])]),
    ]),
]);

const pre = el('pre', {}, [
    el('code', { class: 'language-rust' }, [
        'fn main() {\n    println!("hi");\n}',
        el('script', {}, ['alert("pre-script-leak")']),
        el('span', {}, ['pre-secret-pin'], { dataset: { sensitive: 'true' } }),
    ]),
]);

const article = el('article', { id: 'main-article' }, [
    el('h1', {}, ['Research Guide']),
    el('p', {}, [
        'Inline ',
        el('code', {}, ['ok()', el('span', {}, ['inline-secret'], { dataset: { sensitive: 'true' } })]),
        ' — Read the ',
        el('a', { href: 'https://docs.example.test/api' }, ['API docs']),
        ' for ',
        el('strong', {}, ['details']),
        '.',
    ]),
    el('ul', {}, [
        el('li', {}, ['First item']),
        el('li', {}, ['Second item']),
    ]),
    pre,
    table,
    el('input', { type: 'password', name: 'password' }, [], { value: 'hunter2-secret' }),
    el('input', { type: 'text', autocomplete: 'cc-number' }, [], { value: '4111222233334444' }),
    el('div', { id: 'card-number' }, ['4111-nonform-card']),
    el('span', { 'aria-label': 'password' }, ['aria-pw-secret']),
    el('p', {}, ['top-secret-pin-4321'], { dataset: { sensitive: 'true' } }),
    el('script', {}, ['window.evil = "leaked-script";']),
]);

const footer = el('footer', {}, [el('p', {}, ['Copyright 2026 Example Corp'])]);
const body = el('body', {}, [nav, el('main', {}, [article]), footer]);
const docEl = el('html', {}, [body]);

const doc = {
    URL: 'https://docs.example.test/guide',
    title: 'Research Guide — Docs',
    readyState: 'complete',
    body,
    documentElement: docEl,
    contentType: 'text/html',
    querySelectorAll(selector) {
        const tags = selector.split(',').map((s) => s.trim().toUpperCase());
        const out = [];
        const walk = (node) => {
            if (node.nodeType !== 1) return;
            if (tags.includes(node.tagName) || (selector.includes('[role="main"]') && node.getAttribute('role') === 'main')) {
                out.push(node);
            }
            for (const c of node.children) walk(c);
        };
        walk(this.documentElement);
        return out;
    },
    getElementById() { return null; },
    addEventListener() {},
};

const sandbox = {
    document: doc,
    location: { href: 'https://docs.example.test/guide' },
    getComputedStyle(node) {
        return {
            display: node.style.display || 'block',
            visibility: node.style.visibility || 'visible',
            opacity: node.style.opacity || '1',
        };
    },
    Node: { ELEMENT_NODE: 1, TEXT_NODE: 3 },
    Element: function MockEl() {},
    WeakSet,
    Set,
    Map,
    Date,
    JSON,
    Math,
    Number,
    String,
    Array,
    Object,
};
sandbox.globalThis = sandbox;
sandbox.window = sandbox;

vm.createContext(sandbox);
vm.runInContext(bridgeSource, sandbox);
sandbox.__agentBridge.init({ revision: 1 });

// 1. Default read with include_links = true
const readRespJson = sandbox.__agentBridge.handleRequest(JSON.stringify({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'read_1',
        revision: 1,
        op: { op: 'read', max_chars: 16000, include_links: true },
    },
}));
console.log(readRespJson);
const readResp = JSON.parse(readRespJson);
assert.equal(readResp.payload.result.status, 'read');
const md = readResp.payload.result.markdown;
assert.ok(md.includes('# Research Guide'), 'missing heading');
assert.ok(md.includes('[API docs](https://docs.example.test/api)'), 'missing markdown link');
assert.ok(md.includes('**details**'), 'missing bold');
assert.ok(md.includes('- First item'), 'missing list item');
assert.ok(md.includes('```rust\nfn main()'), 'missing code block');
assert.ok(md.includes('| Plan | Price \\| Tier |'), 'missing table header');
assert.ok(!md.includes('Copyright 2026'), 'footer should be stripped');
assert.ok(!md.includes('Pricing'), 'nav should be stripped');
assert.ok(!md.includes('leaked-script'), 'script should be stripped');
assert.ok(!md.includes('hunter2-secret'), 'password must be stripped');
assert.ok(!md.includes('4111222233334444'), 'card number must be stripped');
assert.ok(!md.includes('4111-nonform-card'), 'non-form sensitive id must be stripped');
assert.ok(!md.includes('aria-pw-secret'), 'non-form sensitive aria-label must be stripped');
assert.ok(!md.includes('top-secret-pin-4321'), 'data-sensitive must be stripped');
assert.ok(!md.includes('pre-script-leak'), 'script inside pre must be stripped');
assert.ok(!md.includes('pre-secret-pin'), 'sensitive inside pre must be stripped');
assert.ok(!md.includes('inline-secret'), 'sensitive inside code must be stripped');
assert.ok(md.includes('`ok()`'), 'safe inline code should remain');

// 2. include_links = false
const noLinksJson = sandbox.__agentBridge.handleRequest(JSON.stringify({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'read_2',
        revision: 1,
        op: { op: 'read', max_chars: 16000, include_links: false },
    },
}));
console.log(noLinksJson);
const noLinksMd = JSON.parse(noLinksJson).payload.result.markdown;
assert.ok(noLinksMd.includes('Read the API docs for'), 'link text should remain');
assert.ok(!noLinksMd.includes('https://docs.example.test/api'), 'link URL should be omitted');

// 3. Truncation at max_chars = 256 without splitting UTF-16 surrogate pairs
const longBody = el('body', {}, [
    el('main', {}, [el('p', {}, ['a'.repeat(255) + '🚀' + 'b'.repeat(20)])]),
]);
doc.body = longBody;
doc.documentElement = el('html', {}, [longBody]);
const truncJson = sandbox.__agentBridge.handleRequest(JSON.stringify({
    version: 1,
    payload: {
        kind: 'request',
        request_id: 'read_3',
        revision: 1,
        op: { op: 'read', max_chars: 256, include_links: true },
    },
}));
console.log(truncJson);
const truncRes = JSON.parse(truncJson).payload.result;
assert.equal(truncRes.truncated, true);
assert.equal(Array.from(truncRes.markdown).length, 256);
assert.equal(truncRes.char_count, 256);
assert.ok(truncRes.markdown.endsWith('🚀'), 'surrogate pair must not be split');
