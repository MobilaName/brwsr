# Implementation Plan: Credential Vault (passwords + TOTP) — v0.0.1

## Overview

Add a native credential vault so an AI agent can log in and register on sites through MCP **without ever seeing secrets**. Entries are keyed by domain and hold a username (an email goes here if the site uses email as the login), a password and an optional TOTP secret. The agent calls `credential_fill` with an element ID and an explicit `kind` (`username | password | otp`); the core resolves the secret and types it through the existing engine path. Secrets live in the OS keychain; SQLite holds only non-secret metadata. Users manage entries in the app UI; agents can also create entries over MCP. This is one feature at version 0.0.1 (no MVP/non-MVP split).

## Decisions (from discussion)

| # | Decision |
|---|----------|
| Storage | OS keychain via `keyring` (macOS Keychain / Windows Credential Manager / Linux Secret Service). No custom vault, no master password. |
| Approval | Always allowed once an entry exists. No per-fill confirmation. |
| Management | Both: app UI and MCP tools. |
| Entry model | Several entries per domain (e.g. work/personal), selected by optional `username` or `entry_id`. |
| Field kinds | Explicit: `username`, `password`, `otp`. Email-as-login is stored as `username`. |
| Password generation | `credential_save(..., generate_password: true)`; generated in Rust, never returned. |
| 2FA | TOTP only (RFC 6238). Email OTP is done by the agent reading mail in a tab. |

## Resolved decisions (round 2)

- **`allowed_domains`:** each entry has `domain` + optional `allowed_domains` aliases. Without override, an entry matches a tab if the host matches `domain` or any alias. With a `domain` override, the entry is looked up by that domain and the tab host must be listed in `allowed_domains` (else `PERMISSION_DENIED`). Only the UI/`credential_save` can set `allowed_domains`; `credential_update` cannot change `domain`/`allowed_domains`.
- **Agent permissions:** agents may list/save/update/fill. **Delete is UI-only** (no MCP tool).
- **Usernames** are shown to agents in `credential_list`.
- **Errors:** reuse the 12 stable `BrowserError` codes (not-found/ambiguous/missing kind → `INVALID_ARGUMENT`; domain/https violations → `PERMISSION_DENIED`; keychain failure → `ENGINE_ERROR`). No new error codes.
- **Process:** TDD per task, then code-review and refactoring skill passes by separate subagents, then pull-request skill.

## Architecture

```
mcp-server (credential_* tools)
   └─ browser-core::CredentialService  ── resolves entry for (tab host | domain override)
         ├─ persistence::credentials   (SQLite metadata: id, domain, label, username, has_password, has_totp)
         ├─ credentials::SecretStore   (trait; keyring impl + in-memory mock)
         ├─ credentials::totp / generate_password
         └─ engine.type_text(...)      (existing path; secret passed as transient value)
```

- **New crate `crates/credentials`:** `SecretStore` trait, `KeyringStore`, `MemoryStore` (tests), TOTP, password generator. Keeps `keyring` out of `browser-core`. Dependency check needed (license + platforms) per AGENTS.md; TOTP via `hmac` + `sha1` (~30 lines) unless `totp-rs` is already justified.
- **Keychain layout:** service `brwsr`, account `<entry_id>:password` and `<entry_id>:totp`. SQLite never stores secrets.
- **Domain match:** host equals `entry.domain` or is a subdomain of it. No public-suffix dependency. https only (reject http and non-web schemes).
- **Domain override (`domain` arg):** selects entries stored under that domain instead of the tab's host (for SSO-style sites sharing creds). The tab must still be on https.
- **Secret handling:** values wrapped in `secrecy::SecretString`/zeroize, redacted `Debug`, never in logs, errors, snapshots, or tool results. `credential_fill` returns only `{ok, kind, entry_id}`.
- **Bridge:** reuse `type_text` / `TypeRequest`; bound to tab + document revision, stale element IDs rejected as today.

## MCP tools (schemas go into MCP_SPEC.md)

- `credential_list { domain? }` → `[{entry_id, domain, label, username, has_password, has_totp}]` (no secrets).
- `credential_save { domain, username?, password?, generate_password?, totp_secret?, label? }` → `{entry_id}`; errors if both `password` and `generate_password` are set.
- `credential_update { entry_id, ... }` and `credential_delete { entry_id }`.
- `credential_fill { tab_id, element_id, revision, kind, domain?, username?, entry_id? }` → `{ok}`. Errors: `credential_not_found`, `credential_ambiguous` (lists usernames only), `credential_kind_missing`, `domain_mismatch`, `insecure_origin`.

## Task List

### Phase 1: Foundation
- [ ] Task 1: ADR + doc updates (drop "no password manager" non-goal)
- [ ] Task 2: Credential domain types + host matching (`browser-domain`)
- [ ] Task 3: TOTP + password generator (`credentials`)
- [ ] Task 4: `SecretStore` trait, keyring impl, in-memory mock
- [ ] Task 5: SQLite migration + metadata repository

### Checkpoint: Foundation
- [ ] `cargo test --workspace`, clippy, fmt pass; TOTP matches RFC 6238 vectors; keyring round-trip verified on macOS

### Phase 2: Core + MCP
- [ ] Task 6: `CredentialService` (save/list/update/delete/resolve) in `browser-core`
- [ ] Task 7: MCP `credential_list/save/update/delete`
- [ ] Task 8: MCP `credential_fill` end-to-end through engine

### Checkpoint: MCP
- [ ] Mock-engine tests: fill username/password/otp; ambiguity, mismatch, stale-element errors

### Phase 3: Hardening + UI
- [ ] Task 9: Leakage security tests (logs, errors, snapshots, Debug)
- [ ] Task 10: App UI to add/edit/delete entries
- [ ] Task 11: Docs, skills manifest, manual macOS e2e

### Checkpoint: Complete
- [ ] All acceptance criteria met; platform limits (Windows/Linux keyring unverified) stated

## Risks and Mitigations

| Risk | Impact | Mitigation |
|------|--------|------------|
| Prompt-injected page tricks agent into using `domain` override to fill another site's creds | High | Override still fills only into the current tab's element; secret never returned; documented in SECURITY.md. Open question below on an allow-list. |
| Page JS reads filled value / captures keystrokes | Med | Inherent to autofill; fill only on https; documented. |
| Linux Secret Service missing | Med | Clear typed error `secret_store_unavailable`; no silent plaintext fallback. |
| Secret leaks via logs/Debug/tracing | High | Secret newtype with redacted Debug; dedicated leakage tests (Task 9). |
| macOS keychain prompts in unsigned dev builds | Low | Document; test with `MemoryStore` in CI. |

## Open Questions

1. Domain override: keep fully open (as discussed) or add an optional per-entry `allowed_domains` alias list later?
2. Should agents be allowed to `credential_delete` / `credential_update`, or only list/save/fill (delete/update UI-only)?
3. Should `credential_list` expose `username` to the agent? Needed for picking among several entries, but it is PII.
