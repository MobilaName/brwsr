//! JavaScript dialog domain types (`alert`, `confirm`, `prompt`, `beforeunload`).

use std::fmt;

use serde::{Deserialize, Serialize};

/// Maximum UTF-8 byte length retained for a pending dialog's `message`.
pub const MAX_DIALOG_MESSAGE_LEN: usize = 1024;

/// Maximum UTF-8 byte length retained for a pending `prompt` dialog's `default_value`.
pub const MAX_DIALOG_DEFAULT_VALUE_LEN: usize = 1024;

/// Kind of native JavaScript dialog intercepted from a page.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DialogKind {
    /// `window.alert(message)`
    Alert,
    /// `window.confirm(message)`
    Confirm,
    /// `window.prompt(message, defaultValue)`
    Prompt,
    /// `beforeunload` confirmation prompt.
    #[serde(rename = "beforeunload")]
    BeforeUnload,
}

impl DialogKind {
    /// Returns the stable wire name for this dialog kind.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Alert => "alert",
            Self::Confirm => "confirm",
            Self::Prompt => "prompt",
            Self::BeforeUnload => "beforeunload",
        }
    }
}

impl fmt::Display for DialogKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Action taken to resolve a pending JavaScript dialog.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DialogAction {
    /// Accept / confirm / OK the dialog.
    Accept,
    /// Dismiss / cancel the dialog.
    Dismiss,
}

impl DialogAction {
    /// Returns the stable wire name for this dialog action.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::Dismiss => "dismiss",
        }
    }
}

impl fmt::Display for DialogAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Policy controlling how newly opened JavaScript dialogs are handled.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DialogPolicy {
    /// Hold the dialog open and surface it until `page_dialog_respond` resolves it.
    #[default]
    Pending,
    /// Automatically dismiss newly opened dialogs immediately without waiting.
    AutoDismiss,
}

/// Bounded metadata describing a pending native JavaScript dialog on a tab.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DialogInfo {
    /// Dialog kind (`alert`, `confirm`, `prompt`, `beforeunload`).
    pub kind: DialogKind,
    /// Bounded dialog message text.
    pub message: String,
    /// Optional bounded default input text (for `prompt` dialogs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_value: Option<String>,
}

impl DialogInfo {
    /// Constructs a [`DialogInfo`], bounding `message` and `default_value` to
    /// [`MAX_DIALOG_MESSAGE_LEN`] and [`MAX_DIALOG_DEFAULT_VALUE_LEN`] bytes on
    /// valid UTF-8 boundaries.
    pub fn new(
        kind: DialogKind,
        message: impl Into<String>,
        default_value: Option<String>,
    ) -> Self {
        Self {
            kind,
            message: truncate_utf8(&message.into(), MAX_DIALOG_MESSAGE_LEN),
            default_value: default_value.map(|v| truncate_utf8(&v, MAX_DIALOG_DEFAULT_VALUE_LEN)),
        }
    }

    /// Formats a concise warning string suitable for `page_snapshot.warnings`.
    pub fn warning_text(&self) -> String {
        match &self.default_value {
            Some(default) => format!(
                "pending_dialog ({}, default={:?}): {}",
                self.kind, default, self.message
            ),
            None => format!("pending_dialog ({}): {}", self.kind, self.message),
        }
    }
}

/// Response payload used to resolve a pending JavaScript dialog.
///
/// `Debug` intentionally redacts `prompt_text` so user/agent input is never
/// emitted to logs or diagnostics.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialogResponse {
    /// Whether to accept or dismiss the dialog.
    pub action: DialogAction,
    /// Optional text submitted for `prompt` dialogs when accepting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_text: Option<String>,
}

impl fmt::Debug for DialogResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DialogResponse")
            .field("action", &self.action)
            .field(
                "prompt_text",
                &self.prompt_text.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_kind_serializes_expected_wire_names() {
        assert_eq!(
            serde_json::to_string(&DialogKind::Alert).unwrap(),
            "\"alert\""
        );
        assert_eq!(
            serde_json::to_string(&DialogKind::Confirm).unwrap(),
            "\"confirm\""
        );
        assert_eq!(
            serde_json::to_string(&DialogKind::Prompt).unwrap(),
            "\"prompt\""
        );
        assert_eq!(
            serde_json::to_string(&DialogKind::BeforeUnload).unwrap(),
            "\"beforeunload\""
        );
    }

    #[test]
    fn dialog_info_bounds_long_message_and_default_value_on_utf8_boundary() {
        let long_msg = "é".repeat(700); // 1400 bytes
        let long_default = "a".repeat(1500);
        let info = DialogInfo::new(DialogKind::Prompt, long_msg, Some(long_default));
        assert!(info.message.len() <= MAX_DIALOG_MESSAGE_LEN);
        assert!(info.message.is_char_boundary(info.message.len()));
        assert_eq!(
            info.default_value.as_ref().map(String::len),
            Some(MAX_DIALOG_DEFAULT_VALUE_LEN)
        );
    }

    #[test]
    fn dialog_response_debug_redacts_prompt_text() {
        let secret = "super-secret-prompt-answer";
        let resp = DialogResponse {
            action: DialogAction::Accept,
            prompt_text: Some(secret.to_owned()),
        };
        let rendered = format!("{resp:?}");
        assert!(!rendered.contains(secret));
        assert!(rendered.contains("<redacted>"));
    }
}
