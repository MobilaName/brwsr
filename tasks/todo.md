# Implementation Todo: Portable PIN-Protected Credential Vault (`vault.brwsr`)

## Phase 1: Foundation

- [x] **Task 1: Add `BrowserError::VaultLocked` (`VAULT_LOCKED`) to `browser-domain`**
  - **Description:** Add `VaultLocked` variant to `BrowserError` mapping to `"VAULT_LOCKED"`, and update the 1:1 spec code table test.
  - **Acceptance criteria:**
    - [x] `BrowserError::VaultLocked` exists with `#[error("vault is locked")]` and `error_code()` returning `"VAULT_LOCKED"`.
    - [x] `SPEC_CODES` in `crates/browser-domain/src/error.rs` includes `"VAULT_LOCKED"` (13 codes total) and all unit tests pass.
  - **Verification:** `cargo test -p browser-domain`
  - **Dependencies:** None
  - **Files likely touched:** `crates/browser-domain/src/error.rs`
  - **Estimated scope:** XS (1 file)

- [x] **Task 2: Implement PIN complexity & KEK/DEK AEAD crypto in `crates/credentials/src/vault_crypto.rs`**
  - **Description:** Add `argon2` and `chacha20poly1305` (and `base64` or hex encoding — check if `base64` is in `Cargo.lock` or use hex/serde_bytes) to `crates/credentials/Cargo.toml`. Implement `validate_pin` (6–128 chars, >= 3 of 4 classes, no control chars, no trivial repeats/sequences), `derive_kek` (Argon2id with `Zeroizing<[u8; 32]>`), `generate_dek`, `wrap_dek` / `unwrap_dek` (XChaCha20-Poly1305), and `encrypt_secrets` / `decrypt_secrets` (XChaCha20-Poly1305 with AAD).
  - **Acceptance criteria:**
    - [x] Weak PINs (`"123456"`, `"aaaaaa"`, `"abc12"`, `"password"`, `"12345678"`) are rejected with `InvalidArgument`; complex 6+ and 8+ PINs (`"A1!b2@"`, `"MyVault#2026"`) pass.
    - [x] KEK and DEK are wrapped in `Zeroizing<[u8; 32]>` and never logged.
    - [x] Wrong PIN or tampered AAD/ciphertext fails AEAD decryption cleanly.
  - **Verification:** `cargo test -p credentials vault_crypto`
  - **Dependencies:** Task 1
  - **Files likely touched:** `crates/credentials/Cargo.toml`, `crates/credentials/src/vault_crypto.rs`, `crates/credentials/src/lib.rs`, `Cargo.lock`
  - **Estimated scope:** S (2–3 files)

- [x] **Task 3: Implement `vault.brwsr` file format, atomic `.bak` writes, and `PortableVault` in `crates/credentials/src/vault_file.rs`**
  - **Description:** Implement `VaultFileV1` serialization, `PortableVault::open(path)`, `status()` (`Uninitialized` | `Locked` | `Unlocked`), `initialize(pin)`, `unlock(pin)`, `lock()` (explicitly zeroizing DEK & secrets), `change_pin(old_pin, new_pin)` (fresh salt + nonce), `list_metadata()` (works while locked), and `mutate` / `get_secret` (returns `VaultLocked` while locked). Implement atomic write: write `.tmp` (`0600` on Unix) + `sync_all()`, copy existing `vault.brwsr` -> `vault.brwsr.bak` (`0600`), rename `.tmp` -> `vault.brwsr`.
  - **Acceptance criteria:**
    - [x] `vault.brwsr` is created with `0600` permissions on Unix; subsequent writes create/update `vault.brwsr.bak`.
    - [x] `list_metadata()` succeeds while `Locked` and returns no secrets.
    - [x] `lock()` and `Drop` zeroize in-memory DEK and secrets.
    - [x] `change_pin` re-wraps the DEK with a fresh salt and nonce; old PIN no longer unlocks, new PIN unlocks and preserves all secrets.
  - **Verification:** `cargo test -p credentials vault_file`
  - **Dependencies:** Task 2
  - **Files likely touched:** `crates/credentials/src/vault_file.rs`, `crates/credentials/src/lib.rs`
  - **Estimated scope:** M (2 files)

### Checkpoint: Foundation
- [x] `cargo test -p browser-domain -p credentials` passes
- [x] `cargo clippy -p browser-domain -p credentials --all-targets -- -D warnings` passes

## Phase 2: `CredentialService` Integration, Legacy Migration & MCP Enforcement

- [x] **Task 4: Wire `PortableVault` into `CredentialService`**
  - **Description:** Refactor `CredentialService` to support both `Legacy` (`Db + SecretStore`, preserving existing `CredentialService::new` tests) and `Portable(Mutex<PortableVault>)` via `CredentialService::open_portable(path)`. Expose `vault_status()`, `initialize_vault()`, `unlock()`, `lock()`, `change_pin()`, and enforce `BrowserError::VaultLocked` on `save`, `update`, `delete`, `resolve`, `resolve_at` when locked/uninitialized while allowing `list` while locked.
  - **Acceptance criteria:**
    - [x] All existing `crates/credentials/tests/service.rs` tests continue to pass unchanged.
    - [x] Portable `CredentialService` allows `list` while locked/uninitialized and returns `BrowserError::VaultLocked` (`VAULT_LOCKED`) on `save`, `update`, `delete`, `resolve`.
    - [x] Full session lifecycle (`initialize` -> `save` -> `lock` -> `resolve` fails `VAULT_LOCKED` -> `unlock` -> `resolve` succeeds -> `change_pin` -> `lock` -> `unlock` with new PIN) is covered by integration tests.
  - **Verification:** `cargo test -p credentials`
  - **Dependencies:** Task 3
  - **Files likely touched:** `crates/credentials/src/service.rs`, `crates/credentials/src/lib.rs`, `crates/credentials/tests/vault.rs`
  - **Estimated scope:** M (3 files)

- [x] **Task 5: Implement UI-triggered legacy migration & explicit clear in `CredentialService`**
  - **Description:** Add `legacy_entry_count(db)`, `migrate_from_legacy(db, store) -> Result<MigrationReport, BrowserError>`, and `clear_legacy(db, store) -> Result<usize, BrowserError>` to `CredentialService`. Migration requires the portable vault to be unlocked, copies all legacy metadata + secrets (preserving `EntryId` and timestamps), skips already-migrated IDs idempotently, and leaves legacy `KeyringStore` + SQLite `credentials` entries intact until `clear_legacy` is explicitly called.
  - **Acceptance criteria:**
    - [x] `migrate_from_legacy` migrates entries with passwords and TOTP secrets into `vault.brwsr` and preserves legacy entries in `Db` and `SecretStore`.
    - [x] Re-running `migrate_from_legacy` is idempotent (`skipped_existing` increments, no duplicates).
    - [x] `clear_legacy` removes migrated entries from `Db` and `SecretStore`.
  - **Verification:** `cargo test -p credentials`
  - **Dependencies:** Task 4
  - **Files likely touched:** `crates/credentials/src/service.rs`, `crates/credentials/src/lib.rs`, `crates/credentials/tests/vault.rs`
  - **Estimated scope:** M (3 files)

- [x] **Task 6: Add MCP integration tests for `VAULT_LOCKED` and locked `credential_list`**
  - **Description:** Add tests in `crates/mcp-server/tests/tool_handlers.rs` verifying that when `CredentialService` is backed by a locked `PortableVault`, `credential_list` succeeds with non-secret domain/username metadata, while `credential_save`, `credential_update`, `credential_fill`, and `page_act_batch` (with `credential_fill`) return `"code": "VAULT_LOCKED"`. Also verify no unlock/lock/change_pin/migrate MCP tools exist.
  - **Acceptance criteria:**
    - [x] `credential_list` returns stored domains/usernames while locked.
    - [x] `credential_save`, `credential_update`, `credential_fill`, and `page_act_batch` return `VAULT_LOCKED` while locked.
    - [x] `tools/list` golden test still passes (no MCP vault-unlock tools added).
  - **Verification:** `cargo test -p mcp-server`
  - **Dependencies:** Task 4
  - **Files likely touched:** `crates/mcp-server/tests/tool_handlers.rs`
  - **Estimated scope:** S (1 file)

### Checkpoint: Core Vault & MCP
- [x] `cargo test -p credentials -p mcp-server` passes
- [x] `cargo clippy -p credentials -p mcp-server --all-targets -- -D warnings` passes

## Phase 3: Desktop App Lifecycle & Vault UI

- [x] **Task 7: Wire `PortableVault` (`vault.brwsr`) into `AppRuntime` boot & shutdown**
  - **Description:** Update `AppRuntime::boot_with_browser` in `crates/app/src/lifecycle.rs` to open `CredentialService::open_portable(config.app_data_dir.join("vault.brwsr"))`, pass legacy `Db` + `KeyringStore` context to the shell for UI migration, and call `self.credentials.lock()` in `AppRuntime::shutdown()` to zeroize secrets on exit.
  - **Acceptance criteria:**
    - [x] Desktop boot uses `<app_data_dir>/vault.brwsr` instead of `KeyringStore` as the active credential store.
    - [x] `AppRuntime::shutdown()` locks/zeroizes the vault.
    - [x] Headless tests (`boot_headless`) continue to work.
  - **Verification:** `cargo test -p app`
  - **Dependencies:** Task 5
  - **Files likely touched:** `crates/app/src/lifecycle.rs`, `crates/app/src/main.rs`
  - **Estimated scope:** S (2 files)

- [x] **Task 8: Add UI-only vault `ShellAction`s, `ShellState` fields, and `ShellController` tests**
  - **Description:** Extend `ShellAction` with `InitializeVault`, `UnlockVault`, `LockVault`, `ChangeVaultPin`, `MigrateLegacyCredentials`, and `ClearLegacyCredentials` (with `<redacted>` `Debug` formatting for all PIN fields). Extend `ShellState` with `vault_status`, `legacy_credential_count`, and `vault_message`. Implement handlers in `ShellController` and add unit tests in `crates/app/tests/shell_controller.rs`.
  - **Acceptance criteria:**
    - [x] `ShellAction::Debug` never prints any PIN value.
    - [x] `ShellController` refreshes `credentials` (domain/username list) even when vault is `Locked`.
    - [x] Controller tests cover initialize, lock, unlock, change PIN, and legacy migrate/clear flows.
  - **Verification:** `cargo test -p app`
  - **Dependencies:** Task 7
  - **Files likely touched:** `crates/app/src/shell/mod.rs`, `crates/app/src/shell/chrome.rs`, `crates/app/tests/shell_controller.rs`
  - **Estimated scope:** M (3 files)

- [x] **Task 9: Update `crates/app/assets/chrome.html` Vault UI**
  - **Description:** Update the Credentials drawer in `chrome.html` to show vault status (`Uninitialized` / `Locked` / `Unlocked`), a Create PIN form when uninitialized, an Unlock PIN form + read-only domain/username list when locked, a Lock button + Change PIN form when unlocked, and a Legacy OS Keychain Migration section (Migrate button + explicit Clear Legacy Entries button with confirmation) when `legacy_credential_count > 0`.
  - **Acceptance criteria:**
    - [x] Uninitialized state shows PIN creation with complexity hint.
    - [x] Locked state shows unlock prompt AND still renders domain/username list (read-only).
    - [x] Unlocked state shows Lock button, Change PIN form, CRUD form, and legacy migration/clear controls when legacy entries exist.
  - **Verification:** `cargo check -p app` and manual/smoke verification of `chrome.html` rendering
  - **Dependencies:** Task 8
  - **Files likely touched:** `crates/app/assets/chrome.html`
  - **Estimated scope:** M (1 file)

### Checkpoint: End-to-End Desktop & UI
- [ ] `cargo test --workspace` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes

## Phase 4: Documentation & Final Verification

- [x] **Task 10: Update `MCP_SPEC.md`, `SECURITY.md`, `DEPENDENCIES.md`, `DECISIONS.md`, and `SKILL.md`**
  - **Description:** Document `VAULT_LOCKED` in `MCP_SPEC.md` §4 & §6, update `SECURITY.md` §5 for `vault.brwsr` (Argon2id + XChaCha20-Poly1305 + KEK/DEK + zeroize + `.bak`), add `argon2` and `chacha20poly1305` to `DEPENDENCIES.md`, add a new ADR in `DECISIONS.md` superseding/amending ADR-013, and update `crates/mcp-server/skills/brwsr/SKILL.md` to mention `VAULT_LOCKED` and UI-only unlock.
  - **Acceptance criteria:**
    - [x] All 5 documentation files accurately reflect the implemented behavior, error codes, crypto primitives, and dependencies.
    - [ ] Full workspace checks pass: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo check --workspace`.
  - **Verification:** Run all 4 workspace cargo checks.
  - **Dependencies:** Task 9
  - **Files likely touched:** `MCP_SPEC.md`, `SECURITY.md`, `DEPENDENCIES.md`, `DECISIONS.md`, `crates/mcp-server/skills/brwsr/SKILL.md`
  - **Estimated scope:** S (5 doc files)

### Checkpoint: Complete
- [ ] All acceptance criteria met
- [ ] Workspace fmt, clippy, test, and check all pass
