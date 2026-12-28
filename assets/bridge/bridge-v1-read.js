    var READ_SKIP_TAGS = {
        SCRIPT: true,
        STYLE: true,
        NOSCRIPT: true,
        TEMPLATE: true,
        META: true,
        LINK: true,
        HEAD: true,
        SVG: true,
        IFRAME: true,
        NAV: true,
        FOOTER: true,
        ASIDE: true
    };

    var READ_SKIP_ROLES = {
        navigation: true,
        banner: true,
        contentinfo: true,
        complementary: true
    };

    var READ_FORM_TAGS = {
        INPUT: true,
        TEXTAREA: true,
        SELECT: true
    };

    function isSkippedReadElement(el, doc) {
        if (!el) {
            return true;
        }
        var tag = getTagName(el);
        if (READ_SKIP_TAGS[tag]) {
            return true;
        }
        var role = (getAttr(el, 'role') || '').trim().toLowerCase();
        if (role && READ_SKIP_ROLES[role]) {
            return true;
        }
        if (READ_FORM_TAGS[tag]) {
            return true;
        }
        if (typeof isSensitiveElement === 'function' && isSensitiveElement(el)) {
            return true;
        }
        if (el.dataset && String(el.dataset.sensitive || '').toLowerCase() === 'true') {
            return true;
        }
        if (getAttr(el, 'data-sensitive') === 'true') {
            return true;
        }
        if (typeof isVisible === 'function' && !isVisible(el, doc)) {
            return true;
        }
        return false;
    }

    function normalizeInlineText(text) {
        return String(text || '').replace(/\s+/g, ' ');
    }

    function collectPlainTextScore(el, doc) {
        if (!el || isSkippedReadElement(el, doc)) {
            return { textLen: 0, linkLen: 0, pCount: 0 };
        }
        var tag = getTagName(el);
        if (tag === 'A') {
            var aLen = normalizeInlineText(el.textContent).trim().length;
            return { textLen: aLen, linkLen: aLen, pCount: 0 };
        }
        var textLen = 0;
        var linkLen = 0;
        var pCount = tag === 'P' ? 1 : 0;
        var children = el.childNodes || [];
        for (var i = 0; i < children.length; i++) {
            var child = children[i];
            if (child.nodeType === 3) {
                textLen += normalizeInlineText(child.nodeValue).trim().length;
            } else if (child.nodeType === 1) {
                var sub = collectPlainTextScore(child, doc);
                textLen += sub.textLen;
                linkLen += sub.linkLen;
                pCount += sub.pCount;
            }
        }
        return { textLen: textLen, linkLen: linkLen, pCount: pCount };
    }

    function scoreContainer(el, doc) {
        var stats = collectPlainTextScore(el, doc);
        if (stats.textLen === 0) {
            return 0;
        }
        var nonLink = Math.max(0, stats.textLen - stats.linkLen);
        var linkDensity = stats.linkLen / stats.textLen;
        if (linkDensity > 0.65 && stats.textLen < 400) {
            return 0;
        }
        return nonLink + stats.pCount * 40 - Math.round(stats.linkLen * 0.5);
    }

    function pickBestCandidate(candidates, doc) {
        var best = null;
        var bestScore = 0;
        for (var i = 0; i < candidates.length; i++) {
            var el = candidates[i];
            if (isSkippedReadElement(el, doc)) {
                continue;
            }
            var score = scoreContainer(el, doc);
            if (score > bestScore) {
                bestScore = score;
                best = el;
            }
        }
        return best;
    }

    function selectMainContentRoot(doc) {
        var body = doc.body || doc.documentElement;
        if (!body) {
            return null;
        }
        if (typeof doc.querySelectorAll === 'function') {
            var mains = doc.querySelectorAll('main, [role="main"]');
            var bestMain = pickBestCandidate(mains, doc);
            if (bestMain) {
                return bestMain;
            }
            var articles = doc.querySelectorAll('article');
            var bestArticle = pickBestCandidate(articles, doc);
            if (bestArticle) {
                return bestArticle;
            }
            var blocks = doc.querySelectorAll('section, div');
            var bestBlock = pickBestCandidate(blocks, doc);
            if (bestBlock) {
                return bestBlock;
            }
        }
        return body;
    }

    function extractInlineMarkdown(node, doc, opts) {
        if (!node) {
            return '';
        }
        if (node.nodeType === 3) {
            return normalizeInlineText(node.nodeValue);
        }
        if (node.nodeType !== 1 || isSkippedReadElement(node, doc)) {
            return '';
        }
        var tag = getTagName(node);
        if (tag === 'BR') {
            return '\n';
        }
        if (tag === 'CODE') {
            var codeText = extractRawTextSafe(node, doc).replace(/\s+/g, ' ').trim();
            return codeText ? '`' + codeText + '`' : '';
        }
        var inner = '';
        var children = node.childNodes || [];
        for (var i = 0; i < children.length; i++) {
            inner += extractInlineMarkdown(children[i], doc, opts);
        }
        if (tag === 'A') {
            var linkText = inner.trim();
            if (!linkText) {
                return '';
            }
            var href = (getAttr(node, 'href') || '').trim();
            if (!opts.includeLinks || !href || href === '#' || /^javascript:/i.test(href)) {
                return linkText;
            }
            return '[' + linkText + '](' + href + ')';
        }
        if (tag === 'STRONG' || tag === 'B') {
            var strongText = inner.trim();
            return strongText ? '**' + strongText + '**' : '';
        }
        if (tag === 'EM' || tag === 'I') {
            var emText = inner.trim();
            return emText ? '*' + emText + '*' : '';
        }
        return inner;
    }

    function extractInlineChildren(el, doc, opts) {
        var out = '';
        var children = el.childNodes || [];
        for (var i = 0; i < children.length; i++) {
            out += extractInlineMarkdown(children[i], doc, opts);
        }
        return out.replace(/[ \t]+/g, ' ').trim();
    }

    function extractRawTextSafe(node, doc) {
        if (!node) {
            return '';
        }
        if (node.nodeType === 3) {
            return String(node.nodeValue || '');
        }
        if (node.nodeType !== 1 || isSkippedReadElement(node, doc)) {
            return '';
        }
        var out = '';
        var children = node.childNodes || [];
        for (var i = 0; i < children.length; i++) {
            out += extractRawTextSafe(children[i], doc);
        }
        return out;
    }

    function extractCodeBlock(preEl, doc) {
        var lang = '';
        var children = preEl.children || [];
        for (var i = 0; i < children.length; i++) {
            if (getTagName(children[i]) === 'CODE') {
                var cls = getAttr(children[i], 'class') || '';
                var match = cls.match(/(?:language|lang)-([a-zA-Z0-9_+-]+)/);
                if (match) {
                    lang = match[1];
                }
                break;
            }
        }
        var raw = extractRawTextSafe(preEl, doc).replace(/\r\n/g, '\n').replace(/^\n+|\n+$/g, '');
        if (!raw) {
            return '';
        }
        return '```' + lang + '\n' + raw + '\n```';
    }

    function collectTableRows(tableEl, doc) {
        var rows = [];
        var stack = [];
        var direct = tableEl.children || [];
        for (var i = direct.length - 1; i >= 0; i--) {
            stack.push(direct[i]);
        }
        while (stack.length > 0) {
            var node = stack.pop();
            if (!node || isSkippedReadElement(node, doc)) {
                continue;
            }
            var tag = getTagName(node);
            if (tag === 'TR') {
                rows.push(node);
            } else if (tag === 'THEAD' || tag === 'TBODY' || tag === 'TFOOT') {
                var sub = node.children || [];
                for (var j = sub.length - 1; j >= 0; j--) {
                    stack.push(sub[j]);
                }
            }
        }
        return rows;
    }

    function extractTableMarkdown(tableEl, doc, opts) {
        var trs = collectTableRows(tableEl, doc);
        if (!trs.length) {
            return '';
        }
        var matrix = [];
        var maxCols = 0;
        for (var r = 0; r < trs.length; r++) {
            var cells = trs[r].children || [];
            var rowCells = [];
            for (var c = 0; c < cells.length; c++) {
                var cellTag = getTagName(cells[c]);
                if (cellTag !== 'TH' && cellTag !== 'TD') {
                    continue;
                }
                var cellText = extractInlineChildren(cells[c], doc, opts)
                    .replace(/\|/g, '\\|')
                    .replace(/\n+/g, ' ');
                rowCells.push(cellText);
            }
            if (rowCells.length > 0) {
                maxCols = Math.max(maxCols, rowCells.length);
                matrix.push(rowCells);
            }
        }
        if (!matrix.length || maxCols === 0) {
            return '';
        }
        var lines = [];
        for (var i = 0; i < matrix.length; i++) {
            while (matrix[i].length < maxCols) {
                matrix[i].push('');
            }
            lines.push('| ' + matrix[i].join(' | ') + ' |');
            if (i === 0) {
                var sep = [];
                for (var k = 0; k < maxCols; k++) {
                    sep.push('---');
                }
                lines.push('| ' + sep.join(' | ') + ' |');
            }
        }
        return lines.join('\n');
    }

    function extractListMarkdown(listEl, doc, opts, depth) {
        var ordered = getTagName(listEl) === 'OL';
        var indent = '';
        for (var d = 0; d < depth; d++) {
            indent += '  ';
        }
        var lines = [];
        var items = listEl.children || [];
        var num = 1;
        for (var i = 0; i < items.length; i++) {
            var li = items[i];
            if (getTagName(li) !== 'LI' || isSkippedReadElement(li, doc)) {
                continue;
            }
            var prefix = ordered ? String(num++) + '. ' : '- ';
            var inlineParts = [];
            var nestedBlocks = [];
            var children = li.childNodes || [];
            for (var c = 0; c < children.length; c++) {
                var child = children[c];
                if (child.nodeType === 1 && (getTagName(child) === 'UL' || getTagName(child) === 'OL')) {
                    var nested = extractListMarkdown(child, doc, opts, depth + 1);
                    if (nested) {
                        nestedBlocks.push(nested);
                    }
                } else {
                    inlineParts.push(extractInlineMarkdown(child, doc, opts));
                }
            }
            var text = inlineParts.join('').replace(/[ \t]+/g, ' ').trim();
            if (text) {
                lines.push(indent + prefix + text);
            }
            for (var n = 0; n < nestedBlocks.length; n++) {
                lines.push(nestedBlocks[n]);
            }
        }
        return lines.join('\n');
    }

    function extractBlockMarkdown(el, doc, opts, blocks) {
        if (!el || isSkippedReadElement(el, doc)) {
            return;
        }
        var tag = getTagName(el);
        if (/^H[1-6]$/.test(tag)) {
            var level = Number(tag.slice(1));
            var hText = extractInlineChildren(el, doc, opts);
            if (hText) {
                blocks.push(new Array(level + 1).join('#') + ' ' + hText);
            }
            return;
        }
        if (tag === 'PRE') {
            var codeBlock = extractCodeBlock(el, doc);
            if (codeBlock) {
                blocks.push(codeBlock);
            }
            return;
        }
        if (tag === 'TABLE') {
            var tableMd = extractTableMarkdown(el, doc, opts);
            if (tableMd) {
                blocks.push(tableMd);
            }
            return;
        }
        if (tag === 'UL' || tag === 'OL') {
            var listMd = extractListMarkdown(el, doc, opts, 0);
            if (listMd) {
                blocks.push(listMd);
            }
            return;
        }
        if (tag === 'BLOCKQUOTE') {
            var qText = extractInlineChildren(el, doc, opts);
            if (qText) {
                blocks.push('> ' + qText.replace(/\n/g, '\n> '));
            }
            return;
        }
        if (tag === 'HR') {
            blocks.push('---');
            return;
        }
        if (tag === 'P') {
            var pText = extractInlineChildren(el, doc, opts);
            if (pText) {
                blocks.push(pText);
            }
            return;
        }
        var children = el.childNodes || [];
        var inlineBuf = '';
        for (var i = 0; i < children.length; i++) {
            var child = children[i];
            if (child.nodeType === 3) {
                inlineBuf += normalizeInlineText(child.nodeValue);
            } else if (child.nodeType === 1) {
                var cTag = getTagName(child);
                if (
                    /^(H[1-6]|P|DIV|SECTION|ARTICLE|MAIN|HEADER|UL|OL|PRE|TABLE|BLOCKQUOTE|HR)$/.test(cTag)
                ) {
                    var flushed = inlineBuf.replace(/[ \t]+/g, ' ').trim();
                    if (flushed) {
                        blocks.push(flushed);
                    }
                    inlineBuf = '';
                    extractBlockMarkdown(child, doc, opts, blocks);
                } else {
                    inlineBuf += extractInlineMarkdown(child, doc, opts);
                }
            }
        }
        var tail = inlineBuf.replace(/[ \t]+/g, ' ').trim();
        if (tail) {
            blocks.push(tail);
        }
    }

    function truncateCodePoints(str, maxChars) {
        var chars = Array.from(str);
        if (chars.length <= maxChars) {
            return { text: str, truncated: false, charCount: chars.length };
        }
        return {
            text: chars.slice(0, maxChars).join(''),
            truncated: true,
            charCount: maxChars
        };
    }

    function handleRead(req) {
        var doc = global.document;
        if (!doc) {
            return makeErrorResult('internal', 'document is unavailable');
        }
        var maxChars = Math.max(256, Math.min(Number(req.max_chars) || 16000, 100000));
        var includeLinks = req.include_links !== false;
        var warnings = [];
        var targetDoc = doc;
        var root = null;

        if (typeof req.root_element_id === 'string' && req.root_element_id.length > 0) {
            var resolved = resolveElement(req.root_element_id);
            if (!resolved.ok) {
                return makeErrorResult(resolved.code, resolved.message);
            }
            root = resolved.element;
            targetDoc = resolved.doc || doc;
        } else if (typeof isNonHtmlDocument === 'function' && isNonHtmlDocument(doc)) {
            var rawText = String((doc.body && doc.body.textContent) || (doc.documentElement && doc.documentElement.textContent) || '').trim();
            var nonHtmlCap = truncateCodePoints(rawText, maxChars);
            if (nonHtmlCap.truncated) {
                pushWarningOnce(warnings, 'content truncated to max_chars');
            }
            return {
                status: 'read',
                url: currentUrl(doc),
                title: String(doc.title || ''),
                markdown: nonHtmlCap.text,
                truncated: nonHtmlCap.truncated,
                char_count: nonHtmlCap.charCount,
                warnings: warnings
            };
        } else {
            root = selectMainContentRoot(doc);
        }

        var blocks = [];
        if (root) {
            extractBlockMarkdown(root, targetDoc, { includeLinks: includeLinks }, blocks);
        }
        var markdown = blocks.join('\n\n').replace(/\n{3,}/g, '\n\n').trim();
        var cap = truncateCodePoints(markdown, maxChars);
        var truncated = cap.truncated;
        if (truncated) {
            markdown = cap.text.trimEnd();
            pushWarningOnce(warnings, 'content truncated to max_chars');
        } else {
            markdown = cap.text;
        }
        if (!markdown) {
            pushWarningOnce(warnings, 'no readable content extracted');
        }

        return {
            status: 'read',
            url: currentUrl(doc),
            title: String(doc.title || ''),
            markdown: markdown,
            truncated: truncated,
            char_count: Array.from(markdown).length,
            warnings: warnings
        };
    }
