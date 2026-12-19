# Desktop Shell Scripted Manual Flow (macOS)

Verified path: custom `tao` + `wry` desktop shell (`crates/app` + `crates/browser-engine-wry`, ADR-007).

## Launch

```bash
cargo run -p app
```

## Scripted Verification Steps

1. **Window & Chrome**:
   - Confirm the `Agent Browser` window opens with a top chrome bar (76px: tab bar + toolbar) and an initial tab (`about:blank`).
   - Confirm the MCP status pill on the right reads `MCP: Stopped` (in T27 standalone shell mode; MCP auto-start is wired in T28).
2. **Address Bar & Loading Indicator**:
   - Click the address bar, type `example.com`, and press `Return`.
   - Confirm `Loading` pill appears while navigating and clears once loaded; address bar updates to `https://example.com`.
3. **Back / Forward / Reload**:
   - Navigate to a second URL (e.g., `https://www.iana.org/domains/reserved`).
   - Click **Back** (`←`) — confirm return to `https://example.com` and **Forward** (`→`) becomes enabled.
   - Click **Forward** (`→`) — confirm return to the second URL.
   - Click **Reload** (`↻`) — confirm page reloads and `Loading` pill cycles cleanly.
4. **Tab Bar**:
   - Click `+` to open a second tab; confirm it becomes active and `about:blank` loads.
   - Click the first tab to switch back; confirm content `WebView` switches cleanly.
   - Click `×` on the second tab to close it; confirm the first tab remains active.
5. **Resize & Close**:
   - Resize the window — confirm both the chrome bar width and content `WebView` bounds resize smoothly without overlap.
   - Close the window (`Cmd+W` / red close button) — confirm clean process exit with code `0`.
