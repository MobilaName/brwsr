# Implementation Plan: Portable PIN-Protected Credential Vault (`vault.brwsr`)

## Overview

Replace/supplement the OS keychain credential vault (`KeyringStore` + SQLite `credentials`) with an internal, PIN/password-protected, transportable vault file (`<app_data_dir>/vault.brwsr`). The vault is unlocked once per app session via a UI-only prompt (never via MCP), supports optional manual locking and automatic zeroization on lock/exit, exposes non-secret domain/username metadata to `credential_list` and the Vault UI even while locked, enforces PIN complexity with Argon2id KDF + KEK→DEK key hierarchy + XChaCha20-Poly1305 AEAD and atomic writes with `.bak` backups, supports UI-only `change_pin(old_pin, new_pin)`, and provides an explicit UI-triggered migration flow from legacy `KeyringStore` + SQLite `credentials` that keeps legacy entries intact until explicitly cleared.

## Architecture Decisions

1. **New `BrowserError::VaultLocked` (`VAULT_LOCKED`) in `browser-domain`:**
   - `credential_fill`, `credential_save`, `credential_update`, and `page_act_batch` (when containing `credential_fill`) return a structured `VAULT_LOCKED` error while the vault is locked or uninitialized.
   - `credential_list` and the Vault UI continue to work while locked because non-secret metadata is stored in the unencrypted metadata section of `vault.brwsr`.
2. **Self-Contained, Transportable `vault.brwsr` Format (JSON Envelope v1):**
   - Contains `magic`, `version`, `kdf` (Argon2id `m_cost=65536`, `t_cost=3`, `p_cost=1`, 16-byte CSPRNG `salt`), `dek_wrap` (XChaCha20-Poly1305 with 24-byte CSPRNG nonce wrapping the 32-byte random DEK), `metadata` (array of `Credential` metadata records — zero secrets), and `secrets_payload` (XChaCha20-Poly1305 encrypted map of `EntryId -> { password?, totp? }` with AAD binding `magic`, `version`, and `metadata` to detect metadata tampering on unlock/write).
   - Every write uses a fresh 24-byte nonce, writes to `vault.brwsr.tmp` (`0600` on Unix) + `sync_all()`, copies any existing `vault.brwsr` to `vault.brwsr.bak` (`0600` on Unix), and atomically renames `vault.brwsr.tmp` -> `vault.brwsr`.
3. **KEK → DEK Hierarchy & `change_pin`:**
   - KEK is derived from the user's PIN via Argon2id and wrapped in `Zeroizing<[u8; 32]>`.
   - DEK is a 32-byte CSPRNG key wrapped in `Zeroizing<[u8; 32]>`.
   - `change_pin(old_pin, new_pin)` verifies `old_pin` by unwrapping the DEK, validates `new_pin` complexity, generates a fresh 16-byte salt and 24-byte nonce, derives a new KEK, re-wraps the existing DEK, and atomically writes `vault.brwsr` (updating `.bak`), zeroizing both KEKs immediately.
4. **PIN Complexity Rules:**
   - Length `6..=128` characters (UI recommends 8+ chars, enforces minimum 6), no control characters, at least 3 of 4 character classes (uppercase, lowercase, digit, symbol), and rejection of trivial repeated/sequential patterns (e.g. `aaaaaa`, `123456`, `abcdef`).
5. **Dual-Backend `CredentialService` (`Legacy` for existing unit tests, `Portable` for production):**
   - `CredentialService::new(db, store)` preserves existing `MemoryStore`-backed unit tests in `credentials`, `mcp-server`, and `app`.
   - `CredentialService::open_portable(vault_path)` powers the desktop app (`<app_data_dir>/vault.brwsr`).
   - `KeyringStore` is retained in `crates/credentials` for the explicit UI-triggered legacy migration (`migrate_from_legacy`) and explicit cleanup (`clear_legacy`).
6. **UI-Only Vault Controls:**
   - `InitializeVault`, `UnlockVault`, `LockVault`, `ChangeVaultPin`, `MigrateLegacyCredentials`, and `ClearLegacyCredentials` are `ShellAction`s only — never exposed as MCP tools.
   - `ShellAction::Debug` redacts all PIN fields as `<redacted>`.
   - `AppRuntime::shutdown` explicitly calls `credentials.lock()` to zeroize in-memory keys and secrets on exit.

## Task List

### Phase 1: Foundation (`browser-domain` & `credentials` Crypto/File)
- [ ] Task 1: Add `BrowserError::VaultLocked` (`VAULT_LOCKED`) to `browser-domain`
- [ ] Task 2: Add `argon2` + `chacha20poly1305` and implement PIN complexity + Argon2id KEK/DEK + XChaCha20-Poly1305 AEAD in `crates/credentials/src/vault_crypto.rs`
- [ ] Task 3: Implement `vault.brwsr` format, atomic writes with `.bak`, and `PortableVault` state machine in `crates/credentials/src/vault_file.rs`

### Checkpoint: Foundation
- [ ] `cargo test -p browser-domain -p credentials` passes
- [ ] `cargo clippy -p browser-domain -p credentials --all-targets -- -D warnings` passes

### Phase 2: `CredentialService` Integration, Legacy Migration & MCP Enforcement
- [ ] Task 4: Wire `PortableVault` into `CredentialService` (session unlock/lock, `list` while locked, `VAULT_LOCKED` on secret ops, `change_pin`)
- [ ] Task 5: Implement `migrate_from_legacy`, `clear_legacy`, and `legacy_entry_count` on `CredentialService`
- [ ] Task 6: Add MCP integration tests for `VAULT_LOCKED` and locked `credential_list` in `crates/mcp-server/tests/tool_handlers.rs`

### Checkpoint: Core Vault & MCP
- [ ] `cargo test -p credentials -p mcp-server` passes
- [ ] `cargo clippy -p credentials -p mcp-server --all-targets -- -D warnings` passes

### Phase 3: Desktop App Lifecycle & Vault UI
- [ ] Task 7: Wire `PortableVault` (`vault.brwsr`) into `AppRuntime` boot & shutdown zeroization
- [ ] Task 8: Add UI-only vault `ShellAction`s, `ShellState` fields, and `ShellController` tests
- [x] Task 9: Update `crates/app/assets/chrome.html` Vault UI (create PIN, unlock, lock, locked domain list, change PIN, legacy migration & clear)

### Checkpoint: End-to-End Desktop & UI
- [ ] `cargo test --workspace` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes

### Phase 4: Documentation & Final Verification
- [ ] Task 10: Update `MCP_SPEC.md`, `SECURITY.md`, `DEPENDENCIES.md`, `DECISIONS.md` (ADR), and `crates/mcp-server/skills/brwsr/SKILL.md`

### Checkpoint: Complete
- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] `cargo test --workspace` passes
- [ ] `cargo check --workspace` passes

## Risks and Mitigations

| Risk | Impact | Mitigation |
|------|--------|------------|
| Argon2id parameters too slow in debug/CI builds | Med | Use `m_cost=65536` (64 MiB), `t_cost=3`, `p_cost=1` (OWASP-recommended, ~50–150 ms); allow test-only fast KDF params in unit tests if needed while keeping production params fixed in `VaultKdfParams::default()`. |
| Crash during `vault.brwsr` write corrupts vault | High | Write to `vault.brwsr.tmp` with `0600` + `sync_all()`, copy existing `vault.brwsr` to `vault.brwsr.bak` (`0600`), then atomically `rename` `.tmp` -> `vault.brwsr`. |
| Legacy OS keychain locked or missing secret during migration | Med | Report `StoreError::Unavailable` cleanly without deleting legacy entries; track `missing_secrets` and `skipped_existing` in `MigrationReport` so migration is idempotent and non-destructive. |
| PIN or secret leaked in logs or `Debug` output | High | Wrap all PINs, KEKs, DEKs, and secrets in `SecretValue` / `Zeroizing`; implement custom `Debug` on `ShellAction` and `PortableVault` redacting sensitive fields. |
| Metadata tampered with while vault is locked | Med | Bind `magic`, `version`, and `metadata` as AAD in `secrets_payload` AEAD encryption so tampering is detected upon `unlock()`. |
