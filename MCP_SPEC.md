# MCP Interface Specification

## 1. Transport

Use **MCP Streamable HTTP** on a single local endpoint:

```text
http://127.0.0.1:<port>/mcp
```

The server starts automatically with the desktop app.

Implementation uses `rmcp` (`3.16.0`) mounted on `axum` (`0.8.9`) with MCP protocol `2025-03-26` (ADR-008). Do not implement an obsolete HTTP+SSE transport. Keep protocol negotiation and SDK version explicit in tests.

## 2. Connection discovery

At startup, write a small connection manifest (`mcp-manifest.json`) into the OS application-data directory.

Example:

```json
{
  "schema_version": 1,
  "app": "Agent Browser",
  "endpoint": "http://127.0.0.1:43127/mcp",
  "transport": "streamable-http",
  "token_file": "/path/to/app-data/mcp-token"
}
```

The manifest must not contain the authentication token. In MVP, the token is stored in `mcp-token` with `0600` permissions on Unix (ADR-010); OS keychain integration is deferred post-MVP.

Do not silently expose the endpoint on the LAN. (Note: a UI button to copy the endpoint/client snippet is planned for the shell and not yet implemented in the minimal macOS chrome.)

## 3. Authentication and request validation

- Bind only to `127.0.0.1` by default.
- Require a bearer token for every MCP request.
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
- app version;
- MCP protocol version;
- engine name and version where available;
- platform;
- readiness;
- supported capabilities.

### `tabs_list`
Input: none.

Returns an array:
- `tab_id`;
- `url`;
- `title`;
- `loading`;
- `active`.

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
  "max_elements": 500
}
```
`max_elements` accepts `1..=2000` (default `500`); `include_non_interactive` defaults to `false`.

Returns:
- `tab_id`;
- `url`;
- `title`;
- `document_revision`;
- `elements`;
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

### `page_click`
Input:
```json
{
  "tab_id": "tab_...",
  "element_id": "el_7f31",
  "expected_revision": 12
}
```

Reject stale element IDs. Return a structured action result and whether navigation or a major DOM change was observed.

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

Do not echo typed text in logs or diagnostics. Password inputs are permitted only under the configured sensitive-action policy; their values must never be returned or logged.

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
  "timeout_ms": 10000
}
```

Supported conditions for MVP:
- `navigation_complete`;
- `dom_ready`;
- `element_visible` (`element_id` is optional in the schema and required when `condition` is `element_visible`).

Use bounded timeouts (`timeout_ms`: `1..=30000`, default `10000`).

### `page_screenshot`
Input:
```json
{
  "tab_id": "tab_...",
  "format": "png"
}
```
Supported `format` values: `png` (default), `jpeg`.

Return image content using the MCP SDK's supported image content representation. Enforce maximum dimensions and output size.

### Navigation tools
`page_back`, `page_forward`, and `page_reload` each accept `tab_id`.

## 5. Error contract

Return structured, actionable errors:
- `INVALID_ARGUMENT`
- `UNAUTHORIZED`
- `ORIGIN_REJECTED`
- `TAB_NOT_FOUND`
- `ELEMENT_NOT_FOUND`
- `STALE_ELEMENT`
- `NAVIGATION_IN_PROGRESS`
- `PERMISSION_DENIED`
- `UNSUPPORTED_CAPABILITY`
- `TIMEOUT`
- `ENGINE_ERROR`
- `RESOURCE_LIMIT`

Never return native stack traces or filesystem paths to MCP clients in production mode.

## 6. Concurrency

- Multiple MCP clients may connect.
- Each tab has a serialized command queue.
- Commands for separate tabs may run concurrently where the platform allows.
- A command must not race with tab closure or navigation.
- Snapshot and interaction commands must validate document revision at execution time, not only when the request is received.
- Define deterministic behavior for two agents controlling the same tab. MVP default: serialize commands and return the current revision; do not promise independent control.

## 7. Future compatibility

Potential future tools:
- `page_select_option`;
- `page_press_key`;
- `page_hover`;
- `page_downloads`;
- `browser_profile_create`;
- `browser_profile_switch`;
- `page_evaluate` (disabled by default; privileged capability);
- network request inspection.

Do not add future tools to the initial implementation merely because they are listed here.
