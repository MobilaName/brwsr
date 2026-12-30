# Architecture Decision Records

## ADR-001: Native system WebView

**Status:** Accepted

**Decision:** Use the operating system's native WebView rather than bundling Chromium.

| OS | WebView | Engine |
|---|---|---|
| macOS | WKWebView | WebKit |
| Windows | WebView2 | Chromium/Blink |
| Linux | WebKitGTK | WebKit |

**Why**
- smaller application distribution;
- native OS integration;
- no bundled full browser engine;
- system-managed runtime updates on supported platforms.

**Trade-offs**
- rendering engines differ across platforms;
- WebView runtime versions vary;
- automation capabilities differ;
- Windows is not WebKit;
- Linux dependency and Wayland integration require careful packaging/testing.

## ADR-002: Rust application core

**Status:** Accepted

**Decision:** Implement browser state, MCP, security, persistence, and orchestration in Rust.

**Why**
- native integration;
- one application runtime;
- memory safety;
- no mandatory Node.js or Python runtime.

## ADR-003: Wry as WebView abstraction

**Status:** Accepted on macOS; Linux/Windows unverified (see `docs/PLATFORMS.md`, ADR-007, ADR-011)

**Decision:** Use Wry as the first abstraction candidate.

**Why**
- cross-platform native WebView API;
- JavaScript evaluation and initialization script support;
- cookies and navigation APIs exposed by the wrapper.

**Validation required**
- Linux Wayland behavior;
- multi-tab lifecycle;
- event-loop integration;
- bridge messaging;
- per-profile data stores;
- download and permission APIs;
- platform-specific capability gaps.

## ADR-004: Local HTTP MCP

**Status:** Accepted

**Decision:** Run MCP Streamable HTTP inside the desktop application, bound to loopback.

**Why**
- agents can connect without launching a separate stdio process;
- multiple local clients can connect;
- browser owns its lifecycle.

**Security requirements**
- bearer token;
- Origin validation;
- loopback-only binding;
- no wildcard CORS.

## ADR-005: One application process

**Status:** Accepted for MVP

**Decision:** Keep the desktop app, browser core, and MCP server in one process.

**Why**
- simpler installation and lifecycle;
- no separate daemon to manage;
- lower operational complexity.

**Trade-off:** UI-thread and async-runtime boundaries must be designed carefully.

## ADR-006: Accessibility-first snapshots

**Status:** Accepted

**Decision:** Return compact, structured snapshots with opaque element IDs and document revisions rather than full HTML by default.

**Why**
- lower token and bandwidth cost;
- clearer agent interaction;
- stale-element detection;
- safer handling of sensitive fields.

## ADR-007: Custom `tao` + `wry` desktop shell (over Tauri 2)

**Status:** Accepted

**Decision:** Build the desktop shell directly in Rust on `tao` (`0.38.0`) and `wry` (`0.58.2`) inside `crates/app` and `crates/browser-engine-wry`, rather than adopting Tauri 2.

**Why (based on T16 spike and T17 `browser-engine-wry` learnings)**
- **Event-loop and `WebView` ownership:** T17 established that `tao`'s `EventLoop` owns the main UI thread (`run_return`) and `WryBackend` (`!Send`/`!Sync`) owns the host `Window` and per-tab `wry::WebView` instances (ADR-011), driven from Tokio/MCP threads via `EventLoopProxy` and bounded channels (`WryEngine`). Adopting Tauri 2 would force either surrendering event-loop ownership to Tauri's runtime or duplicating window/loop management.
- **Multi-tab browser surface vs. web-app shell:** Tauri 2 is designed around a trusted web-app frontend (`WebviewWindow`) with Tauri IPC/capability ACLs. Brwsr hosts arbitrary untrusted web pages in per-tab `WebView`s (`set_visible` switching) alongside minimal browser chrome, which maps directly onto `tao` + `wry` without fighting Tauri's app-frontend model.
- **Direct native handle access:** T16/T17 showed `wry 0.58.2` lacks a cross-platform `screenshot()` API; macOS screenshot capture requires `WebViewExtMacOS::webview()` (`WKWebView::takeSnapshotWithConfiguration:completionHandler:` via `objc2-web-kit`), and headless/test runs use `EventLoopExtMacOS` (`ActivationPolicy`). Direct `tao` + `wry` gives unimpeded access to these platform extensions.
- **Smaller dependency and build surface:** keeps the workspace free of Tauri's macro, bundler, ACL, and plugin crates and avoids any frontend build pipeline for a small browser chrome.

**Trade-offs**
- **Packaging and OS chrome ownership:** `crates/app` must handle macOS `.app` bundling (T32), native menus, keyboard shortcuts, and chrome layout directly rather than relying on Tauri's bundler and scaffolding.
- **Cross-OS verification remains deferred:** macOS (`WKWebView`) is verified on host (T16/T17); Linux (`WebKitGTK`, X11/Wayland) and Windows (`WebView2`) are `#[cfg]`-gated and unverified on this host (T20, `docs/PLATFORMS.md`). Tauri 2 wraps `tao`/`wry` underneath and would not eliminate target-host verification.

## ADR-008: Official `rmcp` SDK over Axum for MCP Streamable HTTP

**Status:** Accepted

**Decision:** Use the official Rust MCP SDK `rmcp` (`3.16.0`, with `default-features = false` and features `server`, `transport-streamable-http-server`, `transport-streamable-http-server-session`) mounted on `axum` (`0.8.9`) via `StreamableHttpService` at `/mcp`, rather than building a custom JSON-RPC 2.0 server over Axum.

**Version pins**
- `rmcp = "3.16.0"` (Apache-2.0, MSRV 1.88)
- `axum = "0.8.9"`
- `tokio = "1.53.3"`
- `tokio-util = "0.7.20"`
- `serde = "1.0.230"`, `serde_json = "1.0.157"`

**Why**
- `rmcp` provides a maintained Streamable HTTP `tower::Service` (`StreamableHttpService`) with `LocalSessionManager`, MCP protocol version negotiation, and `ServerHandler` tool/capability dispatch;
- avoids maintaining custom JSON-RPC 2.0 framing, SSE/JSON response negotiation, and session lifecycle logic;
- validated on macOS (`rustc 1.99.1`) with an HTTP round-trip test (`initialize` -> `notifications/initialized` -> `tools/list`) over `127.0.0.1`.

**Trade-offs**
- adds `rmcp` and its transitive crates (`schemars`, `sse-stream`, `tower-http`, `hyper`);
- requires Rust >= 1.88 (satisfied by the workspace `stable` toolchain);
- `rmcp`'s default `StreamableHttpServerConfig` allows missing `Origin` headers and does not include bearer-token auth or rate limiting, so T22 must enforce mandatory bearer-token auth, strict `Origin` validation, and snapshot/screenshot rate limits in Axum/Tower middleware.

## ADR-009: SQLite access via `rusqlite`

**Status:** Accepted

**Decision:** Use `rusqlite` (with the `bundled` feature) for local SQLite persistence, with `PRAGMA user_version` for sequential schema migrations and synchronous repository calls isolated from the UI/event-loop thread.

**Why**
- the persistence layer stores only small, local application metadata (settings, profiles, MCP endpoint metadata) — never secrets, page content, or high-concurrency workloads;
- `rusqlite` has a smaller dependency and compile-time surface than `sqlx` and requires no async database pool or compile-time query macros;
- `bundled` ensures a consistent SQLite version across macOS, Windows, and Linux without requiring a system `libsqlite3-dev` package;
- `PRAGMA user_version` keeps forward-only migrations explicit, transactional, and idempotent without an external migration framework.

**Trade-offs**
- calls are synchronous and must not run directly on the UI/event-loop thread (run on startup/shutdown or offloaded to a blocking worker);
- SQL queries are checked by tests rather than at compile time.

## ADR-010: Local MCP bearer token storage (`0600` file in app-data for MVP)

**Status:** Accepted for MVP

**Decision:** Generate the MCP bearer token using the OS CSPRNG (`getrandom`, 256-bit hex-encoded) and store it in a dedicated file (`mcp-token`) inside the OS application-data directory with `0600` permissions on Unix (`TokenStore` in `mcp-server`), rather than integrating OS keychain/credential-vault APIs in MVP. Publish only the token file reference (`token_file`) in the connection manifest (`mcp-manifest.json`), never the token itself, and never store the token in SQLite.

**Why**
- avoids cross-platform keychain entitlement/prompt complexity (macOS Keychain signing prompts, Linux Secret Service/KWallet availability) while keeping the secret out of SQLite and out of the connection manifest;
- `0600` permissions restrict read/write access to the owning OS user, matching standard local daemon/CLI secret-file practice;
- keeps token rotation (`TokenStore::rotate` + `McpServerHandle::rotate_token`) deterministic, atomic, and fully host-testable without OS keychain daemons.

**Trade-offs**
- any process running under the same OS user can read the `0600` token file (OS keychain integration remains a post-MVP enhancement);
- Windows ACL hardening for the token file is deferred until Windows verification (T20/post-MVP).

## ADR-011: Tab representation in `browser-engine-wry` (one `WebView` per tab)

**Status:** Accepted

**Decision:** Represent each open tab in `browser-engine-wry` as its own `wry::WebView` instance owned exclusively by the UI/event-loop thread (`WryBackend`), attached to the host `tao::window::Window` and toggled via `set_visible(bool)` on tab focus changes. Caller and Tokio threads interact exclusively through `WryEngine`, a `Send + Clone` handle holding only an `EventLoopProxy` and bounded reply channels.

**Why**
- preserves per-tab DOM state, JavaScript context, scroll position, and native `WebView` session state across tab switches without reloading;
- isolates tab teardown: closing a tab drops its `WebView` on the event-loop thread without affecting sibling tabs;
- enforces thread affinity structurally: `WryEngine` contains no `WebView` or `Window` references, making off-thread `WebView` access unrepresentable.

**Trade-offs**
- higher per-tab memory footprint than reusing a single `WebView` across tabs;
- macOS `WKWebView` screenshot capture (`takeSnapshotWithConfiguration:completionHandler:`) and `set_visible` behavior are verified; Windows (`WebView2`) and Linux (`WebKitGTK`) remain unverified until tested on target hosts.

## ADR-012: In-process call audio transcription via `whisper-rs` (`ggml-large-v3-turbo-q5_0`) and OS-level audio capture

**Status:** Accepted on macOS (build + mock pipeline verified); Windows/Linux audio backends unverified

**Decision:** Isolate local call-audio capture and speech-to-text in a dedicated workspace crate (`crates/transcription`) using `whisper-rs` (`0.16.0`, with the `metal` feature enabled on macOS) pinned to the `ggml-large-v3-turbo-q5_0` model (`ggml-large-v3-turbo-q5_0.bin`), paired with OS-level audio capture (`ScreenCaptureKit` `SCStream` audio capture for system/call output + `cpal` `0.18.2` for microphone input on macOS; `#[cfg]`-gated `cpal` backends on Windows/Linux) behind `AudioCaptureBackend` and `TranscriberBackend` traits.

**Why**
- **In-process, zero Node/Python runtime:** `whisper-rs` embeds `whisper.cpp` directly in Rust (with Metal GPU acceleration on macOS), keeping the one-process MVP architecture intact.
- **Deterministic testing without hardware or a 574 MB model in CI:** `AudioCaptureBackend` and `TranscriberBackend` traits allow `transcription`, `mcp-server`, `app`, and `tests/security` to test the full start/capture/chunk/read/stop lifecycle and log-redaction invariants using `MockAudioCapture` and `MockTranscriber`.
- **Bounded memory and privacy by default:** OS audio callbacks push into a bounded non-blocking 16 kHz mono `f32` PCM ring buffer, a dedicated `TranscriptionWorker` thread runs RMS silence gating and `whisper-rs` inference off the UI and Tokio threads, and transcript segments are kept in a bounded in-memory ring buffer (`2000` segments max)—never persisted to SQLite and never logged.
- **Explicit model provisioning:** `ggml-large-v3-turbo-q5_0.bin` is resolved via `BRWSR_WHISPER_MODEL_PATH` or `<app_data_dir>/models/ggml-large-v3-turbo-q5_0.bin`, never committed to git and never silently downloaded on startup (`scripts/fetch-whisper-model.sh` downloads and verifies SHA-256 explicitly).

**Trade-offs**
- adds native C++/CMake build requirements for `whisper.cpp` (`whisper-rs`) and Apple `ScreenCaptureKit` / `CoreMedia` / `CoreAudio` framework bindings on macOS;
- live `ScreenCaptureKit` capture on macOS requires user-approved Screen & System Audio Recording TCC permission;
- Windows (`cpal` WASAPI loopback) and Linux (`cpal` input) audio backends are `#[cfg(target_os)]`-gated and unverified on this host (`docs/PLATFORMS.md`).

## ADR-013: Credential vault backed by the OS keychain (`crates/credentials`)

**Status:** Accepted (Part A primitives implemented on macOS; Windows/Linux keychain backends unverified)

**Decision:** Add a credential vault so agents can log in and register without ever seeing secrets. Passwords and TOTP seeds are stored in the OS keychain through `keyring` (service `brwsr`, account `<entry_id>:password` / `<entry_id>:totp`); SQLite (`credentials` table, schema v4) stores only non-secret metadata (domain, `allowed_domains`, label, username, `has_password`, `has_totp`). A new `crates/credentials` crate owns the `SecretStore` trait (`KeyringStore`, `MemoryStore`), RFC 6238 TOTP (`hmac` + `sha1`, SHA-1/30 s/6 digits), CSPRNG password generation, and domain/https matching. Agents fill fields via `credential_fill` with an explicit kind (`username | password | otp`); secrets are resolved in Rust and typed through the existing engine path. Entries match a tab when the tab is `https` and its host equals the entry domain or an `allowed_domains` alias, or is a subdomain (no public-suffix list). Agents may list/save/update/fill; delete is UI-only. This supersedes the former "Password manager" MVP non-goal.

**Why**
- the OS keychain provides encryption at rest and user-session unlock without a custom vault or master password;
- keeping secrets out of SQLite, logs, snapshots and tool results preserves the "agent never sees secrets" invariant;
- isolating `keyring` in its own crate keeps `browser-core` testable via `MemoryStore`.

**Trade-offs**
- any process running as the same OS user may read keychain items once approved; the keychain is the trust boundary;
- subdomain matching without a public-suffix list treats any subdomain of the entry domain as the same site;
- Linux requires a running Secret Service (GNOME Keyring/KWallet) and `libdbus`; headless Linux reports `Unavailable`;
- `hmac`/`sha1`/`zeroize`/`keyring` are new dependencies (see `DEPENDENCIES.md`).

## ADR-014: Replace `whisper-rs` with pure-Rust `tinyasr` and adopt GPL-3.0-or-later

**Status:** Accepted (supersedes the `whisper-rs` engine choice in ADR-012)

**Decision:** Replace `whisper-rs` (`whisper.cpp` + `ggml-large-v3-turbo-q5_0.bin`, 574 MB) with `tinyasr` (`0.1.0`, `GPL-3.0-or-later`), using the pinned INT4 model `en-es-it-pt.tzf` (~32 MiB compressed) paired with `silero_vad.onnx` (~1.9 MiB compressed), and add a root `LICENSE` (`GNU General Public License v3.0`) with `license = "GPL-3.0-or-later"` in `Cargo.toml`.

**Why**
- **Zero C++/CMake build toolchain:** `tinyasr` is pure Rust with hand-tuned SIMD kernels, eliminating `cmake`, `whisper.cpp`, and long C++ compilation times across all platforms.
- **~17× smaller model footprint:** `en-es-it-pt.tzf` + `silero_vad.onnx` (~34 MiB total compressed) replaces the 574 MB `ggml-large-v3-turbo-q5_0.bin` download and loads with ~46 MB RAM.
- **Built-in Silero VAD & end-of-turn segmentation:** `tinyasr::Transcription` performs VAD-gated sentence segmentation directly on 16 kHz mono `f32` PCM slices behind the existing `TranscriberBackend` trait (`TinyAsrTranscriber`).
- **License compliance:** `tinyasr` is licensed under `GPL-3.0-or-later`, so the repository adopts `GPL-3.0` (`LICENSE` and workspace `Cargo.toml`).

**Trade-offs**
- `tinyasr` requires two model files (`en-es-it-pt.tzf` and `silero_vad.onnx`, overridden via `BRWSR_TINYASR_MODEL_PATH` and `BRWSR_TINYASR_VAD_PATH`) downloaded as `.gz` archives and verified via SHA-256 before decompression (`flate2`);
- repository license is now copyleft (`GPL-3.0-or-later`).

## ADR-015: Stable element IDs across snapshots via WeakMap and preserved host registry entries

**Status:** Accepted

**Decision:** Preserve opaque `ElementId`s and bridge-local `bridge_id`s for the same live DOM node across snapshots while the node remains attached in the same document (without navigation), instead of re-minting IDs on every snapshot or matching by mutable UI properties (`role`/`name`/`value`):
- **Page bridge (`assets/bridge/bridge-v1.js`):** maintain a `WeakMap` (`state.nodeIds`) mapping live DOM `Element` object identity to its `bridge_id`. Repeated `registerElement(el, ...)` calls for the same attached DOM node return its existing `bridge_id` and refresh its LRU position in `state.registry`. Detached nodes (`el.isConnected === false`) or invalidated frames are deleted from both `state.registry` and `state.nodeIds`. Monotonic `state.nextId` ensures a newly created DOM node never reuses an old `bridge_id`.
- **Host registry (`crates/snapshot/src/registry.rs`, `crates/snapshot/src/builder.rs`):** `ElementRegistry::begin_snapshot` moves active entries to `preserved_candidates` (keyed by `bridge_id`) and `stale_set`; `SnapshotBuilder` claims matching `bridge_id`s via `take_preserved_id` + `reregister_preserved` so the same `ElementId` survives across snapshots (including when attributes/labels change or `document_revision` advances on DOM mutation). Elements absent from the subsequent snapshot (detached) remain in `stale_set` (`STALE_ELEMENT`), and `invalidate_tab` (navigation) clears `preserved_candidates` so no IDs survive across navigations.

**Why**
- **Resilient multi-step workflows:** agents can take a snapshot, interact with a control (e.g., date picker or form field), and continue using previously observed `ElementId`s for untouched attached controls without re-discovering them.
- **No false-positive ID reuse:** keying by live DOM node identity (`WeakMap`) rather than UI text/role guarantees that replacing a detached node with an identical-looking new node mints a fresh `bridge_id` and `ElementId`, while the detached node's `ElementId` fails with `STALE_ELEMENT`.

**Trade-offs**
- A node detached and absent from a full snapshot is marked `STALE_ELEMENT` on the host; a scoped or truncated snapshot that omits an attached node will also mark it stale until re-snapshotted in full.
- `WeakMap` retention is bounded by DOM node lifetime and `state.registry` LRU eviction (`DEFAULT_MAX_REGISTRY_SIZE`).

## ADR-016: DOM-mutation `document_revision` tracking and strict `expected_revision` semantics

**Status:** Accepted

**Decision:** Advance `document_revision` on significant DOM mutations (not only on full navigations), while keeping `expected_revision` as a strict equality check (`STALE_ELEMENT` on mismatch) and preserving attached `ElementId`s across non-navigation revision bumps:
- **Throttled bridge `MutationObserver` (`assets/bridge/bridge-v1-interactions.js`, `assets/bridge/bridge-v1-snapshot.js`):** Observe `childList` and interactive-state attributes (`hidden`, `disabled`, `aria-disabled`, `aria-hidden`) as significant mutations; `style`/`class`-only mutations emit `dom_mutated { significant: false }` without bumping revision. Coalesce and rate-limit `dom_mutated` IPC events with a `100 ms` leading/trailing throttle (`MUTATION_THROTTLE_MS = 100`, no polling). On significant mutation, set `state.domDirty = true` and advance `state.revision` on the next snapshot if not already synced by the host (`init({ revision, preserveRegistry: true })`).
- **Host separation of navigation vs DOM-mutation bumps (`browser-engine`, `browser-engine-wry`, `browser-core`, `snapshot`):** Add `TabState.navigation_epoch` (incremented only on navigation/document replacement). When `WryBackend` receives `BridgeEventKind::DomMutated { significant: true }`, it increments `tab.revision` without incrementing `tab.navigation_epoch`. `TabRegistry::sync_tab_from_engine` checks `navigation_epoch` first: navigation bumps call `invalidate_tab_state` (invalidating all `ElementId`s), whereas non-navigation revision bumps call `ElementRegistry::advance_revision` (updating `current_revision` while keeping active `ElementId`s eligible for `reregister_preserved` per ADR-015).
- **`expected_revision` remains a strict equality check:** Interactions and `root_element_id` snapshots with `expected_revision != current_revision` continue to fail with `STALE_ELEMENT` even after a DOM-mutation bump.

**Why**
- **Meaningful freshness guard:** Keeping `expected_revision` strict guarantees an agent cannot silently click or type against a page whose DOM mutated since its last snapshot; `STALE_ELEMENT` signals that a re-snapshot is needed.
- **Low-friction recovery:** Because attached `ElementId`s survive non-navigation revision bumps (ADR-015), re-snapshotting after a DOM mutation yields the updated `document_revision` while keeping untouched `ElementId`s stable.
- **Bounded host traffic:** Leading/trailing throttling prevents mutation storms on dynamic SPAs from flooding the WebView IPC channel or event loop.

**Trade-offs**
- High-frequency background DOM mutations (e.g., live tickers inserting nodes) between `page_snapshot` and `page_click` will cause `STALE_ELEMENT`, requiring the agent to re-snapshot; `style`/`class`-only animations are excluded to minimize false-positive churn.

## ADR-017: Portable PIN-protected credential vault (`vault.brwsr`)

**Status:** Accepted (supersedes OS-keychain primary storage in ADR-013; retains `KeyringStore` for UI-triggered legacy migration)

**Decision:** Replace the OS keychain + SQLite `credentials` table as the active credential vault with a self-contained, PIN/password-protected, transportable vault file (`<app_data_dir>/vault.brwsr`, `VaultFileV1` JSON envelope):
- **Key hierarchy & AEAD:** Enforce PIN complexity (6–128 chars, >= 3 of 4 character classes, no control chars, no trivial repeated/sequential runs), derive a 256-bit KEK via Argon2id (`m_cost = 65536` KiB, `t_cost = 3`, `p_cost = 1`, 16-byte CSPRNG salt), wrap a random 256-bit DEK with XChaCha20-Poly1305 (24-byte CSPRNG nonce), and encrypt `secrets_payload` with the DEK using XChaCha20-Poly1305 with AAD binding `magic`, `version`, and `metadata`.
- **Atomic `.bak` writes:** Write every update to `vault.brwsr.tmp` (`0600` on Unix) + `sync_all()`, copy any existing `vault.brwsr` to `vault.brwsr.bak` (`0600` on Unix), and atomically rename `.tmp` -> `vault.brwsr`.
- **Session unlock, zeroization & `VAULT_LOCKED`:** Unlock once per app session via a UI-only prompt (`ShellAction`s only; never exposed as MCP tools) and explicitly zeroize in-memory DEK/secrets on `lock()` and `AppRuntime::shutdown()`. While locked or uninitialized, `credential_list` and the Vault UI still read non-secret metadata from the envelope, whereas `credential_fill`, `credential_save`, `credential_update`, and `page_act_batch` (containing `credential_fill`) return `BrowserError::VaultLocked` (`VAULT_LOCKED`).
- **UI-only `change_pin` & legacy migration:** `change_pin(old_pin, new_pin)` re-wraps the existing DEK with a fresh salt and nonce without re-encrypting every entry. Existing `KeyringStore` + SQLite `credentials` entries can be migrated idempotently via `migrate_from_legacy` in the UI and remain intact until `clear_legacy` is explicitly triggered.

**Why**
- **Transportability & cross-platform consistency:** A single `vault.brwsr` file is portable across machines and avoids macOS Keychain signing prompts and Linux headless Secret Service (`libdbus`) failures.
- **Stronger session & memory boundaries:** Secrets are decrypted in memory only after explicit user unlock and are zeroized on lock or app exit.
- **Safe, non-destructive upgrade path:** Keeping `KeyringStore` for explicit UI-triggered migration lets existing users move credentials into `vault.brwsr` without risking data loss.

**Trade-offs**
- Users must create a PIN and unlock the vault once per session in the browser UI before agents can save, update, or fill credentials (`VAULT_LOCKED` otherwise).
- Argon2id (`64 MiB`, `t = 3`) adds ~50–150 ms latency on unlock and `change_pin`.
- Adds `argon2` (`0.5.3`) and `chacha20poly1305` (`0.10.1`) to `crates/credentials` (see `DEPENDENCIES.md`).
