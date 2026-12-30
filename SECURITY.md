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

### Credential vault (`vault.brwsr`, ADR-013 / ADR-017)

- **Portable encrypted vault (`<app_data_dir>/vault.brwsr`):** Passwords and TOTP seeds are stored in a self-contained, transportable JSON envelope (`VaultFileV1`) encrypted with XChaCha20-Poly1305.
- **PIN complexity & key hierarchy:** User PINs must be 6–128 characters, contain no control characters, include at least 3 of 4 character classes (uppercase, lowercase, digit, symbol), and avoid trivial repeated or sequential runs. Argon2id (`m_cost = 65536` KiB / 64 MiB, `t_cost = 3`, `p_cost = 1`, 16-byte CSPRNG salt) derives a 256-bit KEK that wraps a random 256-bit DEK via XChaCha20-Poly1305 (24-byte CSPRNG nonce). `secrets_payload` is encrypted with the DEK using XChaCha20-Poly1305 with AAD binding `magic`, `version`, and `metadata` to detect metadata tampering on unlock.
- **Atomic writes & `.bak` backup:** Every write creates `vault.brwsr.tmp` (`0600` on Unix) + `sync_all()`, copies any existing `vault.brwsr` to `vault.brwsr.bak` (`0600` on Unix), and atomically renames `.tmp` to `vault.brwsr`.
- **Session unlock & zeroization:** The vault is unlocked once per app session via a UI-only prompt (never exposed as an MCP tool). `lock()` and `AppRuntime::shutdown()` explicitly zeroize the in-memory DEK and decrypted secrets (`Zeroizing` / `SecretValue` with redacted `Debug`).
- **Locked behavior:** Non-secret metadata (`domain`, `allowed_domains`, `label`, `username`, `has_password`, `has_totp`) remains readable by `credential_list` and the Vault UI while locked; `credential_fill`, `credential_save`, `credential_update`, and `page_act_batch` (containing `credential_fill`) return `VAULT_LOCKED`.
- **Agent & origin invariants:** Agents never receive secret values (`credential_fill` resolves secrets in Rust and types through the engine path; generated passwords are never returned). Fill requires an `https` tab whose host equals the entry domain (or a registered `allowed_domains` alias) or is a subdomain of it (no public-suffix list). Secret values and PINs must never appear in logs, errors, `Debug` output, snapshots, or tool results.
- **UI-only lifecycle & legacy migration:** Vault initialization, unlock, lock, PIN change (`change_pin`), entry deletion, and legacy OS keychain migration/cleanup (`KeyringStore` + SQLite `credentials`) are UI-only. Legacy OS keychain entries remain intact until explicitly cleared by the user.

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
