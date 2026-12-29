# Security Model

## 1. Threat model

Brwsr is a local browser controlled by local AI agents. Treat all webpages, page scripts, page text, MCP clients, and tool arguments as untrusted.

Primary risks:
- a malicious website attempting to invoke local privileged functionality;
- DNS rebinding or browser-origin attacks against the local MCP server;
- an unauthorized local process connecting to MCP;
- an agent being tricked by page content into taking unsafe actions;
- sensitive form values or session data leaking through snapshots, logs, or screenshots;
- cross-tab or cross-profile data leakage.

## 2. Network boundary

Required defaults:
- bind MCP to `127.0.0.1`, never `0.0.0.0`;
- bearer-token authentication is disabled by default for local convenience (optional when configured via `reset_auth`);
- validate `Origin` and reject invalid origins;
- no wildcard CORS;
- no LAN access in MVP;
- rotate token on user request;
- default fixed loopback port `51214` (configurable in SQLite `settings.mcp_port`).

Localhost is not a complete security boundary. Authentication is still required.

## 3. JavaScript bridge

The injected bridge is page-context code and must be considered observable and potentially tamperable by the page.

Rules:
- never expose native file, shell, process, or arbitrary network APIs to page JavaScript;
- bridge messages must use a strict schema;
- native code validates every message and command;
- do not treat page-originated messages as proof of user or agent authorization;
- scope element IDs to tab and document revision;
- do not expose bearer tokens to the page;
- use a private, per-WebView message channel where the platform supports it; otherwise design a narrow, non-secret bridge protocol.

The bridge should only implement browser interaction primitives. Privileged decisions remain in Rust.

## 4. Permissions

MVP policy:
- navigation to HTTP/HTTPS: allowed by default;
- clicking and typing: allowed after MCP authentication;
- typing into password/payment fields: governed by a configurable sensitive-input policy;
- file chooser / file upload (`page_upload_file`): governed by `UploadPolicy` (defaults to `deny`); every requested path is canonicalized in Rust and restricted strictly to user-configured allowed upload directories (rejecting `..` traversal and symlinks escaping the root) or explicit per-request human confirmation, returning `PERMISSION_DENIED` otherwise without leaking paths; arbitrary filesystem paths are never exposed to untrusted page JavaScript;
- downloads: governed by `DownloadPolicy` (`deny`, `allow`, or explicit `allow_hosts` host allowlist); accepted downloads are written exclusively into the configured managed download directory with sanitized single-segment filenames (preventing path traversal, dotfiles, control chars, and reserved device names); denied downloads are cancelled before writing to disk and `page_downloads` returns `PERMISSION_DENIED`;
- camera/microphone/geolocation/notifications: follow native WebView permission prompts; never auto-grant;
- clipboard read: disabled by default;
- clipboard write: explicit policy;
- arbitrary JavaScript: not exposed as a standard MVP tool;
- local file URLs and custom schemes: denied unless explicitly enabled.

## 5. Sensitive data

Never log:
- passwords;
- payment card data;
- cookies;
- authorization headers;
- MCP bearer tokens;
- full typed text;
- page contents by default;
- prompts or model completions.

Snapshots must:
- omit password values;
- mask likely payment and secret fields;
- avoid hidden input values;
- apply response-size limits.

### Credential vault (ADR-013)

- Passwords and TOTP seeds live only in the OS keychain (service `brwsr`, account `<entry_id>:password|totp`); SQLite stores non-secret metadata only (domain, label, username, presence flags).
- Agents never receive secret values: `credential_fill` resolves the secret in Rust and types it through the existing engine path; generated passwords are never returned.
- Fill requires an `https` tab whose host equals the entry domain (or a registered `allowed_domains` alias) or is a subdomain of it; look-alike hosts are rejected. No public-suffix list is used.
- Secret values are wrapped in a redacted-`Debug`, zeroize-on-drop type and must never appear in logs, errors, snapshots, or tool results.
- Deleting entries is UI-only; agents cannot delete.
- Any process running as the same OS user may still be able to read keychain items the user has approved; the keychain is the trust boundary.

Screenshots can contain sensitive data. Treat them as sensitive output and do not persist them by default.

## 6. Profiles and isolation

- Each browser profile has a distinct native WebView data directory where supported.
- Do not reuse one profile directory concurrently across app processes.
- Do not claim strong per-agent isolation in MVP.
- A future multi-agent mode must define profile ownership and cookie/session isolation explicitly.
- Clear browsing data must explain which native WebView stores are affected.

## 7. Logging and diagnostics

Runtime logging uses `tracing` with operational metadata only: timestamps, operation names, durations, error codes, platform/runtime versions, and non-sensitive correlation IDs.

Do not log prompts, completions, API keys, auth headers, cookies, passwords, typed text, or raw page text (verified by `tests/security/logs_and_masking.rs`).

Distribution log-management policy (target for packaged releases; file rotation/archival not yet wired in `crates/app`):
- daily JSONL rotation;
- gzip archival;
- seven-month retention policy, configurable for distribution;
- PII filtering before data reaches the log writer.

## 8. Security test cases

- unauthenticated MCP request is rejected;
- invalid Origin is rejected;
- a remote host cannot connect to the listener;
- page JavaScript cannot invoke native privileged commands;
- stale element IDs cannot target a replacement document;
- password values never appear in snapshots or logs;
- secrets do not appear in crash reports;
- malicious URL schemes are rejected by policy.
