# Todo: Fix Windows `about:blank` Black Screen (`bring_webview_to_front`)

## Task 1: Add `windows` target dependency and implement `bring_webview_to_front` in `crates/browser-engine-wry`

**Description:** Enable the `windows` crate (`0.62`) for `cfg(target_os = "windows")` in `crates/browser-engine-wry/Cargo.toml` and implement `bring_webview_to_front` in `crates/browser-engine-wry/src/windows.rs` using `WebViewExtWindows::hwnd` and `SetWindowPos(..., Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)`. Update the doc comment on `browser_engine_wry::bring_webview_to_front` in `crates/browser-engine-wry/src/lib.rs`.

**Acceptance criteria:**
- [x] `crates/browser-engine-wry/Cargo.toml` adds `[target.'cfg(target_os = "windows")'.dependencies]` with `windows = { version = "0.62", features = ["Win32_Foundation", "Win32_UI_WindowsAndMessaging"] }`.
- [x] `crates/browser-engine-wry/src/windows.rs` implements `bring_webview_to_front` using `SetWindowPos` with `HWND_TOP` and `SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE` (no `unwrap()`/`expect()`).
- [x] `crates/browser-engine-wry/src/lib.rs` doc comment on `bring_webview_to_front` accurately describes both macOS (`NSView`) and Windows (`HWND_TOP`).

**Verification:**
- [x] `cargo fmt --all -- --check`
- [x] `cargo clippy -p browser-engine-wry --all-targets -- -D warnings`
- [x] `cargo test -p browser-engine-wry`

**Dependencies:** None

**Files likely touched:**
- `crates/browser-engine-wry/Cargo.toml`
- `crates/browser-engine-wry/src/windows.rs`
- `crates/browser-engine-wry/src/lib.rs`

**Estimated scope:** Small (3 files)

---

## Checkpoint: Implementation
- [x] `cargo fmt --all -- --check` passes
- [x] `cargo clippy -p browser-engine-wry --all-targets -- -D warnings` passes
- [x] `cargo test -p browser-engine-wry` passes on macOS

---

## Task 2: Add Windows `bring_to_front` regression test and update `docs/PLATFORMS.md`

**Description:** Add a `#[cfg(target_os = "windows")]` test module to `crates/browser-engine-wry/tests/bring_to_front.rs` that creates a chrome child `WebView` and a tab `WebView`, calls `bring_webview_to_front`, and asserts via Win32 `GetParent` + `GetTopWindow` that the chrome `HWND` is the topmost child window. Update `docs/PLATFORMS.md` to note the Windows `bring_webview_to_front` implementation (still unverified on a Windows host).

**Acceptance criteria:**
- [x] `crates/browser-engine-wry/tests/bring_to_front.rs` has `#[cfg(target_os = "windows")] mod windows_test` verifying `GetTopWindow(parent) == Ok(chrome_hwnd)` (or matching `windows 0.62` return type).
- [x] `docs/PLATFORMS.md` reflects the Windows `bring_webview_to_front` (`SetWindowPos` / `HWND_TOP`) note under Platform Gating Notes.
- [x] All macOS workspace checks pass (`cargo fmt`, `cargo clippy`, `cargo test -p browser-engine-wry`, `cargo test -p app --test shell_controller`).

**Verification:**
- [x] `cargo fmt --all -- --check`
- [x] `cargo clippy --workspace --all-targets -- -D warnings`
- [x] `cargo test -p browser-engine-wry`
- [x] `cargo test -p app --test shell_controller`

**Dependencies:** Task 1

**Files likely touched:**
- `crates/browser-engine-wry/tests/bring_to_front.rs`
- `docs/PLATFORMS.md`

**Estimated scope:** Small (2 files)

---

## Checkpoint: Complete
- [x] All acceptance criteria met
- [x] Ready for review and publish
