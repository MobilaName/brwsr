# MCP Interface Specification

## 1. Transport

Use **MCP Streamable HTTP** on a single local endpoint (default port `51214`):

```text
http://127.0.0.1:51214/mcp
```

The server starts automatically with the desktop app.

Implementation uses `rmcp` (`3.16.0`) mounted on `axum` (`0.8.9`) with MCP protocol `2025-03-26` (ADR-008). Do not implement an obsolete HTTP+SSE transport. Keep protocol negotiation and SDK version explicit in tests.

## 2. Connection discovery

At startup, write a small connection manifest (`mcp-manifest.json`) into the OS application-data directory.

Example:

```json
{
  "schema_version": 1,
  "app": "Brwsr",
  "endpoint": "http://127.0.0.1:51214/mcp",
  "transport": "streamable-http"
}
```

By default, bearer-token authentication is disabled, so `token_file` is omitted from `mcp-manifest.json`. If bearer-token authentication is enabled (e.g. via `reset_auth`), the token is stored in `mcp-token` with `0600` permissions on Unix and referenced by `token_file` in `mcp-manifest.json`.

Do not silently expose the endpoint on the LAN. (Note: a UI button to copy the endpoint/client snippet is planned for the shell and not yet implemented in the minimal macOS chrome.)

## 3. Authentication and request validation

- Bind only to `127.0.0.1` by default (port `51214`, configurable in `settings.mcp_port`).
- Bearer-token authentication is disabled by default (optional if enabled via `reset_auth`).
- Validate the `Origin` header; reject invalid origins.
- Reject unexpected Host values where relevant.
- Apply request body and response size limits.
- Rate-limit expensive operations such as screenshots and snapshots.
- Do not enable wildcard CORS.
- Do not support remote binding in MVP.

A random port reduces accidental conflicts but is not a security control. Authentication and Origin validation are mandatory.

## 4. Tool definitions

Tool names and JSON schemas are versioned API contracts. Keep names stable once released.

### `browser_status`
Input: none.

Returns:
- app version (`app_version`), `git_sha`, and `build_time`;
- MCP protocol version;
- engine name and version where available;
- platform;
- readiness;
- supported capabilities.

### `browser_resize`
Input:
```json
{ "width": 1280, "height": 800 }
```
`width` is bounded to `320..=7680` and `height` is bounded to `480..=4320` (logical pixels, never smaller than `320x480`).

Returns `{ "width": 1280, "height": 800 }`.

### `tabs_list`
Input: none.

Returns an array:
- `tab_id`;
- `url`;
- `title`;
- `loading`;
- `active`;
- `pending_dialog` (present when a native JS dialog is blocking the tab: `{ kind, message, default_value? }`).

### `tabs_open`
Input:
```json
{ "url": "https://example.com" }
```
Returns the new `tab_id`, final/current URL, and loading state.

### `tabs_close`
Input:
```json
{ "tab_id": "tab_..." }
```

### `page_navigate`
Input:
```json
{ "tab_id": "tab_...", "url": "https://example.com/path" }
```

Validate URL schemes. Allow `http` and `https` by default. `file:`, custom schemes, and local application URLs require explicit policy.

### `page_snapshot`
Input:
```json
{
  "tab_id": "tab_...",
  "include_non_interactive": false,
  "max_elements": 500,
  "root_element_id": "el_7f31",
  "expected_revision": 12,
  "viewport_only": false,
  "since_revision": 12,
  "focus": "popup"
}
```
`max_elements` accepts `1..=2000` (default `500`); `include_non_interactive` defaults to `false`; `root_element_id` is optional and restricts traversal to that element's subtree (requires `expected_revision`; cannot be combined with `focus`); `viewport_only` defaults to `false` and restricts collected elements to those intersecting the viewport bounding box; `since_revision` is optional and returns an incremental diff (`diff_mode: true`, `base_revision`, `document_revision`, `added`, `changed`, `removed`) when that revision is in the per-tab snapshot cache, or falls back to a full snapshot with `diff_fallback: "revision_unavailable"` when evicted or cleared by navigation; `focus` is optional (`"popup"` restricts traversal to the topmost open dialog/popup subtree).

Returns (full snapshot):
- `tab_id`;
- `url`;
- `title`;
- `document_revision`;
- `elements`;
- `truncated`;
- `warnings`;
- `diff_fallback` (present as `"revision_unavailable"` only when `since_revision` was requested but not in cache).

Returns (incremental diff when `since_revision` hits cache):
- `tab_id`;
- `url`;
- `title`;
- `diff_mode` (`true`);
- `base_revision`;
- `document_revision`;
- `added`;
- `changed`;
- `removed` (array of `element_id`s from `base_revision`);
- `truncated`;
- `warnings`.

Element example:
```json
{
  "element_id": "el_7f31",
  "role": "button",
  "name": "Continue",
  "visible": true,
  "enabled": true
}
```

Never include password values. Mask sensitive values and avoid collecting hidden fields.

### `page_find`
Input:
```json
{
  "tab_id": "tab_...",
  "query": "search",
  "role": "button",
  "text": "Search",
  "limit": 20,
  "visible_only": false
}
```
`query` is optional (case-insensitive substring match against `name`, `text`, or `role`); `role` is optional (exact case-insensitive role match); `text` is optional (case-insensitive substring match against `text` or `name`); `limit` accepts `1..=50` (default `20`); `visible_only` defaults to `false`. Sensitive, password, and hidden elements are never returned.

Returns:
- `tab_id`;
- `document_revision`;
- `elements` (bounded by `limit`, with registered `element_id`s);
- `total_matches`;
- `truncated`.

### `page_read`
Input:
```json
{
  "tab_id": "tab_...",
  "max_chars": 16000,
  "include_links": true,
  "root_element_id": "el_7f31",
  "expected_revision": 12
}
```
`max_chars` accepts `256..=100000` (default `16000`); `include_links` defaults to `true`; `root_element_id` is optional and requires `expected_revision` when provided.

Extracts main readable content (preferring `<main>`, `[role="main"]`, `<article>`, or the highest text-density container while stripping navigation, footer, aside, script, style, hidden, and sensitive form/input boilerplate) and converts headings, lists, links, code blocks, and HTML tables into bounded Markdown.

Returns:
- `tab_id`;
- `url`;
- `title`;
- `markdown`;
- `truncated`;
- `char_count`;
- `warnings`.

Never include password or payment field values. Raw extracted text is never logged.

### `page_click`
Input:
```json
{
  "tab_id": "tab_...",
  "element_id": "el_7f31",
  "expected_revision": 12
}
```

Reject stale element IDs. Return a structured action result (`performed`, `navigation_observed`, `dom_changed`) and an optional bounded `effect` report:
- `target_state_changed`: whether the target element's state (selected, checked, expanded, disabled, value, or attachment) changed;
- `aria_changes`: bounded list (max 16) of `{ target?, attribute, before?, after? }` ARIA state attribute changes;
- `value_after`: target element value after the action (max 256 chars; always `null` for password/sensitive fields);
- `focus_changed`: whether `document.activeElement` changed;
- `new_popups`: bounded list (max 8) of newly opened visible popups/dialogs/listboxes/menus/grids.

> **Non-trusted-event caveat:** `page_click` dispatches synthetic DOM events (`element.click()`). Sites that gate interactions on `event.isTrusted === true` may ignore synthetic clicks, in which case `performed` is `true` while `dom_changed` and `effect.target_state_changed` remain `false`.

### `page_hover`
Input:
```json
{
  "tab_id": "tab_...",
  "element_id": "el_7f31",
  "expected_revision": 12
}
```

Scrolls the target element into view and dispatches pointer and mouse hover events (`pointerover`, `pointerenter`, `mouseover`, `mouseenter`, `mousemove`). Rejects stale revisions with `STALE_ELEMENT` and reports `dom_changed` when hovering reveals new elements or mutates the DOM.

### `page_drag`
Input:
```json
{
  "tab_id": "tab_...",
  "source_element_id": "el_7f31",
  "target_element_id": "el_8a12",
  "expected_revision": 12
}
```
Or with bounded pixel offsets (`-4000..=4000`) instead of `target_element_id`:
```json
{
  "tab_id": "tab_...",
  "source_element_id": "el_9c04",
  "delta_x": 50,
  "delta_y": 0,
  "expected_revision": 12
}
```

Drags `source_element_id` onto `target_element_id` or by bounded `delta_x`/`delta_y` offsets using pointer and HTML5 drag lifecycle events (and updates `<input type="range">` sliders). Rejects invalid combinations (both or neither target/delta specified, or out-of-range deltas) with `INVALID_ARGUMENT` and stale revisions with `STALE_ELEMENT`.

### `page_type`
Input:
```json
{
  "tab_id": "tab_...",
  "element_id": "el_...",
  "text": "example",
  "expected_revision": 12
}
```

Do not echo typed text in logs or diagnostics. Returns a structured action result (`performed`, `navigation_observed`, `dom_changed`) and an optional bounded `effect` report (`target_state_changed`, `aria_changes`, `value_after`, `focus_changed`, `new_popups`, with `value_after` always `null` for password/sensitive fields). Password inputs are permitted only under the configured sensitive-action policy; their values must never be returned or logged.

### `page_press_key`
Input:
```json
{
  "tab_id": "tab_...",
  "key": "Enter",
  "modifiers": ["Meta"],
  "element_id": "el_...",
  "expected_revision": 12
}
```

Dispatches `keydown`, `keypress`, and `keyup` events to the currently focused element or focuses the optional `element_id` first. Validates an allowlisted key vocabulary (named keys such as `Enter`, `Escape`, `Tab`, `Backspace`, `Delete`, `Space`, `ArrowUp`/`ArrowDown`/`ArrowLeft`/`ArrowRight`, `Home`, `End`, `PageUp`, `PageDown`, `Insert`, `F1`..`F12`, or a single printable ASCII character) and optional `modifiers` (`["Control"|"Alt"|"Shift"|"Meta"]`). Returns a structured action result (`performed`, `navigation_observed`, `dom_changed`) and an optional bounded `effect` report (`target_state_changed`, `aria_changes`, `value_after`, `focus_changed`, `new_popups`). Rejects stale revisions with `STALE_ELEMENT` and never logs key sequences.

### `page_select_option`
Input:
```json
{
  "tab_id": "tab_...",
  "element_id": "el_...",
  "value": "us",
  "expected_revision": 12
}
```

Selects an option in a `<select>` or `[role="listbox"]` element by `value`, `label`, or `index` (mutually exclusive: exactly one must be provided), fires `input` and `change` events, and returns a structured action result (`performed`, `navigation_observed`, `dom_changed`) and an optional bounded `effect` report (`target_state_changed`, `aria_changes`, `value_after`, `focus_changed`, `new_popups`). Rejects stale revisions with `STALE_ELEMENT`, non-select/listbox elements or disabled/missing options with `INVALID_ARGUMENT`, and never logs option values or labels.

### `page_scroll`
Input:
```json
{
  "tab_id": "tab_...",
  "direction": "down",
  "amount": 600
}
```

Bound the scroll amount (`1..=10000` pixels; `direction` in `["up", "down", "left", "right"]`).

### `page_wait`
Input:
```json
{
  "tab_id": "tab_...",
  "condition": "dom_ready",
  "element_id": "el_...",
  "text": "Loading...",
  "pattern": "/dashboard",
  "idle_ms": 500,
  "timeout_ms": 10000
}
```

Supported conditions:
- `navigation_complete`;
- `dom_ready`;
- `element_visible` (`element_id` is required);
- `element_enabled` (`element_id` is required);
- `text_present` (`text` is required, bounded to `1..=1024` bytes);
- `text_gone` (`text` is required, bounded to `1..=1024` bytes);
- `url_matches` (`pattern` substring/prefix is required, bounded to `1..=2048` bytes);
- `network_idle` (`idle_ms` quiet period with zero in-flight `fetch`/`XMLHttpRequest` requests, bounded `100..=5000`, default `500`).

Use bounded timeouts (`timeout_ms`: `1..=30000`, default `10000`).

### `page_act_batch`
Input:
```json
{
  "tab_id": "tab_...",
  "expected_revision": 12,
  "steps": [
    { "action": "type", "element_id": "el_...", "text": "alice" },
    { "action": "credential_fill", "element_id": "el_...", "kind": "password" },
    { "action": "click", "element_id": "el_..." }
  ],
  "stop_on_navigation": true,
  "stop_on_no_effect": false
}
```
Executes a bounded sequence (`1..=20` steps) of interaction primitives (`click`, `hover`, `type`, `press_key`, `select_option`, `scroll`, `wait`, `credential_fill`) sequentially in a single MCP round-trip, enforcing the same capability (`input`), revision (`expected_revision`), and credential-fill origin/vault policies as the standalone tools.
- `stop_on_navigation` (optional, default `true`): aborts remaining steps immediately if a step triggers navigation or changes the document revision (`stopped_reason: "navigation"`).
- `stop_on_no_effect` (optional, default `false`): aborts remaining steps if an action step produces no observable effect (`dom_changed: false`, `navigation_observed: false`, `target_state_changed: false`, `focus_changed: false`, empty `aria_changes`, empty `new_popups`), returning `stopped_reason: "no_effect"`.
- Returns `{ completed_steps, total_steps, final_revision, stopped_reason, step_results }` where each step result includes `{ index, action, performed, navigation_observed, dom_changed, effect? }`; on mid-batch failure, returns a structured error (`isError: true`) with `failed_step_index` and partial `step_results` up to the failing step. Typed text and credential values are never echoed or logged.

### `page_screenshot`
Input:
```json
{
  "tab_id": "tab_...",
  "format": "png",
  "element_id": "el_...",
  "expected_revision": 1,
  "full_page": false,
  "annotate": false
}
```
Supported `format` values: `png` (default), `jpeg`.
- `element_id` (optional) + `expected_revision` (required when `element_id` is set): crops the captured screenshot to the element's viewport-clamped bounding box.
- `full_page` (optional, default `false`): captures the full scrollable page by scrolling and stitching slices in Rust, bounded by `ScreenshotLimits` (`max_dimension`, `max_pixels`, `max_bytes`). If the page height exceeds `max_dimension` or `max_pixels`, the capture is clamped and an additional text content block reports `truncated: true` and `warnings`.
- `annotate` (optional, default `false`): renders Set-of-Mark high-contrast `element_id` badges over visible interactive elements for the current `document_revision` in Rust without mutating the page DOM, and returns an additional text content block with `document_revision`, `width`, `height`, and `annotations` (`element_id`, `role`, `name`, `bounding_box`, `badge`).
- `element_id`, `full_page: true`, and `annotate: true` are mutually exclusive (`INVALID_ARGUMENT` if combined).

Return image content using the MCP SDK's supported image content representation. Enforce maximum dimensions, pixel count, and output size with zero disk persistence.

### Navigation tools
`page_back`, `page_forward`, and `page_reload` each accept `tab_id`.

### `page_dialog_respond`
Input:
```json
{
  "tab_id": "tab_...",
  "action": "accept",
  "prompt_text": "optional answer"
}
```
Resolves an active native JavaScript dialog (`alert`, `confirm`, `prompt`, or `beforeunload`) on `tab_id`. `action` must be `"accept"` or `"dismiss"`. `prompt_text` is optional (used when accepting a `prompt` dialog) and is never logged.

Returns `{ "tab_id": "tab_...", "resolved": true, "action": "accept" }`.

### `page_downloads`
Input:
```json
{
  "action": "list",
  "download_id": "dl_...",
  "timeout_ms": 10000
}
```
- `action` (required): `"list" | "wait" | "cancel"`.
- `download_id`: required for `"wait"` and `"cancel"`, rejected for `"list"`.
- `timeout_ms`: bounded `1..=30000` (default `10000`), valid only for `"wait"`.

Intercepts WebView downloads into the configured managed download directory with sanitized filenames (preventing path traversal), tracks bounded download state (`in_progress` | `completed` | `failed` | `cancelled`, `download_id`, `filename`, `mime_type`, `bytes_received`, and `path` on completion), and respects the user download permission policy (`SECURITY.md` §4).

Returns:
- `action: "list"` -> `{ "action": "list", "downloads": [ { download_id, tab_id?, filename, mime_type?, state, bytes_received, path? } ] }`
- `action: "wait"` -> `{ "action": "wait", "download": { ... } }` once the download reaches a terminal state, or `TIMEOUT` if `timeout_ms` elapses while still `in_progress`.
- `action: "cancel"` -> `{ "action": "cancel", "download": { ... } }` with `state: "cancelled"`.

Reports `PERMISSION_DENIED` when downloads are disallowed by policy and `UNSUPPORTED_CAPABILITY` on unverified platforms without `Capability::Downloads`.

### `page_upload_file`
Input:
```json
{
  "tab_id": "tab_...",
  "element_id": "el_...",
  "expected_revision": 12,
  "paths": ["/path/to/allowed/file.txt"]
}
```
Attaches `1..=10` host-authorized local files to an `<input type="file">` element at `expected_revision`, verifying the input's `multiple` and `accept` constraints and firing `input` + `change` events.

- Every path is canonicalized in Rust and verified to lie strictly inside user-configured allowed upload directories (rejecting `..` traversal and symlinks escaping the allowed root) or explicitly approved via per-request human confirmation (`SECURITY.md` §4); returns `PERMISSION_DENIED` otherwise without echoing filesystem paths.
- Local filesystem paths are never exposed to untrusted page JavaScript (only sanitized basenames, inferred MIME types, and bounded file contents are bridged).
- Rejects non-file inputs, disabled inputs, `multiple` violations, `accept` constraint mismatches, and empty/`>10` path lists with `INVALID_ARGUMENT`, stale revisions with `STALE_ELEMENT`, and unverified platforms without `Capability::FileUpload` with `UNSUPPORTED_CAPABILITY`.
- Never logs file paths or file contents.

### `transcription_status`
Input: none.

Returns:
- `state`: `"idle" | "running" | "stopping"`;
- `session_id`: active session identifier or `null`;
- `source`: active audio source (`"system" | "microphone" | "both"`) or `null`;
- `language`: active language hint or `null`;
- `tab_id`: associated browser tab ID or `null`;
- `model_name`: pinned TinyASR model (`"en-es-it-pt"`);
- `model_ready`: whether the model file is present and non-empty;
- `segments_buffered`: number of buffered transcript segments;
- `dropped_samples`: total PCM samples dropped due to ring-buffer overflow;
- `recent_sessions`: recent persisted transcription session summaries (newest first).

### `transcription_start`
Input:
```json
{
  "source": "both",
  "language": "en",
  "tab_id": "tab_..."
}
```
All fields are optional: `source` defaults to `"both"` (`"system" | "microphone" | "both"`), `language` is a non-empty BCP-47 / ISO-639-1 hint, and `tab_id` associates the session with a browser tab.

Returns the updated `transcription_status` payload with `state: "running"` and the new `session_id`.

### `transcription_read`
Input:
```json
{
  "session_id": "tx-1",
  "since_seq": 0,
  "start_ms": 0,
  "end_ms": 60000,
  "query": "action item",
  "format": "segments",
  "limit": 100
}
```
`session_id` is required; `since_seq` is optional (`minimum: 0`); `start_ms` and `end_ms` are optional millisecond offsets (`start_ms <= end_ms`); `query` is an optional non-empty case-insensitive substring filter; `format` is `"segments" | "text"` (default `"segments"`); `limit` is bounded to `1..=500` (default `100`).

Returns:
- `session_id`;
- `state`;
- `format`: `"segments" | "text"`;
- `segments`: array of `{ seq, start_ms, end_ms, text, source }` (empty when `format` is `"text"`);
- `text`: compact `[HH:MM:SS] (source) text` lines (present when `format` is `"text"`);
- `next_seq`: cursor for the next incremental read;
- `has_more`: boolean indicating whether additional matching segments exist beyond `next_seq`.

Never log transcript text, search queries, or audio samples.

### `transcription_stop`
Input:
```json
{
  "session_id": "tx-1"
}
```
`session_id` is optional; when provided, it must match the active session.

Stops OS-level audio capture, flushes remaining buffered audio, and returns the updated `transcription_status` payload.

### `transcription_delete`
Input:
```json
{
  "session_id": "tx-1"
}
```
`session_id` is required.

Deletes a stopped or past transcription session and all of its persisted segments. Rejects unknown or currently active sessions with `INVALID_ARGUMENT`.

### `credential_list`
Input:
```json
{
  "domain": "example.com"
}
```
`domain` is optional.

Returns non-secret metadata only:
```json
{
  "credentials": [
    {
      "entry_id": "cred_0123456789abcdef",
      "domain": "example.com",
      "allowed_domains": ["sso.example.net"],
      "label": "work",
      "username": "alice@example.com",
      "has_password": true,
      "has_totp": true
    }
  ]
}
```
Never returns passwords or TOTP secrets. Succeeds even while the credential vault (`vault.brwsr`) is locked or uninitialized, because non-secret metadata is readable without unlocking.

### `credential_save`
Input:
```json
{
  "domain": "example.com",
  "allowed_domains": ["sso.example.net"],
  "username": "alice@example.com",
  "label": "work",
  "password": "...",
  "generate_password": false,
  "totp_secret": "..."
}
```
- `domain` is required (`1..=253` host characters); `allowed_domains` is optional (max `16` entries).
- `password` (`1..=1024`) and `generate_password` are mutually exclusive (`INVALID_ARGUMENT` if both set).
- `totp_secret` (`1..=256`) must be valid base32.
- Returns `{ "entry_id": "cred_..." }` only; secrets are stored in the encrypted credential vault (`vault.brwsr`) and never returned.
- Returns `VAULT_LOCKED` if the vault is locked or uninitialized (unlock/initialization is UI-only).

### `credential_update`
Input:
```json
{
  "entry_id": "cred_0123456789abcdef",
  "username": "alice@example.com",
  "label": "personal",
  "password": "...",
  "generate_password": false,
  "totp_secret": "..."
}
```
Updates mutable fields only (`domain` and `allowed_domains` are immutable). Empty `username` or `label` clears that field. Returns `{ "ok": true, "entry_id": "cred_..." }`, or `VAULT_LOCKED` if the vault is locked or uninitialized.

Note: Credential deletion (`delete`) is UI-only and is intentionally not exposed over MCP.

### `credential_fill`
Input:
```json
{
  "tab_id": "tab_...",
  "element_id": "el_...",
  "expected_revision": 3,
  "kind": "password",
  "domain": "example.com",
  "username": "alice@example.com",
  "entry_id": "cred_..."
}
```
- `kind` is required: `"username" | "password" | "otp"`.
- Resolves the matching entry for the tab's current `https` URL (or `domain` override, which requires the tab host to match `allowed_domains` or `domain`), then types the value into `element_id` at `expected_revision` with `clear_first: true`.
- Returns `{ "ok": true, "kind": "password", "entry_id": "cred_..." }` only; never returns the typed secret or OTP code.
- Errors:
  - `PERMISSION_DENIED`: tab URL is not `https`, or `domain` override / `entry_id` is not allowed for the tab host.
  - `INVALID_ARGUMENT`: no matching entry, missing requested `kind` on entry, or multiple matches without `username`/`entry_id` selector (message lists usernames only).
  - `STALE_ELEMENT` / `ELEMENT_NOT_FOUND` / `TAB_NOT_FOUND`: normal element/tab validation.
  - `VAULT_LOCKED`: the credential vault is locked or uninitialized (unlock is UI-only via the browser chrome `Keys` drawer; no MCP unlock tool exists).
  - `ENGINE_ERROR`: vault or metadata store failure.

## 5. Skills (SEP-2640)

The MCP server advertises `resources` and the `io.modelcontextprotocol/skills` extension (`skills/list`, `skills/get`, `resources/list`, `resources/read`) and serves one built-in skill:

- `skill://brwsr/SKILL.md` — guidance for using `brwsr` tools (`page_snapshot`, `element_id` + `expected_revision`, `page_wait`, `page_screenshot`, `transcription_*`, and `credential_*`).

## 6. Error contract

Return structured, actionable errors:
- `INVALID_ARGUMENT`
- `UNAUTHORIZED`
- `ORIGIN_REJECTED`
- `TAB_NOT_FOUND`
- `ELEMENT_NOT_FOUND`
- `STALE_ELEMENT`
- `NAVIGATION_IN_PROGRESS`
- `PERMISSION_DENIED`
- `VAULT_LOCKED`
- `UNSUPPORTED_CAPABILITY`
- `TIMEOUT`
- `ENGINE_ERROR`
- `RESOURCE_LIMIT`

Never return native stack traces or filesystem paths to MCP clients in production mode.

## 7. Concurrency

- Multiple MCP clients may connect.
- Each tab has a serialized command queue.
- Commands for separate tabs may run concurrently where the platform allows.
- A command must not race with tab closure or navigation.
- Snapshot and interaction commands must validate document revision at execution time, not only when the request is received.
- Define deterministic behavior for two agents controlling the same tab. MVP default: serialize commands and return the current revision; do not promise independent control.

## 8. Future compatibility

Potential future tools:
- `page_select_option`;
- `page_hover`;
- `browser_profile_create`;
- `browser_profile_switch`;
- `page_evaluate` (disabled by default; privileged capability);
- network request inspection.

Do not add future tools to the initial implementation merely because they are listed here.
