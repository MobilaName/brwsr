    var MAX_UPLOAD_FILES = 10;

    function decodeBase64ToBytes(b64) {
        if (typeof global.atob !== 'function') {
            throw new Error('atob unavailable');
        }
        var binary = global.atob(b64 || '');
        var bytes = new Uint8Array(binary.length);
        for (var i = 0; i < binary.length; i += 1) {
            bytes[i] = binary.charCodeAt(i);
        }
        return bytes;
    }

    function matchesSingleAcceptToken(fileNameLower, mimeLower, token) {
        if (!token || token === '*/*') {
            return true;
        }
        if (token.charAt(0) === '.') {
            return fileNameLower.length >= token.length &&
                fileNameLower.slice(fileNameLower.length - token.length) === token;
        }
        if (token.slice(-2) === '/*') {
            var prefix = token.slice(0, -1);
            return mimeLower.indexOf(prefix) === 0;
        }
        return mimeLower === token;
    }

    function matchesAcceptConstraint(fileName, mimeType, acceptAttr) {
        if (!acceptAttr || !String(acceptAttr).trim()) {
            return true;
        }
        var fileNameLower = String(fileName || '').toLowerCase();
        var mimeLower = String(mimeType || '').toLowerCase().split(';')[0].trim();
        var tokens = String(acceptAttr).split(',');
        for (var i = 0; i < tokens.length; i += 1) {
            var token = tokens[i].trim().toLowerCase();
            if (!token) {
                continue;
            }
            if (matchesSingleAcceptToken(fileNameLower, mimeLower, token)) {
                return true;
            }
        }
        return false;
    }

    function isMultipleFileInput(el) {
        if (el.multiple === true) {
            return true;
        }
        var attr = getAttr(el, 'multiple');
        return attr !== null && attr !== undefined;
    }

    function buildUploadDataTransfer(files, win) {
        var DataTransferCtor = (win && typeof win.DataTransfer === 'function')
            ? win.DataTransfer
            : global.DataTransfer;
        var FileCtor = (win && typeof win.File === 'function')
            ? win.File
            : global.File;
        if (typeof DataTransferCtor !== 'function' || typeof FileCtor !== 'function') {
            return null;
        }
        var dt = new DataTransferCtor();
        for (var i = 0; i < files.length; i += 1) {
            var spec = files[i];
            var bytes = decodeBase64ToBytes(spec.content_base64);
            var fileObj = new FileCtor([bytes], spec.name, {
                type: spec.mime_type || 'application/octet-stream'
            });
            dt.items.add(fileObj);
        }
        return dt;
    }

    function validateUploadTarget(el, files) {
        if (getTagName(el) !== 'INPUT' || getInputType(el) !== 'file') {
            return makeErrorResult('invalid_request', 'element is not a file input');
        }
        if (!isEnabled(el)) {
            return makeErrorResult('element_not_interactable', 'file input is disabled');
        }
        if (!Array.isArray(files) || files.length === 0 || files.length > MAX_UPLOAD_FILES) {
            return makeErrorResult('invalid_request', 'upload requires between 1 and 10 files');
        }
        if (files.length > 1 && !isMultipleFileInput(el)) {
            return makeErrorResult('invalid_request', 'file input does not allow multiple files');
        }
        var acceptAttr = getAttr(el, 'accept') || el.accept || '';
        for (var i = 0; i < files.length; i += 1) {
            var f = files[i];
            if (!f || typeof f.name !== 'string' || !f.name) {
                return makeErrorResult('invalid_request', 'upload file entry is invalid');
            }
            if (!matchesAcceptConstraint(f.name, f.mime_type, acceptAttr)) {
                return makeErrorResult('invalid_request', 'file does not match input accept constraint');
            }
        }
        return null;
    }

    function handleUploadFile(req) {
        var resolved = resolveElement(req.element_id);
        if (!resolved.ok) {
            return makeErrorResult(resolved.code, resolved.message);
        }
        var el = resolved.element;
        var validationError = validateUploadTarget(el, req.files);
        if (validationError) {
            return validationError;
        }
        var doc = resolved.doc || global.document;
        var win = (doc && doc.defaultView) || global;
        var dt;
        try {
            dt = buildUploadDataTransfer(req.files, win);
        } catch (_err) {
            return makeErrorResult('internal', 'failed to construct upload FileList');
        }
        if (!dt) {
            return makeErrorResult('unsupported', 'DataTransfer or File API unavailable');
        }
        var beforeUrl = currentUrl(global.document);
        var beforeFrameUrl = currentUrl(doc);
        var observer = createDomMutationObserver(el, doc);
        el.files = dt.files;
        dispatchInputEvents(el);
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
