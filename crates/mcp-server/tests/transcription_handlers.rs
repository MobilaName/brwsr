use std::time::Duration;

use mcp_server::{McpServerConfig, McpServerHandle};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, ORIGIN};
use reqwest::StatusCode;
use serde_json::{json, Value};
use transcription::{
    AudioSource, MockAudioCapture, MockTranscriber, TranscribedChunk, TranscriptionWorker,
    WorkerConfig, MODEL_NAME,
};

const TEST_TOKEN: &str = "transcription-handlers-test-token-012345";

fn extract_json_rpc_payload(
    content_type: &str,
    body: &str,
) -> Result<Value, Box<dyn std::error::Error>> {
    if content_type.contains("text/event-stream") {
        let last = body
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .ok_or("SSE response contained no data events")?;
        Ok(serde_json::from_str(last)?)
    } else {
        Ok(serde_json::from_str(body)?)
    }
}

async fn post_mcp(
    client: &reqwest::Client,
    endpoint: &str,
    origin: &str,
    session_id: Option<&str>,
    payload: &Value,
) -> Result<(StatusCode, Option<String>, Option<Value>), Box<dyn std::error::Error>> {
    let mut builder = client
        .post(endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header(AUTHORIZATION, format!("Bearer {TEST_TOKEN}"))
        .header(ORIGIN, origin)
        .json(payload);
    if let Some(sid) = session_id {
        builder = builder.header("mcp-session-id", sid);
    }
    let resp = builder.send().await?;
    let status = resp.status();
    let new_session_id = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let body = resp.text().await?;
    let parsed = if body.trim().is_empty() {
        None
    } else {
        Some(extract_json_rpc_payload(&content_type, &body)?)
    };
    Ok((status, new_session_id, parsed))
}

struct McpTestClient {
    client: reqwest::Client,
    endpoint: String,
    origin: String,
    session_id: Option<String>,
    next_id: u64,
}

impl McpTestClient {
    async fn connect(server: &McpServerHandle) -> Result<Self, Box<dyn std::error::Error>> {
        let client = reqwest::Client::new();
        let endpoint = server.endpoint_url();
        let origin = format!("http://{}", server.addr());

        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "transcription-test", "version": "0.1.0" }
            }
        });
        let (status, session_id, _) =
            post_mcp(&client, &endpoint, &origin, None, &init_req).await?;
        assert_eq!(status, StatusCode::OK);

        let notif = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        });
        let (notif_status, _, _) =
            post_mcp(&client, &endpoint, &origin, session_id.as_deref(), &notif).await?;
        assert!(notif_status.is_success());

        Ok(Self {
            client,
            endpoint,
            origin,
            session_id,
            next_id: 2,
        })
    }

    async fn call_tool(
        &mut self,
        name: &str,
        arguments: Value,
    ) -> Result<Value, Box<dyn std::error::Error>> {
        let id = self.next_id;
        self.next_id += 1;
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments
            }
        });
        let (status, _, body) = post_mcp(
            &self.client,
            &self.endpoint,
            &self.origin,
            self.session_id.as_deref(),
            &req,
        )
        .await?;
        assert_eq!(status, StatusCode::OK);
        let json = body.ok_or("tools/call returned empty body")?;
        Ok(json["result"].clone())
    }
}

#[tokio::test]
async fn unattached_transcription_returns_engine_error() -> Result<(), Box<dyn std::error::Error>> {
    let server = McpServerHandle::bind_loopback(McpServerConfig::new(TEST_TOKEN)).await?;
    let mut client = McpTestClient::connect(&server).await?;

    for (tool, args) in [
        ("transcription_status", json!({})),
        ("transcription_start", json!({ "source": "system" })),
        ("transcription_read", json!({ "session_id": "tx-1" })),
        ("transcription_stop", json!({})),
        ("transcription_delete", json!({ "session_id": "tx-1" })),
    ] {
        let res = client.call_tool(tool, args).await?;
        assert_eq!(res["isError"], json!(true), "{tool} should error");
        assert_eq!(
            res["structuredContent"]["code"],
            json!("ENGINE_ERROR"),
            "{tool} should return ENGINE_ERROR when unattached"
        );
    }

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn transcription_lifecycle_and_validation() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let model_path = dir.path().join(transcription::MODEL_FILENAME);
    std::fs::write(&model_path, b"mock-model-bytes")?;
    std::fs::write(
        transcription::resolve_vad_path_for_model(&model_path),
        b"mock-vad-bytes",
    )?;

    let capture = MockAudioCapture::new()
        .with_batch(AudioSource::System, vec![0.5_f32; 160])
        .with_batch(AudioSource::Microphone, vec![0.5_f32; 160]);
    let mut transcriber = MockTranscriber::new();
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 0,
        end_ms: 500,
        text: "first segment".to_owned(),
    }]));
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 0,
        end_ms: 500,
        text: "second segment".to_owned(),
    }]));

    let config = WorkerConfig {
        model_path,
        chunk_samples: 160,
        poll_interval: Duration::from_millis(10),
        ..WorkerConfig::default()
    };
    let handle = TranscriptionWorker::spawn(Box::new(capture), Box::new(transcriber), config)?;

    let server =
        McpServerHandle::bind_with_services(McpServerConfig::new(TEST_TOKEN), None, Some(handle))
            .await?;
    let mut client = McpTestClient::connect(&server).await?;

    // 1. Initial status
    let status = client.call_tool("transcription_status", json!({})).await?;
    assert_eq!(status["isError"], json!(false));
    assert_eq!(status["structuredContent"]["state"], json!("idle"));
    assert_eq!(status["structuredContent"]["model_name"], json!(MODEL_NAME));
    assert_eq!(status["structuredContent"]["model_ready"], json!(true));

    // 2. Argument validation (Red cases)
    for (tool, bad_args) in [
        ("transcription_status", json!({ "extra": true })),
        ("transcription_start", json!({ "source": "invalid" })),
        ("transcription_start", json!({ "language": "  " })),
        ("transcription_start", json!({ "tab_id": "invalid_tab" })),
        ("transcription_start", json!({ "extra": 1 })),
        ("transcription_read", json!({})),
        ("transcription_read", json!({ "session_id": "   " })),
        (
            "transcription_read",
            json!({ "session_id": "tx-1", "limit": 0 }),
        ),
        (
            "transcription_read",
            json!({ "session_id": "tx-1", "limit": 501 }),
        ),
        (
            "transcription_read",
            json!({ "session_id": "tx-1", "extra": 1 }),
        ),
        ("transcription_stop", json!({ "session_id": "" })),
        ("transcription_stop", json!({ "extra": 1 })),
    ] {
        let err = client.call_tool(tool, bad_args).await?;
        assert_eq!(err["isError"], json!(true), "{tool} should reject bad args");
        assert_eq!(
            err["structuredContent"]["code"],
            json!("INVALID_ARGUMENT"),
            "{tool} should return INVALID_ARGUMENT"
        );
    }

    // 3. Start session
    let started = client
        .call_tool(
            "transcription_start",
            json!({
                "source": "both",
                "language": "en",
                "tab_id": "tab_0000000000000007"
            }),
        )
        .await?;
    assert_eq!(started["isError"], json!(false));
    let session_id = started["structuredContent"]["session_id"]
        .as_str()
        .ok_or("missing session_id")?
        .to_owned();
    assert_eq!(started["structuredContent"]["state"], json!("running"));
    assert_eq!(started["structuredContent"]["source"], json!("both"));
    assert_eq!(started["structuredContent"]["language"], json!("en"));
    assert_eq!(
        started["structuredContent"]["tab_id"],
        json!("tab_0000000000000007")
    );

    // 4. Read paginated segments produced from the batched audio
    let mut page1 = json!({});
    for _ in 0..30 {
        page1 = client
            .call_tool(
                "transcription_read",
                json!({
                    "session_id": session_id,
                    "since_seq": 0,
                    "limit": 1
                }),
            )
            .await?;
        if page1["structuredContent"]["segments"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    assert_eq!(page1["isError"], json!(false));
    assert_eq!(
        page1["structuredContent"]["segments"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(page1["structuredContent"]["next_seq"], json!(1));

    // Read remaining segment(s)
    let page2 = client
        .call_tool(
            "transcription_read",
            json!({
                "session_id": session_id,
                "since_seq": 1,
                "limit": 10
            }),
        )
        .await?;
    assert_eq!(page2["isError"], json!(false));
    assert_eq!(
        page2["structuredContent"]["segments"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(page2["structuredContent"]["has_more"], json!(false));

    // 5. Stop session with mismatched ID fails, then matching ID succeeds
    let bad_stop = client
        .call_tool("transcription_stop", json!({ "session_id": "tx-999" }))
        .await?;
    assert_eq!(bad_stop["isError"], json!(true));
    assert_eq!(
        bad_stop["structuredContent"]["code"],
        json!("INVALID_ARGUMENT")
    );

    let stopped = client
        .call_tool("transcription_stop", json!({ "session_id": session_id }))
        .await?;
    assert_eq!(stopped["isError"], json!(false));
    assert_eq!(stopped["structuredContent"]["state"], json!("idle"));

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn transcription_read_filters_and_compact_text_format(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let model_path = dir.path().join(transcription::MODEL_FILENAME);
    std::fs::write(&model_path, b"mock-model-bytes")?;
    std::fs::write(
        transcription::resolve_vad_path_for_model(&model_path),
        b"mock-vad-bytes",
    )?;

    let capture = MockAudioCapture::new()
        .with_batch(AudioSource::System, vec![0.5_f32; 160])
        .with_batch(AudioSource::System, vec![0.5_f32; 160])
        .with_batch(AudioSource::System, vec![0.5_f32; 160]);
    let mut transcriber = MockTranscriber::new();
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 0,
        end_ms: 500,
        text: "Alpha meeting notes".to_owned(),
    }]));
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 1000,
        end_ms: 1500,
        text: "Beta action items".to_owned(),
    }]));
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 2000,
        end_ms: 2500,
        text: "Alpha follow up".to_owned(),
    }]));

    let config = WorkerConfig {
        model_path,
        chunk_samples: 160,
        poll_interval: Duration::from_millis(10),
        ..WorkerConfig::default()
    };
    let handle = TranscriptionWorker::spawn(Box::new(capture), Box::new(transcriber), config)?;
    let server =
        McpServerHandle::bind_with_services(McpServerConfig::new(TEST_TOKEN), None, Some(handle))
            .await?;
    let mut client = McpTestClient::connect(&server).await?;

    let started = client
        .call_tool("transcription_start", json!({ "source": "system" }))
        .await?;
    assert_eq!(started["isError"], json!(false));
    let session_id = started["structuredContent"]["session_id"]
        .as_str()
        .ok_or("missing session_id")?
        .to_owned();

    // Wait for all 3 segments to be transcribed.
    for _ in 0..40 {
        let res = client
            .call_tool(
                "transcription_read",
                json!({ "session_id": session_id, "since_seq": 0, "limit": 10 }),
            )
            .await?;
        if res["structuredContent"]["segments"]
            .as_array()
            .is_some_and(|a| a.len() == 3)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    let stopped = client
        .call_tool("transcription_stop", json!({ "session_id": session_id }))
        .await?;
    assert_eq!(stopped["isError"], json!(false));

    // Invalid filter arguments
    for bad_args in [
        json!({ "session_id": session_id, "start_ms": 2000, "end_ms": 1000 }),
        json!({ "session_id": session_id, "query": "" }),
        json!({ "session_id": session_id, "query": "   " }),
        json!({ "session_id": session_id, "format": "xml" }),
    ] {
        let err = client.call_tool("transcription_read", bad_args).await?;
        assert_eq!(err["isError"], json!(true));
        assert_eq!(err["structuredContent"]["code"], json!("INVALID_ARGUMENT"));
    }

    // Time-range filter on stopped session
    let range_res = client
        .call_tool(
            "transcription_read",
            json!({
                "session_id": session_id,
                "start_ms": 900,
                "end_ms": 1600
            }),
        )
        .await?;
    assert_eq!(range_res["isError"], json!(false));
    let range_segments = range_res["structuredContent"]["segments"]
        .as_array()
        .ok_or("missing segments")?;
    assert_eq!(range_segments.len(), 1);
    assert_eq!(range_segments[0]["text"], json!("Beta action items"));

    // Case-insensitive keyword search
    let query_res = client
        .call_tool(
            "transcription_read",
            json!({ "session_id": session_id, "query": "ALPHA" }),
        )
        .await?;
    assert_eq!(query_res["isError"], json!(false));
    let query_texts: Vec<&str> = query_res["structuredContent"]["segments"]
        .as_array()
        .ok_or("missing segments")?
        .iter()
        .filter_map(|s| s["text"].as_str())
        .collect();
    assert_eq!(query_texts, vec!["Alpha meeting notes", "Alpha follow up"]);

    // Compact text format
    let text_res = client
        .call_tool(
            "transcription_read",
            json!({
                "session_id": session_id,
                "query": "alpha",
                "format": "text"
            }),
        )
        .await?;
    assert_eq!(text_res["isError"], json!(false));
    assert_eq!(text_res["structuredContent"]["format"], json!("text"));
    assert_eq!(text_res["structuredContent"]["segments"], json!([]));
    let text = text_res["structuredContent"]["text"]
        .as_str()
        .ok_or("missing text")?;
    assert!(text.contains("[00:00:00] (system) Alpha meeting notes"));
    assert!(text.contains("[00:00:02] (system) Alpha follow up"));

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn transcription_delete_removes_stopped_session_and_rejects_active_or_unknown(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let model_path = dir.path().join(transcription::MODEL_FILENAME);
    std::fs::write(&model_path, b"mock-model-bytes")?;
    std::fs::write(
        transcription::resolve_vad_path_for_model(&model_path),
        b"mock-vad-bytes",
    )?;

    let capture = MockAudioCapture::new().with_batch(AudioSource::System, vec![0.5_f32; 160]);
    let mut transcriber = MockTranscriber::new();
    transcriber.push_response(Ok(vec![TranscribedChunk {
        start_ms: 0,
        end_ms: 500,
        text: "sensitive note".to_owned(),
    }]));

    let config = WorkerConfig {
        model_path,
        chunk_samples: 160,
        poll_interval: Duration::from_millis(10),
        ..WorkerConfig::default()
    };
    let handle = TranscriptionWorker::spawn(Box::new(capture), Box::new(transcriber), config)?;
    let server =
        McpServerHandle::bind_with_services(McpServerConfig::new(TEST_TOKEN), None, Some(handle))
            .await?;
    let mut client = McpTestClient::connect(&server).await?;

    let started = client
        .call_tool("transcription_start", json!({ "source": "system" }))
        .await?;
    assert_eq!(started["isError"], json!(false));
    let session_id = started["structuredContent"]["session_id"]
        .as_str()
        .ok_or("missing session_id")?
        .to_owned();

    // Cannot delete an active session
    let active_del = client
        .call_tool("transcription_delete", json!({ "session_id": session_id }))
        .await?;
    assert_eq!(active_del["isError"], json!(true));
    assert_eq!(
        active_del["structuredContent"]["code"],
        json!("INVALID_ARGUMENT")
    );

    let stopped = client
        .call_tool("transcription_stop", json!({ "session_id": session_id }))
        .await?;
    assert_eq!(stopped["isError"], json!(false));

    // Invalid args and unknown session
    for bad_args in [
        json!({}),
        json!({ "session_id": "  " }),
        json!({ "session_id": session_id, "extra": 1 }),
        json!({ "session_id": "tx-999" }),
    ] {
        let err = client.call_tool("transcription_delete", bad_args).await?;
        assert_eq!(err["isError"], json!(true));
        assert_eq!(err["structuredContent"]["code"], json!("INVALID_ARGUMENT"));
    }

    // Delete stopped session
    let deleted = client
        .call_tool("transcription_delete", json!({ "session_id": session_id }))
        .await?;
    assert_eq!(deleted["isError"], json!(false));
    assert_eq!(deleted["structuredContent"]["ok"], json!(true));
    assert_eq!(
        deleted["structuredContent"]["session_id"],
        json!(session_id)
    );

    // Deleted session is no longer readable or listed in recent_sessions
    let read_after = client
        .call_tool("transcription_read", json!({ "session_id": session_id }))
        .await?;
    assert_eq!(read_after["isError"], json!(true));
    assert_eq!(
        read_after["structuredContent"]["code"],
        json!("INVALID_ARGUMENT")
    );

    let status = client.call_tool("transcription_status", json!({})).await?;
    assert_eq!(status["structuredContent"]["recent_sessions"], json!([]));

    server.shutdown().await;
    Ok(())
}
