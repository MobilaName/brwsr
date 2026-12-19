use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, ORIGIN};
use reqwest::StatusCode;
use serde_json::{json, Value};

use mcp_server::{McpServerConfig, McpServerHandle};

const TEST_TOKEN: &str = "skills-test-token";
const EXPECTED_SKILL_URI: &str = "skill://agent-browser/SKILL.md";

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
async fn skills_and_resources_serve_builtin_agent_browser_skill(
) -> Result<(), Box<dyn std::error::Error>> {
    let server = McpServerHandle::bind_loopback(McpServerConfig::new(TEST_TOKEN)).await?;
    let endpoint = server.endpoint_url();
    let origin = format!("http://{}", server.addr());
    let client = reqwest::Client::new();

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "skills-test", "version": "0.1.0" }
        }
    });
    let (status, session_id, init_body) =
        post_mcp(&client, &endpoint, &origin, None, &init_req).await?;
    assert_eq!(status, StatusCode::OK);
    let init_json = init_body.ok_or("initialize returned empty body")?;
    assert!(
        init_json["result"]["capabilities"]["resources"].is_object(),
        "resources capability must be advertised: {init_json}"
    );
    assert!(
        init_json["result"]["capabilities"]["extensions"]["io.modelcontextprotocol/skills"]
            .is_object(),
        "skills extension capability must be advertised: {init_json}"
    );

    let notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    let (notif_status, _, _) =
        post_mcp(&client, &endpoint, &origin, session_id.as_deref(), &notif).await?;
    assert!(notif_status.is_success());

    // 1. skills/list
    let list_skills_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "skills/list",
        "params": {}
    });
    let (list_status, _, list_body) = post_mcp(
        &client,
        &endpoint,
        &origin,
        session_id.as_deref(),
        &list_skills_req,
    )
    .await?;
    assert_eq!(list_status, StatusCode::OK);
    let list_json = list_body.ok_or("skills/list returned empty body")?;
    let skills = list_json["result"]["skills"]
        .as_array()
        .ok_or("skills/list missing skills array")?;
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0]["uri"], EXPECTED_SKILL_URI);
    assert_eq!(skills[0]["frontmatter"]["name"], "agent-browser");

    // 2. skills/get
    let get_skill_req = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "skills/get",
        "params": { "uri": EXPECTED_SKILL_URI }
    });
    let (get_status, _, get_body) = post_mcp(
        &client,
        &endpoint,
        &origin,
        session_id.as_deref(),
        &get_skill_req,
    )
    .await?;
    assert_eq!(get_status, StatusCode::OK);
    let get_json = get_body.ok_or("skills/get returned empty body")?;
    assert_eq!(get_json["result"]["skill"]["uri"], EXPECTED_SKILL_URI);
    let expected_size = get_json["result"]["skill"]["resources"][0]["size"]
        .as_u64()
        .ok_or("skill resource missing size")?;
    let digest = get_json["result"]["skill"]["resources"][0]["digest"]
        .as_str()
        .ok_or("skill resource missing digest")?;
    assert!(digest.starts_with("sha256:"), "unexpected digest: {digest}");

    // 3. skills/get unknown returns -32602
    let unknown_skill_req = json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "skills/get",
        "params": { "uri": "skill://nonexistent/SKILL.md" }
    });
    let (_, _, unknown_body) = post_mcp(
        &client,
        &endpoint,
        &origin,
        session_id.as_deref(),
        &unknown_skill_req,
    )
    .await?;
    let unknown_json = unknown_body.ok_or("unknown skills/get returned empty body")?;
    assert_eq!(unknown_json["error"]["code"], -32602);

    // 4. resources/list
    let list_resources_req = json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "resources/list",
        "params": {}
    });
    let (_, _, res_list_body) = post_mcp(
        &client,
        &endpoint,
        &origin,
        session_id.as_deref(),
        &list_resources_req,
    )
    .await?;
    let res_list_json = res_list_body.ok_or("resources/list returned empty body")?;
    let resources = res_list_json["result"]["resources"]
        .as_array()
        .ok_or("resources/list missing resources array")?;
    assert_eq!(resources.len(), 1);
    assert_eq!(resources[0]["uri"], EXPECTED_SKILL_URI);

    // 5. resources/read
    let read_resource_req = json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "resources/read",
        "params": { "uri": EXPECTED_SKILL_URI }
    });
    let (_, _, read_body) = post_mcp(
        &client,
        &endpoint,
        &origin,
        session_id.as_deref(),
        &read_resource_req,
    )
    .await?;
    let read_json = read_body.ok_or("resources/read returned empty body")?;
    let contents = read_json["result"]["contents"]
        .as_array()
        .ok_or("resources/read missing contents")?;
    assert_eq!(contents.len(), 1);
    let text = contents[0]["text"]
        .as_str()
        .ok_or("resources/read missing text")?;
    assert_eq!(text.len() as u64, expected_size);
    assert!(text.contains("page_snapshot"));

    // 6. resources/read unknown returns -32002 (ResourceNotFound)
    let unknown_resource_req = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "resources/read",
        "params": { "uri": "skill://nonexistent/SKILL.md" }
    });
    let (_, _, unknown_res_body) = post_mcp(
        &client,
        &endpoint,
        &origin,
        session_id.as_deref(),
        &unknown_resource_req,
    )
    .await?;
    let unknown_res_json = unknown_res_body.ok_or("unknown resources/read returned empty body")?;
    assert_eq!(unknown_res_json["error"]["code"], -32002);

    server.shutdown().await;
    Ok(())
}
