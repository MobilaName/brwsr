//! Credential vault MCP tool handlers.

use browser_core::BrowserHandle;
use browser_domain::{BrowserError, DocumentRevision, ElementId, EntryId, TabId};
use credentials::{
    CredentialKind, CredentialService, ResolveRequest, SaveCredential, SecretValue,
    UpdateCredential,
};
use page_bridge::{ActionOutcome, TypeRequest};
use rmcp::model::{CallToolResult, JsonObject};
use serde::Deserialize;
use serde_json::json;

use crate::handlers::{optional_non_empty, parse_args, require_handle};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CredentialListArgs {
    domain: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CredentialSaveArgs {
    domain: String,
    #[serde(default)]
    allowed_domains: Vec<String>,
    username: Option<String>,
    label: Option<String>,
    password: Option<String>,
    #[serde(default)]
    generate_password: bool,
    totp_secret: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CredentialUpdateArgs {
    entry_id: String,
    username: Option<String>,
    label: Option<String>,
    password: Option<String>,
    #[serde(default)]
    generate_password: bool,
    totp_secret: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CredentialFillArgs {
    tab_id: String,
    element_id: String,
    expected_revision: DocumentRevision,
    kind: CredentialKind,
    domain: Option<String>,
    username: Option<String>,
    entry_id: Option<String>,
}

pub(crate) fn require_credentials(
    service: Option<&CredentialService>,
) -> Result<&CredentialService, BrowserError> {
    service.ok_or_else(|| BrowserError::EngineError {
        detail: "credential service is not attached".to_owned(),
    })
}

pub(crate) fn handle_credential_list(
    credentials: Option<&CredentialService>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: CredentialListArgs = parse_args(arguments)?;
    let domain = optional_non_empty("domain", args.domain.as_deref())?;
    let service = require_credentials(credentials)?;
    let entries = service.list(domain)?;
    Ok(CallToolResult::structured(
        json!({ "credentials": entries }),
    ))
}

pub(crate) fn handle_credential_save(
    credentials: Option<&CredentialService>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: CredentialSaveArgs = parse_args(arguments)?;
    let service = require_credentials(credentials)?;
    let entry_id = service.save(SaveCredential {
        domain: args.domain,
        allowed_domains: args.allowed_domains,
        username: args.username,
        label: args.label,
        password: args.password.map(SecretValue::new),
        generate_password: args.generate_password,
        totp_secret: args.totp_secret.map(SecretValue::new),
    })?;
    Ok(CallToolResult::structured(json!({ "entry_id": entry_id })))
}

pub(crate) fn handle_credential_update(
    credentials: Option<&CredentialService>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: CredentialUpdateArgs = parse_args(arguments)?;
    let entry_id = EntryId::parse(&args.entry_id)?;
    let service = require_credentials(credentials)?;
    service.update(UpdateCredential {
        entry_id,
        username: args.username,
        label: args.label,
        password: args.password.map(SecretValue::new),
        generate_password: args.generate_password,
        totp_secret: args.totp_secret.map(SecretValue::new),
    })?;
    Ok(CallToolResult::structured(json!({
        "ok": true,
        "entry_id": entry_id,
    })))
}

pub(crate) struct CredentialFillTarget {
    pub kind: CredentialKind,
    pub domain: Option<String>,
    pub username: Option<String>,
    pub entry_id: Option<EntryId>,
}

pub(crate) async fn execute_credential_fill(
    handle: &BrowserHandle,
    credentials: Option<&CredentialService>,
    tab_id: TabId,
    element_id: ElementId,
    expected_revision: DocumentRevision,
    target: CredentialFillTarget,
) -> Result<(EntryId, ActionOutcome), BrowserError> {
    let service = require_credentials(credentials)?;
    let tab = handle.tab_state(tab_id).await?;
    let resolved = service.resolve(&ResolveRequest {
        tab_url: tab.url,
        kind: target.kind,
        domain: target.domain,
        username: target.username,
        entry_id: target.entry_id,
    })?;

    let req = TypeRequest {
        element_id: String::new(),
        text: resolved.value.expose().to_owned(),
        clear_first: true,
    };
    let outcome = handle
        .type_text(tab_id, element_id, expected_revision, req)
        .await?;
    Ok((resolved.entry_id, outcome))
}

pub(crate) async fn handle_credential_fill(
    handle: Option<&BrowserHandle>,
    credentials: Option<&CredentialService>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: CredentialFillArgs = parse_args(arguments)?;
    let tab_id = TabId::parse(&args.tab_id)?;
    let element_id = ElementId::parse(&args.element_id)?;
    let entry_id = args.entry_id.as_deref().map(EntryId::parse).transpose()?;
    let domain = optional_non_empty("domain", args.domain.as_deref())?.map(str::to_owned);
    let username = optional_non_empty("username", args.username.as_deref())?.map(str::to_owned);

    let handle = require_handle(handle)?;
    let (resolved_entry_id, _outcome) = execute_credential_fill(
        handle,
        credentials,
        tab_id,
        element_id,
        args.expected_revision,
        CredentialFillTarget {
            kind: args.kind,
            domain,
            username,
            entry_id,
        },
    )
    .await?;

    Ok(CallToolResult::structured(json!({
        "ok": true,
        "kind": args.kind,
        "entry_id": resolved_entry_id,
    })))
}
