# Implementation Plan: Fix Windows `about:blank` Black Screen (`bring_webview_to_front`)

## Overview
On Windows (`WebView2`), opening `about:blank` (including on initial app launch) shows a black screen instead of Brwsr's `#start-page` overlay in `chrome.html`. The root cause is that `ChromeHost::new` creates the chrome `WebView` before `WryBackend::create_tab` creates tab `WebView`s, and `wry`'s `create_container_hwnd` places each new child `HWND` at `HWND_TOP`. When `ChromeHost::update_bounds` expands `chrome.webview` to full-window bounds for `about:blank` (or `credentials_open`), `wry::WebView::set_bounds` preserves Z-order (`SWP_NOZORDER`) and `browser_engine_wry::bring_webview_to_front` is currently a no-op stub on Windows (`crates/browser-engine-wry/src/windows.rs`). As a result, the tab `WebView` remains in front of `chrome.webview`, occluding `#start-page`. Implementing `bring_webview_to_front` on Windows using Win32 `SetWindowPos(..., HWND_TOP, ...)` restores proper Z-order so `chrome.webview` renders in front of tab `WebView`s when expanded.

## Architecture Decisions
1. **Reuse `windows = "0.62"` already in `Cargo.lock`:**
   - `wry 0.58.2` already depends on `windows 0.62.2` and exposes `wry::WebViewExtWindows::hwnd(&self) -> windows::Win32::Foundation::HWND`.
   - Add `windows = { version = "0.62", features = ["Win32_Foundation", "Win32_UI_WindowsAndMessaging"] }` under `[target.'cfg(target_os = "windows")'.dependencies]` in `crates/browser-engine-wry/Cargo.toml` so no new dependency versions or `Cargo.lock` churn are introduced.
2. **Synchronous `SetWindowPos` on the event-loop thread:**
   - `bring_webview_to_front` is documented as event-loop-thread-only. Calling `SetWindowPos(webview.hwnd(), Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)` synchronously updates sibling child `HWND` Z-order without stealing focus or racing with `set_bounds`.
3. **Keep `ChromeHost` & `WryBackend` orchestration unchanged:**
   - `ChromeHost::update_bounds` already calls `bring_webview_to_front(&self.webview)` whenever `is_expanded()` is true, and `drive_shell_loop` already emits `ShellState` on `TabCreated`, `TabFocused`, `TabClosed`, and `PageLoad`, so no changes to `crates/app` are needed.
4. **Cross-platform verification honesty:**
   - Add a `#[cfg(target_os = "windows")]` test in `crates/browser-engine-wry/tests/bring_to_front.rs` mirroring `macos_test` (using `GetParent` + `GetTopWindow`). Because the development host is macOS, note explicitly in `docs/PLATFORMS.md` and the final report that Windows compilation and runtime behavior remain unverified until run on a Windows host (or Windows CI).

## Task List

### Phase 1: Windows `bring_webview_to_front` Implementation
- [x] Task 1: Add `windows` target dependency and implement `bring_webview_to_front` in `crates/browser-engine-wry`

### Checkpoint: Implementation
- [x] `cargo fmt --all -- --check`, `cargo clippy -p browser-engine-wry --all-targets -- -D warnings`, and `cargo test -p browser-engine-wry` pass on macOS

### Phase 2: Regression Test & Documentation
- [x] Task 2: Add Windows `bring_to_front` regression test and update `docs/PLATFORMS.md`

### Checkpoint: Complete
- [x] All formatting, clippy, and workspace tests pass on macOS; Windows limitations clearly documented

## Risks and Mitigations
| Risk | Impact | Mitigation |
|---|---|---|
| macOS host cannot compile or execute `#[cfg(target_os = "windows")]` code | Medium | Match `wry 0.58.2`'s exact `windows = "0.62"` API (`WebViewExtWindows::hwnd`, `HWND_TOP`, `SetWindowPos`, `GetParent`, `GetTopWindow`); report Windows as unverified on macOS host per `AGENTS.md`. |
| `SetWindowPos` stealing focus from address bar or active control | Low | Pass `SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE` so only Z-order changes. |
| New tab created while `chrome.webview` is expanded | Low | `drive_shell_loop` emits `ShellState` on `TabCreated`, triggering `ChromeHost::on_shell_message` -> `update_bounds()` -> `bring_webview_to_front(&self.webview)`. |

## Open Questions
- None.
