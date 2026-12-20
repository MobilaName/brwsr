# Task Checklist: Credential Vault (v0.0.1)

See [credentials-plan.md](credentials-plan.md).

## Task 1: ADR + doc updates
**Description:** Record the decision to add a native credential vault; remove "Password manager" from non-goals.
**Acceptance criteria:**
- [ ] New ADR in `DECISIONS.md` (keychain, blind fill, explicit kinds, no approval)
- [ ] `MVP.md`, `SECURITY.md`, `DEPENDENCIES.md` updated (new deps: `keyring`, `secrecy`/`zeroize`, TOTP crypto)
**Verification:** [ ] Docs reviewed; license/platform check of each new crate noted
**Dependencies:** None | **Files:** `DECISIONS.md`, `MVP.md`, `SECURITY.md`, `DEPENDENCIES.md` | **Scope:** S

## Task 2: Credential domain types + host matching
**Description:** `EntryId`, `CredentialKind {Username, Password, Otp}`, `CredentialMeta`, error codes, and `host_matches(entry_domain, host)`.
**Acceptance criteria:**
- [ ] Matches exact host and subdomains; rejects look-alikes (`evilexample.com` vs `example.com`)
- [ ] Rejects non-https
- [ ] `Debug` of any secret-bearing type is redacted
**Verification:** [ ] `cargo test -p browser-domain`
**Dependencies:** 1 | **Files:** `crates/browser-domain/src/credential.rs`, `lib.rs`, `error.rs` | **Scope:** S

## Task 3: TOTP + password generator
**Description:** New `crates/credentials` with RFC 6238 TOTP (base32 secret, 30s, 6 digits, SHA-1 default) and a CSPRNG password generator.
**Acceptance criteria:**
- [ ] RFC 6238 test vectors pass
- [ ] Invalid base32 rejected with typed error
- [ ] Generator produces ≥20 chars with mixed classes
**Verification:** [ ] `cargo test -p credentials`
**Dependencies:** 1 | **Files:** `crates/credentials/{Cargo.toml,src/totp.rs,src/generate.rs,src/lib.rs}`, root `Cargo.toml` | **Scope:** S

## Task 4: SecretStore trait, keyring impl, in-memory mock
**Acceptance criteria:**
- [ ] set/get/delete per `<entry_id>:<kind>`; missing → typed `NotFound`; unavailable backend → `SecretStoreUnavailable`
- [ ] `MemoryStore` used by all non-keyring tests
**Verification:** [ ] unit tests; [ ] manual `#[ignore]` keyring round-trip on macOS
**Dependencies:** 3 | **Files:** `crates/credentials/src/store.rs`, `keyring_store.rs` | **Scope:** S

## Task 5: SQLite migration + metadata repository
**Acceptance criteria:**
- [ ] `credentials` table: `id, domain, label, username, has_password, has_totp, created_at, updated_at`; no secret columns
- [ ] CRUD + `list_by_domain`
**Verification:** [ ] `cargo test -p persistence` incl. migration on existing DB
**Dependencies:** 2 | **Files:** `crates/persistence/src/{migrations.rs,credentials.rs,lib.rs}` | **Scope:** S

### Checkpoint: Foundation
- [ ] fmt, clippy `-D warnings`, `cargo test --workspace` pass

## Task 6: CredentialService
**Description:** Orchestrates metadata + secrets: save (with generate), list, update, delete (removes keychain items), resolve(host|domain, kind, username?, entry_id?).
**Acceptance criteria:**
- [x] Delete leaves no keychain orphans; failed secret write rolls back metadata
- [x] Resolve returns ambiguity error when >1 match and no selector
- [x] `kind` missing on entry → `credential_kind_missing`
**Verification:** [x] `cargo test -p credentials` with `MemoryStore`
**Dependencies:** 4, 5 | **Files:** `crates/credentials/src/service.rs`, `tests/service.rs` | **Scope:** M

## Task 7: MCP management tools
**Acceptance criteria:**
- [x] `credential_list/save/update` registered with strict schemas (`deny_unknown_fields`); delete is UI-only per round-2 decision
- [x] No tool response contains password/TOTP secret
**Verification:** [x] `cargo test -p mcp-server`
**Dependencies:** 6 | **Files:** `crates/mcp-server/src/{handlers.rs,registry.rs,lib.rs}`, `tests/tool_handlers.rs` | **Scope:** M

## Task 8: `credential_fill`
**Description:** Resolve entry for tab host (or `domain` override), compute TOTP if `otp`, call `type_text` with the transient secret.
**Acceptance criteria:**
- [x] Fills username/password/otp via mock engine; result is `{ok, kind, entry_id}` only
- [x] Rejects http origin, stale element/revision, unknown entry
- [x] Secret dropped/zeroized after call
**Verification:** [x] `cargo test -p mcp-server -p credentials`
**Dependencies:** 6, 7 | **Files:** `handlers.rs`, `registry.rs`, `credentials/src/service.rs` | **Scope:** M

### Checkpoint: MCP
- [x] End-to-end mock flow green

## Task 9: Leakage security tests
**Acceptance criteria:**
- [x] Secret strings absent from captured logs, error messages, `Debug`, snapshots, tool outputs
**Verification:** [x] `cargo test` in `tests/security`
**Dependencies:** 8 | **Files:** `tests/security/credentials_leak.rs` | **Scope:** S

## Task 10: App UI for entries
**Acceptance criteria:**
- [x] Add/edit/delete entries; password field write-only (never displayed back); TOTP secret write-only
- [x] IPC action structs `deny_unknown_fields`
**Verification:** [x] shell tests
**Dependencies:** 6 | **Files:** `crates/app/src/shell/*`, `crates/app/assets/chrome.html` | **Scope:** M

## Task 11: Docs, skills, manual e2e
**Acceptance criteria:**
- [x] `MCP_SPEC.md` documents all tools/errors; skills manifest mentions credential flow
- [ ] Manual login + TOTP on a real site on macOS; Windows/Linux stated as unverified
**Dependencies:** 8, 9, 10 | **Files:** `MCP_SPEC.md`, `docs/PLATFORMS.md`, `crates/mcp-server/skills/brwsr/SKILL.md` | **Scope:** S

### Checkpoint: Complete
- [ ] All criteria met; ready for review
