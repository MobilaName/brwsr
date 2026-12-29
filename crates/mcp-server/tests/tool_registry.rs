use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, ORIGIN};
use reqwest::StatusCode;
use serde_json::{json, Value};

use mcp_server::{McpServerConfig, McpServerHandle};

const TEST_TOKEN: &str = "tool-registry-test-token";
const GOLDEN_TOOLS_JSON: &str = include_str!("fixtures/tools_list_golden.json");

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

#[tokio::test]
async fn tools_list_matches_committed_golden_schema() -> Result<(), Box<dyn std::error::Error>> {
    let server = McpServerHandle::bind_loopback(McpServerConfig::new(TEST_TOKEN)).await?;
    let endpoint = server.endpoint_url();
    let origin = format!("http://{}", server.addr());
    let client = reqwest::Client::new();

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "registry-test", "version": "0.1.0" }
        }
    });
    let (status, session_id, _) = post_mcp(&client, &endpoint, &origin, None, &init_req).await?;
    assert_eq!(status, StatusCode::OK);

    let notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    let (notif_status, _, _) =
        post_mcp(&client, &endpoint, &origin, session_id.as_deref(), &notif).await?;
    assert!(notif_status.is_success());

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
    let actual_tools = &list_json["result"]["tools"];
    let expected_tools: Value = serde_json::from_str(GOLDEN_TOOLS_JSON)?;

    assert_eq!(
        actual_tools.as_array().map(Vec::len),
        Some(34),
        "expected exactly 34 tools"
    );
    assert_eq!(
        actual_tools, &expected_tools,
        "tools/list output must match committed golden schema"
    );

    let names: Vec<&str> = actual_tools
        .as_array()
        .ok_or("tools must be an array")?
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(
        names.contains(&"page_find"),
        "page_find must be exposed in tools/list"
    );
    assert!(
        names.contains(&"page_act_batch"),
        "page_act_batch must be exposed in tools/list"
    );
    assert!(
        names.contains(&"page_downloads"),
        "page_downloads must be exposed in tools/list"
    );
    assert!(
        names.contains(&"page_upload_file"),
        "page_upload_file must be exposed in tools/list"
    );

    let future_tools = [
        "browser_profile_create",
        "browser_profile_switch",
        "page_evaluate",
    ];
    for future_tool in future_tools {
        assert!(
            !names.contains(&future_tool),
            "future tool {future_tool} must not be exposed in MVP"
        );
    }

    server.shutdown().await;
    Ok(())
}
