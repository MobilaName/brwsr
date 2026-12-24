//! MCP handlers for `transcription_*` tools.

use browser_domain::{BrowserError, TabId};
use rmcp::model::{CallToolResult, JsonObject};
use serde::Deserialize;
use serde_json::json;
use transcription::{
    AudioSource, TranscriptFormat, TranscriptionHandle, TranscriptionReadQuery, MAX_READ_LIMIT,
};

use crate::handlers::{
    optional_non_empty, parse_args, parse_bounded_u32, require_non_empty, serialize_structured,
    EmptyArgs,
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TranscriptionStartArgs {
    source: Option<String>,
    language: Option<String>,
    tab_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TranscriptionReadArgs {
    session_id: String,
    since_seq: Option<u64>,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    query: Option<String>,
    format: Option<String>,
    limit: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TranscriptionStopArgs {
    session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TranscriptionDeleteArgs {
    session_id: String,
}

fn require_transcription(
    handle: Option<&TranscriptionHandle>,
) -> Result<&TranscriptionHandle, BrowserError> {
    handle.ok_or_else(|| BrowserError::EngineError {
        detail: "transcription service is not attached".to_owned(),
    })
}

pub(crate) async fn handle_transcription_status(
    transcription: Option<&TranscriptionHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let _: EmptyArgs = parse_args(arguments)?;
    let handle = require_transcription(transcription)?;
    let status = handle.status().await?;
    serialize_structured(&status, "transcription status")
}

pub(crate) async fn handle_transcription_start(
    transcription: Option<&TranscriptionHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: TranscriptionStartArgs = parse_args(arguments)?;
    let source = match args.source.as_deref().unwrap_or("both") {
        "system" => AudioSource::System,
        "microphone" => AudioSource::Microphone,
        "both" => AudioSource::Both,
        other => {
            return Err(BrowserError::InvalidArgument {
                message: format!("invalid audio source: {other}"),
            });
        }
    };
    let language = optional_non_empty("language", args.language.as_deref())?.map(str::to_owned);
    let tab_id = args.tab_id.as_deref().map(TabId::parse).transpose()?;

    let handle = require_transcription(transcription)?;
    let status = handle.start(source, language, tab_id).await?;
    serialize_structured(&status, "transcription status")
}

pub(crate) async fn handle_transcription_read(
    transcription: Option<&TranscriptionHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: TranscriptionReadArgs = parse_args(arguments)?;
    let session_id = require_non_empty("session_id", &args.session_id)?;
    if let (Some(start), Some(end)) = (args.start_ms, args.end_ms) {
        if start > end {
            return Err(BrowserError::InvalidArgument {
                message: "start_ms must be <= end_ms".to_owned(),
            });
        }
    }
    let query = optional_non_empty("query", args.query.as_deref())?.map(str::to_owned);
    let format = match args.format.as_deref().unwrap_or("segments") {
        "segments" => TranscriptFormat::Segments,
        "text" => TranscriptFormat::Text,
        other => {
            return Err(BrowserError::InvalidArgument {
                message: format!("invalid transcript format: {other}"),
            });
        }
    };
    let limit = args
        .limit
        .map(|v| parse_bounded_u32("limit", v, MAX_READ_LIMIT as u64).map(|n| n as usize))
        .transpose()?;

    let handle = require_transcription(transcription)?;
    let page = handle
        .read_filtered(TranscriptionReadQuery {
            session_id: session_id.to_owned(),
            since_seq: args.since_seq,
            start_ms: args.start_ms,
            end_ms: args.end_ms,
            query,
            format,
            limit,
        })
        .await?;
    serialize_structured(&page, "transcription read result")
}

pub(crate) async fn handle_transcription_stop(
    transcription: Option<&TranscriptionHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: TranscriptionStopArgs = parse_args(arguments)?;
    let session_id = optional_non_empty("session_id", args.session_id.as_deref())?;

    let handle = require_transcription(transcription)?;
    let status = handle.stop(session_id).await?;
    serialize_structured(&status, "transcription status")
}

pub(crate) async fn handle_transcription_delete(
    transcription: Option<&TranscriptionHandle>,
    arguments: Option<JsonObject>,
) -> Result<CallToolResult, BrowserError> {
    let args: TranscriptionDeleteArgs = parse_args(arguments)?;
    let session_id = require_non_empty("session_id", &args.session_id)?;

    let handle = require_transcription(transcription)?;
    handle.delete_session(session_id).await?;
    Ok(CallToolResult::structured(json!({
        "ok": true,
        "session_id": session_id,
    })))
}
