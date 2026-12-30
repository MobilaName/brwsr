---
name: brwsr
description: Control the local Brwsr desktop app via its Streamable HTTP MCP server for web navigation, accessibility-snapshot-based interaction, screenshots, credential-vault autofill, and audio transcription.
---

# Brwsr Skill

Use `brwsr` through its typed MCP tools—never assume CSS selectors or arbitrary JavaScript evaluation.

## Core Interaction Loop

1. **Check readiness & tabs**
   - Call `browser_status` to verify `ready: true` and inspect capabilities/platform.
   - Call `tabs_list` to find an existing `tab_id`, or `tabs_open` (`{ "url": "https://..." }`) to open one (`http`/`https` only by default).
   - When comparing pages or keeping form state intact, open a second tab with `tabs_open` and switch via `tab_id` instead of navigating away. Close temporary or unnecessary tabs with `tabs_close` when they are no longer needed.

2. **Navigate and wait for stability**
   - Prefer `page_back` and `page_forward` over `page_navigate` when moving between previously visited pages—it reuses history state and is faster than cold-navigating by URL.
   - Use `page_navigate` or `page_reload` when you need a new URL or fresh load.
   - Always wait before snapshotting instead of polling with `page_snapshot`: use `page_wait` with `condition` in `"dom_ready" | "navigation_complete" | "element_visible" | "element_enabled" | "text_present" | "text_gone" | "url_matches" | "network_idle"` (`timeout_ms`: `1..=30000`, default `10000`; `element_id` required for `element_visible`/`element_enabled`; `text` required for `text_present`/`text_gone`; `pattern` required for `url_matches`; `idle_ms`: `100..=5000`, default `500` for `network_idle`).

3. **Snapshot -> Act using `element_id` + `document_revision`**
   - Call `page_snapshot` (`tab_id`, `include_non_interactive: false` by default, `max_elements: 1..=2000` default `500`, optional `root_element_id` + `expected_revision` to scope to a subtree, `viewport_only: false` by default, optional `since_revision` to receive an incremental `added`/`changed`/`removed` diff against a cached snapshot, optional `focus: "popup"` to scope to the topmost open dialog/popup subtree—cannot be combined with `root_element_id`). Snapshots are allowed once `dom_ready` is reached even if subresources are still loading (`warnings` will include `"loading"`).
   - **Targeted lookup:** Use `page_find` (`tab_id`, optional `query`, `role`, `text`, `limit: 1..=50` default `20`, `visible_only: false` by default) to locate specific buttons, links, or inputs by name/role/text without pulling a full snapshot; returned `element_id`s are valid at the returned `document_revision`.
   - Keep `include_non_interactive: false` when clicking/typing to keep snapshots fast and compact; set `include_non_interactive: true` only when you need to read page text, headings, or labels.
   - **Reading articles, docs, and tables:** Prefer `page_read` (`tab_id`, optional `max_chars` `256..=100000` default `16000`, `include_links` default `true`, optional `root_element_id` + `expected_revision`) over `page_snapshot(include_non_interactive: true)` when you want to read page prose, code blocks, or HTML tables as compact Markdown.
   - If `truncated: true` is returned, raise `max_elements` (up to `2000`) or scroll and re-snapshot.
   - Save `document_revision` and pick target `element_id` values by `role`, `name`, `visible`, and `enabled`.
   - Pass `expected_revision: document_revision` to `page_click`, `page_hover`, `page_drag`, `page_type`, `page_press_key`, and `page_select_option`.
   - Use `page_hover` (`element_id`, `expected_revision`) to reveal hover menus, tooltips, or row action buttons before re-snapshotting.
   - Use `page_drag` (`source_element_id`, `expected_revision`, and either `target_element_id` or bounded `delta_x`/`delta_y` in `-4000..=4000`) for drag-and-drop lists, kanban cards, and sliders.
   - Use `page_select_option` (`element_id`, `expected_revision`, and exactly one of `value`, `label`, or `index`) for `<select>` dropdowns and `[role="listbox"]` widgets.
   - Use `page_press_key` (`key`, optional `modifiers: ["Control"|"Alt"|"Shift"|"Meta"]`, optional `element_id`, `expected_revision`) for keyboard navigation, modals (`Escape`), form submission (`Enter`), or command-palette shortcuts (`Meta+k`).
   - Use `page_act_batch` (`tab_id`, `expected_revision`, `steps` of 1–20 `click`/`hover`/`type`/`press_key`/`select_option`/`scroll`/`wait`/`credential_fill` items, optional `stop_on_navigation` default `true`, optional `stop_on_no_effect` default `false`) to fill multi-field forms or run deterministic sequences in a single round-trip; each step returns `effect` when available, and the batch aborts immediately on the first error, navigation, or (when `stop_on_no_effect: true`) no-effect step.
   - Check `warnings`, `navigation_observed`, `dom_changed`, and `effect` (`target_state_changed`, `aria_changes`, `value_after`, `focus_changed`, `new_popups`) returned by `page_click`, `page_type`, `page_press_key`, and `page_select_option` (and `dom_changed`/`navigation_observed` on `page_hover`/`page_drag`); if the page navigated or the DOM changed, take a fresh `page_snapshot` before the next action.
   - **Stale elements & revisions:** `document_revision` advances on both navigation and significant DOM mutations, while `element_id`s for untouched attached DOM nodes remain stable across non-navigation DOM mutations (detached nodes and navigations invalidate `element_id`s). If you receive `STALE_ELEMENT` or `ELEMENT_NOT_FOUND`, re-run `page_snapshot` (or `page_find`) and retry with the new `document_revision` and `element_id`.

4. **Scroll, Viewport Recovery & Visual Inspection**
   - Use `page_scroll` (`direction`: `"up" | "down" | "left" | "right"`, `amount`: `1..=10000` px) and re-snapshot to reveal off-screen elements.
   - If key controls remain missing/invisible or `page_scroll` does not reveal clipped/responsive content, call `browser_resize` (e.g., `1280x800` or `1440x900`, bounded `320..=7680` × `480..=4320`) and re-snapshot.
   - Prefer `page_snapshot` over `page_screenshot` unless you specifically need visual verification (layout, images, charts). Use `element_id` + `expected_revision` to crop `page_screenshot` to a single component, `full_page: true` to inspect long pages, or `annotate: true` for Set-of-Mark visual grounding with `element_id` badges + `document_revision` metadata on icon-heavy UIs (all three modes are mutually exclusive). `page_snapshot` and `page_screenshot` share a `20 req/s` rate limit and may return `RESOURCE_LIMIT` if polled tightly.

5. **Audio Transcription (when needed)**
   - `transcription_status` -> check `state` (`"idle" | "running" | "stopping"`), `model_ready`, and `recent_sessions` (for persisted past `session_id`s).
   - `transcription_start` (`source`: `"system" | "microphone" | "both"`, optional `language`, optional `tab_id`) -> returns `session_id`.
   - Poll incrementally with `transcription_read` (`session_id`, `since_seq`, `limit: 1..=500`), advancing `since_seq = next_seq` while `has_more` is true.
   - Query past or active sessions with optional `start_ms`, `end_ms`, `query` (case-insensitive substring), and `format: "segments" | "text"` (compact `[HH:MM:SS] (source) text` output).
   - Finish with `transcription_stop` (`session_id`), and delete sensitive/unwanted stopped sessions with `transcription_delete` (`session_id`).

6. **Credential Vault (blind autofill on HTTPS)**
   - Call `credential_list` (`domain?`) to inspect non-secret metadata (`entry_id`, `domain`, `allowed_domains`, `username`, `label`, `has_password`, `has_totp`). This works even while the portable vault (`vault.brwsr`) is locked or uninitialized.
   - Use `credential_save` (with `password` or `generate_password: true`, optional `totp_secret`) or `credential_update` to create/update entries; secrets are stored in the encrypted `vault.brwsr` vault and never returned.
   - Call `credential_fill` (`tab_id`, `element_id`, `expected_revision`, `kind: "username" | "password" | "otp"`, optional `domain`/`username`/`entry_id`) to type credentials directly into form fields without exposing secrets.
   - If `credential_save`, `credential_update`, `credential_fill`, or `page_act_batch` (with `credential_fill`) returns `VAULT_LOCKED`, the vault is locked or uninitialized—ask the user to initialize or unlock it in the browser chrome `Keys` drawer (unlock, PIN changes, and deletion are UI-only; no MCP unlock tool exists).

## Rules & Pitfalls

- **Close unnecessary tabs:** Call `tabs_close` to close any tabs that are no longer needed once your task is done.
- **Dismiss popups and cookie banners immediately:** Whenever a cookie-consent dialog, modal, or overlay popup appears, close or reject/accept it via `page_click` (then re-snapshot if the DOM changed) before interacting with the underlying page.
- **Resolve native JS dialogs immediately:** If `tabs_list` (`pending_dialog`) or `page_snapshot` (`warnings`) reports a pending `alert`, `confirm`, `prompt`, or `beforeunload` dialog, call `page_dialog_respond` (`action: "accept" | "dismiss"`, optional `prompt_text`) before continuing.
- **Managed downloads:** After clicking a download link, call `page_downloads` (`action: "list"`) to get `download_id`, `action: "wait"` (`download_id`, optional `timeout_ms: 1..=30000`) to wait for completion and obtain the sanitized file `path`, or `action: "cancel"` (`download_id`) to cancel an active download.
- **Permission-gated file uploads:** Use `page_upload_file` (`tab_id`, `element_id`, `expected_revision`, `paths` of 1–10 local file paths) to attach files to an `<input type="file">`. Paths are restricted to user-approved upload directories or explicit human confirmation (`PERMISSION_DENIED` otherwise).
- **Never** fabricate `element_id`s or reuse them across navigations.
- **Never** expect password values or hidden fields in `page_snapshot`—they are intentionally omitted/masked.
- **Handle structured errors** (`TAB_NOT_FOUND`, `STALE_ELEMENT`, `NAVIGATION_IN_PROGRESS`, `TIMEOUT`, `RESOURCE_LIMIT`, `PERMISSION_DENIED`, `VAULT_LOCKED`) by waiting, re-snapshotting, or asking the user to unlock the vault in the `Keys` drawer rather than blind retries.
