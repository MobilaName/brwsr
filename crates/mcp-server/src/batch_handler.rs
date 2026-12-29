//! Batched interaction MCP tool handler (`page_act_batch`).

use browser_core::BrowserHandle;
use browser_domain::{BrowserError, Capability, DocumentRevision, ElementId, EntryId, TabId};
use credentials::{CredentialKind, CredentialService};
use page_bridge::{ActionOutcome, PressKeyRequest, ScrollRequest, SelectRequest, TypeRequest};
use rmcp::model::{CallToolResult, JsonObject};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::credential_handlers::{
    execute_credential_fill, require_credentials, CredentialFillTarget,
};
use crate::handlers::{
    default_true, execute_wait_target, optional_non_empty, parse_args, parse_bounded_u32,
    parse_key_modifiers, parse_scroll_direction, parse_wait_target, require_handle,
    validate_press_key, RawWaitParams, WaitTarget,
};
use crate::registry::{MAX_BATCH_STEPS, MAX_SCROLL_AMOUNT};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageActBatchArgs {
    tab_id: String,
    expected_revision: DocumentRevision,
    steps: Vec<BatchStepArgs>,
    #[serde(default = "default_true")]
    stop_on_navigation: bool,
    #[serde(default)]
    stop_on_no_effect: bool,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum BatchStepArgs {
    Click {
        element_id: String,
    },
    Hover {
        element_id: String,
    },
    Type {
        element_id: String,
        text: String,
    },
    PressKey {
        key: String,
        #[serde(default)]
        modifiers: Vec<String>,
        element_id: Option<String>,
    },
    SelectOption {
        element_id: String,
        value: Option<String>,
        label: Option<String>,
        index: Option<usize>,
    },
    Scroll {
        direction: String,
        amount: u64,
    },
    Wait {
        condition: String,
        element_id: Option<String>,
        text: Option<String>,
        pattern: Option<String>,
        idle_ms: Option<u64>,
        timeout_ms: Option<u64>,
    },
    CredentialFill {
        element_id: String,
        kind: CredentialKind,
        domain: Option<String>,
        username: Option<String>,
        entry_id: Option<String>,
    },
}

impl std::fmt::Debug for BatchStepArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Click { element_id } => f
                .debug_struct("Click")
                .field("element_id", element_id)
                .finish(),
            Self::Hover { element_id } => f
                .debug_struct("Hover")
                .field("element_id", element_id)
                .finish(),
            Self::Type { element_id, .. } => f
                .debug_struct("Type")
                .field("element_id", element_id)
                .field("text", &"<redacted>")
                .finish(),
            Self::PressKey {
                modifiers,
                element_id,
                ..
            } => f
                .debug_struct("PressKey")
                .field("key", &"<redacted>")
                .field("modifiers", modifiers)
                .field("element_id", element_id)
                .finish(),
            Self::SelectOption {
                element_id, index, ..
            } => f
                .debug_struct("SelectOption")
                .field("element_id", element_id)
                .field("value", &"<redacted>")
                .field("label", &"<redacted>")
                .field("index", index)
                .finish(),
            Self::Scroll { direction, amount } => f
                .debug_struct("Scroll")
                .field("direction", direction)
                .field("amount", amount)
                .finish(),
            Self::Wait {
                condition,
                element_id,
                idle_ms,
                timeout_ms,
                ..
            } => f
                .debug_struct("Wait")
                .field("condition", condition)
                .field("element_id", element_id)
                .field("text", &"<redacted>")
                .field("pattern", &"<redacted>")
                .field("idle_ms", idle_ms)
                .field("timeout_ms", timeout_ms)
                .finish(),
            Self::CredentialFill {
                element_id,
                kind,
                domain,
                username,
                entry_id,
            } => f
                .debug_struct("CredentialFill")
                .field("element_id", element_id)
                .field("kind", kind)
                .field("domain", domain)
                .field("username", username)
                .field("entry_id", entry_id)
                .finish(),
        }
    }
}

enum ValidatedStep {
    Click {
        element_id: ElementId,
    },
    Hover {
        element_id: ElementId,
    },
    Type {
        element_id: ElementId,
        text: String,
    },
    PressKey {
        element_id: Option<ElementId>,
        request: PressKeyRequest,
    },
    SelectOption {
        element_id: ElementId,
        request: SelectRequest,
    },
    Scroll {
        request: ScrollRequest,
    },
    Wait(WaitTarget),
    CredentialFill {
        element_id: ElementId,
        target: CredentialFillTarget,
    },
}

impl ValidatedStep {
    const fn action_name(&self) -> &'static str {
        match self {
            Self::Click { .. } => "click",
            Self::Hover { .. } => "hover",
            Self::Type { .. } => "type",
            Self::PressKey { .. } => "press_key",
            Self::SelectOption { .. } => "select_option",
            Self::Scroll { .. } => "scroll",
            Self::Wait(_) => "wait",
            Self::CredentialFill { .. } => "credential_fill",
        }
    }

    fn parse(step: BatchStepArgs) -> Result<Self, BrowserError> {
        match step {
            BatchStepArgs::Click { element_id } => Ok(Self::Click {
                element_id: ElementId::parse(&element_id)?,
            }),
            BatchStepArgs::Hover { element_id } => Ok(Self::Hover {
                element_id: ElementId::parse(&element_id)?,
            }),
            BatchStepArgs::Type { element_id, text } => Ok(Self::Type {
                element_id: ElementId::parse(&element_id)?,
                text,
            }),
            BatchStepArgs::PressKey {
                key,
                modifiers,
                element_id,
            } => {
                validate_press_key(&key)?;
                let parsed_modifiers = parse_key_modifiers(&modifiers)?;
                let parsed_el = element_id.as_deref().map(ElementId::parse).transpose()?;
                Ok(Self::PressKey {
                    element_id: parsed_el,
                    request: PressKeyRequest {
                        key,
                        modifiers: parsed_modifiers,
                        element_id: None,
                    },
                })
            }
            BatchStepArgs::SelectOption {
                element_id,
                value,
                label,
                index,
            } => {
                let parsed_el = ElementId::parse(&element_id)?;
                let request = SelectRequest {
                    element_id: String::new(),
                    value,
                    label,
                    index,
                };
                request.validate()?;
                Ok(Self::SelectOption {
                    element_id: parsed_el,
                    request,
                })
            }
            BatchStepArgs::Scroll { direction, amount } => Ok(Self::Scroll {
                request: ScrollRequest {
                    direction: parse_scroll_direction(&direction)?,
                    amount: parse_bounded_u32("amount", amount, MAX_SCROLL_AMOUNT)?,
                },
            }),
            BatchStepArgs::Wait {
                condition,
                element_id,
                text,
                pattern,
                idle_ms,
                timeout_ms,
            } => Ok(Self::Wait(parse_wait_target(RawWaitParams {
                condition,
                element_id,
                text,
                pattern,
                idle_ms,
                timeout_ms,
            })?)),
            BatchStepArgs::CredentialFill {
                element_id,
                kind,
                domain,
                username,
                entry_id,
            } => Ok(Self::CredentialFill {
                element_id: ElementId::parse(&element_id)?,
                target: CredentialFillTarget {
                    kind,
                    domain: optional_non_empty("domain", domain.as_deref())?.map(str::to_owned),
                    username: optional_non_empty("username", username.as_deref())?
                        .map(str::to_owned),
                    entry_id: entry_id.as_deref().map(EntryId::parse).transpose()?,
                },
            }),
        }
    }

    async fn execute(
        self,
        handle: &BrowserHandle,
        credentials: Option<&CredentialService>,
        tab_id: TabId,
        expected_revision: DocumentRevision,
    ) -> Result<ActionOutcome, BrowserError> {
        match self {
            Self::Click { element_id } => handle.click(tab_id, element_id, expected_revision).await,
            Self::Hover { element_id } => handle.hover(tab_id, element_id, expected_revision).await,
            Self::Type { element_id, text } => {
                handle
                    .type_text(
                        tab_id,
                        element_id,
                        expected_revision,
                        TypeRequest {
                            element_id: String::new(),
                            text,
                            clear_first: false,
                        },
                    )
                    .await
            }
            Self::PressKey {
                element_id,
                request,
            } => {
                handle
                    .press_key(tab_id, element_id, expected_revision, request)
                    .await
            }
            Self::SelectOption {
                element_id,
                request,
            } => {
                handle
                    .select(tab_id, element_id, expected_revision, request)
                    .await
            }
            Self::Scroll { request } => handle.scroll(tab_id, request).await,
            Self::Wait(wait) => {
                let (_, outcome) = execute_wait_target(handle, tab_id, wait).await?;
                Ok(outcome)
            }
            Self::CredentialFill { element_id, target } => {
                let (_, outcome) = execute_credential_fill(
                    handle,
                    credentials,
                    tab_id,
                    element_id,
                    expected_revision,
                    target,
                )
                .await?;
                Ok(outcome)
            }
        }
    }
}

pub(crate) async fn handle_page_act_batch(
    handle: Option<&BrowserHandle>,
    credentials: Option<&CredentialService>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: PageActBatchArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    if args.steps.is_empty() || args.steps.len() > MAX_BATCH_STEPS {
        return Err(BrowserError::InvalidArgument {
            message: format!("steps must contain between 1 and {MAX_BATCH_STEPS} items"),
        });
    }

    let mut validated_steps = Vec::with_capacity(args.steps.len());
    let mut needs_credentials = false;
    for raw_step in args.steps {
        let step = ValidatedStep::parse(raw_step)?;
        if matches!(step, ValidatedStep::CredentialFill { .. }) {
            needs_credentials = true;
        }
        validated_steps.push(step);
    }

    let handle = require_handle(handle)?;
    if needs_credentials {
        let _ = require_credentials(credentials)?;
    }

    if !handle.capabilities().await?.has(Capability::Input) {
        return Err(BrowserError::UnsupportedCapability {
            capability: Capability::Input,
        });
    }
    handle
        .ensure_tab_revision(tab_id, args.expected_revision)
        .await?;

    let total_steps = validated_steps.len();
    let mut step_results: Vec<Value> = Vec::with_capacity(total_steps);

    for (index, step) in validated_steps.into_iter().enumerate() {
        let action = step.action_name();
        let is_wait = matches!(step, ValidatedStep::Wait(_));
        match step
            .execute(handle, credentials, tab_id, args.expected_revision)
            .await
        {
            Ok(outcome) => {
                let no_effect = outcome_has_no_effect(&outcome);
                let mut step_result = json!({
                    "index": index,
                    "action": action,
                    "performed": outcome.performed,
                    "navigation_observed": outcome.navigation_observed,
                    "dom_changed": outcome.dom_changed,
                });
                if let (Some(effect), Some(map)) = (&outcome.effect, step_result.as_object_mut()) {
                    map.insert("effect".to_owned(), json!(effect));
                }
                step_results.push(step_result);
                let state = handle.tab_state(tab_id).await?;
                let navigated = outcome.navigation_observed
                    || state.loading
                    || state.revision != args.expected_revision;
                let stop_reason = if args.stop_on_navigation && navigated {
                    Some("navigation")
                } else if args.stop_on_no_effect && !is_wait && no_effect {
                    Some("no_effect")
                } else {
                    None
                };
                if let Some(reason) = stop_reason {
                    return Ok(CallToolResult::structured(json!({
                        "completed_steps": index + 1,
                        "total_steps": total_steps,
                        "final_revision": state.revision,
                        "stopped_reason": reason,
                        "step_results": step_results,
                    })));
                }
            }
            Err(err) => {
                let final_revision = handle
                    .tab_state(tab_id)
                    .await
                    .map(|s| s.revision)
                    .unwrap_or(args.expected_revision);
                step_results.push(json!({
                    "index": index,
                    "action": action,
                    "performed": false,
                    "error_code": err.error_code(),
                    "error_message": err.to_string(),
                }));
                return Ok(CallToolResult::structured_error(json!({
                    "code": err.error_code(),
                    "message": err.to_string(),
                    "completed_steps": index,
                    "total_steps": total_steps,
                    "final_revision": final_revision,
                    "stopped_reason": "error",
                    "failed_step_index": index,
                    "step_results": step_results,
                })));
            }
        }
    }

    let final_revision = handle.tab_state(tab_id).await?.revision;
    Ok(CallToolResult::structured(json!({
        "completed_steps": total_steps,
        "total_steps": total_steps,
        "final_revision": final_revision,
        "stopped_reason": null,
        "step_results": step_results,
    })))
}

fn outcome_has_no_effect(outcome: &ActionOutcome) -> bool {
    if outcome.dom_changed || outcome.navigation_observed {
        return false;
    }
    outcome.effect.as_ref().is_none_or(|effect| {
        !effect.target_state_changed
            && !effect.focus_changed
            && effect.aria_changes.is_empty()
            && effect.new_popups.is_empty()
    })
}
