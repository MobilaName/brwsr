use mcp_server::{McpServerConfig, McpServerHandle};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, ORIGIN};
use reqwest::StatusCode;
use serde_json::{json, Value};

const SPIKE_TOKEN: &str = "spike-test-token";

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
        .header(AUTHORIZATION, format!("Bearer {SPIKE_TOKEN}"))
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

#[tokio::test]
async fn initialize_and_tools_list_round_trip_over_http() -> Result<(), Box<dyn std::error::Error>>
{
    let server = McpServerHandle::bind_loopback(McpServerConfig::new(SPIKE_TOKEN)).await?;

    let addr = server.addr();
    assert!(addr.ip().is_loopback(), "must bind to loopback only");
    assert_ne!(addr.port(), 0, "ephemeral port must be assigned");

    let endpoint = server.endpoint_url();
    let origin = format!("http://{addr}");
    let client = reqwest::Client::new();

    // 1. initialize
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": {
                "name": "mcp-spike-test",
                "version": "0.1.0"
            }
        }
    });
    let (init_status, session_id, init_body) =
        post_mcp(&client, &endpoint, &origin, None, &init_req).await?;
    assert_eq!(init_status, StatusCode::OK);
    let init_json = init_body.ok_or("initialize returned empty body")?;
    assert_eq!(init_json["jsonrpc"], "2.0");
    assert_eq!(init_json["id"], 1);
    assert_eq!(init_json["result"]["serverInfo"]["name"], "agent-browser");
    assert!(
        init_json["result"]["capabilities"]["tools"].is_object(),
        "tools capability must be advertised: {init_json}"
    );
    assert!(
        init_json["result"]["protocolVersion"].is_string(),
        "protocolVersion must be returned: {init_json}"
    );

    // 2. notifications/initialized
    let initialized_notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    let (notif_status, _, _) = post_mcp(
        &client,
        &endpoint,
        &origin,
        session_id.as_deref(),
        &initialized_notif,
    )
    .await?;
    assert!(
        notif_status.is_success(),
        "expected 2xx for initialized notification, got {notif_status}"
    );

    // 3. tools/list
    let list_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {}
    });
    let (list_status, _, list_body) = post_mcp(
        &client,
        &endpoint,
        &origin,
        session_id.as_deref(),
        &list_req,
    )
    .await?;
    assert_eq!(list_status, StatusCode::OK);
    let list_json = list_body.ok_or("tools/list returned empty body")?;
    assert_eq!(list_json["jsonrpc"], "2.0");
    assert_eq!(list_json["id"], 2);
    let tools = list_json["result"]["tools"]
        .as_array()
        .ok_or("tools must be an array")?;
    assert!(
        tools.iter().any(|t| t["name"] == "browser_status"),
        "expected browser_status tool in tools/list, got: {list_json}"
    );

    server.shutdown().await;
    Ok(())
}
