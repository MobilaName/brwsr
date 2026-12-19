use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use browser_domain::RequestLimits;
use mcp_server::{McpServerConfig, McpServerHandle, RateLimitConfig};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HOST, ORIGIN};
use reqwest::StatusCode;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const TEST_TOKEN: &str = "test-secret-token-0123456789abcdef";

fn valid_origin(addr: std::net::SocketAddr) -> String {
    format!("http://{addr}")
}

fn init_payload() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "security-test", "version": "0.1.0" }
        }
    })
}

#[tokio::test]
async fn unauthenticated_requests_return_unauthorized_and_bind_is_loopback(
) -> Result<(), Box<dyn std::error::Error>> {
    let server = McpServerHandle::bind_loopback(McpServerConfig::new(TEST_TOKEN)).await?;
    assert!(server.addr().ip().is_loopback());
    assert_eq!(server.addr().ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));

    let client = reqwest::Client::new();
    let endpoint = server.endpoint_url();
    let origin = valid_origin(server.addr());

    // Missing Authorization header
    let resp = client
        .post(&endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header(ORIGIN, &origin)
        .json(&init_payload())
        .send()
        .await?;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body: Value = resp.json().await?;
    assert_eq!(body["error"]["data"]["code"], "UNAUTHORIZED");

    // Wrong bearer token
    let resp = client
        .post(&endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header(ORIGIN, &origin)
        .header(AUTHORIZATION, "Bearer wrong-token")
        .json(&init_payload())
        .send()
        .await?;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body: Value = resp.json().await?;
    assert_eq!(body["error"]["data"]["code"], "UNAUTHORIZED");

    // Non-Bearer auth scheme
    let resp = client
        .post(&endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header(ORIGIN, &origin)
        .header(AUTHORIZATION, "Basic dXNlcjpwYXNz")
        .json(&init_payload())
        .send()
        .await?;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body: Value = resp.json().await?;
    assert_eq!(body["error"]["data"]["code"], "UNAUTHORIZED");

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn missing_or_invalid_origin_and_bad_host_are_rejected_without_wildcard_cors(
) -> Result<(), Box<dyn std::error::Error>> {
    let server = McpServerHandle::bind_loopback(McpServerConfig::new(TEST_TOKEN)).await?;
    let client = reqwest::Client::new();
    let endpoint = server.endpoint_url();
    let auth_header = format!("Bearer {TEST_TOKEN}");

    // 1. Missing Origin header -> ORIGIN_REJECTED
    let resp = client
        .post(&endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header(AUTHORIZATION, &auth_header)
        .json(&init_payload())
        .send()
        .await?;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_ne!(
        resp.headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("*")
    );
    let body: Value = resp.json().await?;
    assert_eq!(body["error"]["data"]["code"], "ORIGIN_REJECTED");

    // 2. Invalid Origin values -> ORIGIN_REJECTED
    let bad_origins = [
        "null",
        "https://evil.com",
        "file://",
        "http://192.168.1.10:3000",
        "http://localhost.evil.com",
        "http://127.0.0.1.evil.com",
        "http://127.0.0.1/path",
    ];
    for bad_origin in bad_origins {
        let resp = client
            .post(&endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header(AUTHORIZATION, &auth_header)
            .header(ORIGIN, bad_origin)
            .json(&init_payload())
            .send()
            .await?;
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "expected 403 for Origin={bad_origin}"
        );
        let body: Value = resp.json().await?;
        assert_eq!(
            body["error"]["data"]["code"], "ORIGIN_REJECTED",
            "expected ORIGIN_REJECTED for Origin={bad_origin}"
        );
    }

    // 3. Valid loopback Origins succeed and never emit wildcard CORS
    let port = server.addr().port();
    let good_origins = [
        "http://127.0.0.1".to_owned(),
        format!("http://127.0.0.1:{port}"),
        "http://localhost".to_owned(),
        format!("http://localhost:{port}"),
        format!("http://[::1]:{port}"),
    ];
    for good_origin in good_origins {
        let resp = client
            .post(&endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header(AUTHORIZATION, &auth_header)
            .header(ORIGIN, &good_origin)
            .header("accept", "application/json, text/event-stream")
            .json(&init_payload())
            .send()
            .await?;
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "expected 200 for Origin={good_origin}"
        );
        assert_ne!(
            resp.headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("*"),
            "must never emit wildcard CORS"
        );
    }

    // 4. Spoofed Host header -> ORIGIN_REJECTED
    for bad_host in ["evil.com", "192.168.1.5:8080", "localhost.evil.com"] {
        let resp = client
            .post(&endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header(AUTHORIZATION, &auth_header)
            .header(ORIGIN, valid_origin(server.addr()))
            .header(HOST, bad_host)
            .json(&init_payload())
            .send()
            .await?;
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "expected 403 for Host={bad_host}"
        );
        let body: Value = resp.json().await?;
        assert_eq!(body["error"]["data"]["code"], "ORIGIN_REJECTED");
    }

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn oversized_request_body_returns_resource_limit() -> Result<(), Box<dyn std::error::Error>> {
    let mut config = McpServerConfig::new(TEST_TOKEN);
    config.request_limits = RequestLimits::new(128, Duration::from_secs(5))?;
    let server = McpServerHandle::bind_loopback(config).await?;

    let client = reqwest::Client::new();
    let endpoint = server.endpoint_url();
    let origin = valid_origin(server.addr());
    let auth_header = format!("Bearer {TEST_TOKEN}");

    // 1. Standard request with Content-Length > 128
    let big_payload = "x".repeat(256);
    let resp = client
        .post(&endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header(AUTHORIZATION, &auth_header)
        .header(ORIGIN, &origin)
        .body(big_payload)
        .send()
        .await?;
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let body: Value = resp.json().await?;
    assert_eq!(body["error"]["data"]["code"], "RESOURCE_LIMIT");

    // 2. Chunked request (no Content-Length) > 128 bytes
    let mut stream = TcpStream::connect(server.addr()).await?;
    let chunk_body = "a".repeat(200);
    let raw_req = format!(
        "POST /mcp HTTP/1.1\r\n\
         Host: {}\r\n\
         Authorization: Bearer {TEST_TOKEN}\r\n\
         Origin: {origin}\r\n\
         Content-Type: application/json\r\n\
         Transfer-Encoding: chunked\r\n\
         Connection: close\r\n\
         \r\n\
         {:x}\r\n\
         {chunk_body}\r\n\
         0\r\n\
         \r\n",
        server.addr(),
        chunk_body.len()
    );
    stream.write_all(raw_req.as_bytes()).await?;
    let mut raw_resp = String::new();
    stream.read_to_string(&mut raw_resp).await?;
    assert!(
        raw_resp.starts_with("HTTP/1.1 413"),
        "expected 413 for chunked oversized body, got: {raw_resp}"
    );
    assert!(
        raw_resp.contains("RESOURCE_LIMIT"),
        "expected RESOURCE_LIMIT in body, got: {raw_resp}"
    );

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn oversized_response_returns_resource_limit() -> Result<(), Box<dyn std::error::Error>> {
    let mut config = McpServerConfig::new(TEST_TOKEN);
    config.max_response_bytes = 32;
    let server = McpServerHandle::bind_loopback(config).await?;

    let client = reqwest::Client::new();
    let resp = client
        .post(server.endpoint_url())
        .header(CONTENT_TYPE, "application/json")
        .header("accept", "application/json, text/event-stream")
        .header(AUTHORIZATION, format!("Bearer {TEST_TOKEN}"))
        .header(ORIGIN, valid_origin(server.addr()))
        .json(&init_payload())
        .send()
        .await?;

    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body: Value = resp.json().await?;
    assert_eq!(body["error"]["data"]["code"], "RESOURCE_LIMIT");

    server.shutdown().await;
    Ok(())
}

#[test]
fn server_config_debug_redacts_bearer_token() {
    let config = McpServerConfig::new(TEST_TOKEN);
    let debug_output = format!("{config:?}");
    assert!(
        !debug_output.contains(TEST_TOKEN),
        "Debug output must never expose bearer_token: {debug_output}"
    );
    assert!(
        debug_output.contains("[REDACTED]"),
        "Debug output should indicate redacted token: {debug_output}"
    );
}

#[tokio::test]
async fn batch_json_rpc_requests_cannot_bypass_rate_limit() -> Result<(), Box<dyn std::error::Error>>
{
    let mut config = McpServerConfig::new(TEST_TOKEN);
    config.expensive_op_rate_limit = RateLimitConfig {
        max_requests: 2,
        window: Duration::from_secs(10),
    };
    let server = McpServerHandle::bind_loopback(config).await?;

    let client = reqwest::Client::new();
    let endpoint = server.endpoint_url();
    let origin = valid_origin(server.addr());
    let auth_header = format!("Bearer {TEST_TOKEN}");

    let init_resp = client
        .post(&endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header("accept", "application/json, text/event-stream")
        .header(AUTHORIZATION, &auth_header)
        .header(ORIGIN, &origin)
        .json(&init_payload())
        .send()
        .await?;
    assert_eq!(init_resp.status(), StatusCode::OK);
    let session_id = init_resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .ok_or("missing mcp-session-id")?;

    // A single JSON-RPC batch containing 3 page_snapshot calls exceeds max_requests=2
    let batch_payload = json!([
        {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "page_snapshot", "arguments": {} }
        },
        {
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "page_snapshot", "arguments": {} }
        },
        {
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "page_snapshot", "arguments": {} }
        }
    ]);
    let resp = client
        .post(&endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header("accept", "application/json, text/event-stream")
        .header(AUTHORIZATION, &auth_header)
        .header(ORIGIN, &origin)
        .header("mcp-session-id", &session_id)
        .json(&batch_payload)
        .send()
        .await?;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    let body: Value = resp.json().await?;
    assert_eq!(body["error"]["data"]["code"], "RESOURCE_LIMIT");

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn rate_limit_applies_to_screenshot_and_snapshot_only(
) -> Result<(), Box<dyn std::error::Error>> {
    let mut config = McpServerConfig::new(TEST_TOKEN);
    config.expensive_op_rate_limit = RateLimitConfig {
        max_requests: 2,
        window: Duration::from_secs(10),
    };
    let server = McpServerHandle::bind_loopback(config).await?;

    let client = reqwest::Client::new();
    let endpoint = server.endpoint_url();
    let origin = valid_origin(server.addr());
    let auth_header = format!("Bearer {TEST_TOKEN}");

    // Initialize session first
    let init_resp = client
        .post(&endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header("accept", "application/json, text/event-stream")
        .header(AUTHORIZATION, &auth_header)
        .header(ORIGIN, &origin)
        .json(&init_payload())
        .send()
        .await?;
    assert_eq!(init_resp.status(), StatusCode::OK);
    let session_id = init_resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .ok_or("missing mcp-session-id")?;

    // First 2 page_snapshot calls pass the rate limiter
    for i in 1..=2 {
        let resp = client
            .post(&endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header("accept", "application/json, text/event-stream")
            .header(AUTHORIZATION, &auth_header)
            .header(ORIGIN, &origin)
            .header("mcp-session-id", &session_id)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": i + 10,
                "method": "tools/call",
                "params": { "name": "page_snapshot", "arguments": {} }
            }))
            .send()
            .await?;
        assert_ne!(
            resp.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "call {i} should not be rate limited"
        );
    }

    // 3rd page_snapshot call is rate limited -> 429 RESOURCE_LIMIT
    let resp = client
        .post(&endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header("accept", "application/json, text/event-stream")
        .header(AUTHORIZATION, &auth_header)
        .header(ORIGIN, &origin)
        .header("mcp-session-id", &session_id)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": { "name": "page_snapshot", "arguments": {} }
        }))
        .send()
        .await?;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    let body: Value = resp.json().await?;
    assert_eq!(body["error"]["data"]["code"], "RESOURCE_LIMIT");

    // 3rd page_screenshot call is also rate limited -> 429 RESOURCE_LIMIT
    for i in 1..=2 {
        let resp = client
            .post(&endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header("accept", "application/json, text/event-stream")
            .header(AUTHORIZATION, &auth_header)
            .header(ORIGIN, &origin)
            .header("mcp-session-id", &session_id)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": i + 20,
                "method": "tools/call",
                "params": { "name": "page_screenshot", "arguments": {} }
            }))
            .send()
            .await?;
        assert_ne!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    }
    let resp = client
        .post(&endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header("accept", "application/json, text/event-stream")
        .header(AUTHORIZATION, &auth_header)
        .header(ORIGIN, &origin)
        .header("mcp-session-id", &session_id)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 23,
            "method": "tools/call",
            "params": { "name": "page_screenshot", "arguments": {} }
        }))
        .send()
        .await?;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    let body: Value = resp.json().await?;
    assert_eq!(body["error"]["data"]["code"], "RESOURCE_LIMIT");

    // Non-expensive tools/list still succeeds
    let resp = client
        .post(&endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header("accept", "application/json, text/event-stream")
        .header(AUTHORIZATION, &auth_header)
        .header(ORIGIN, &origin)
        .header("mcp-session-id", &session_id)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 30,
            "method": "tools/list",
            "params": {}
        }))
        .send()
        .await?;
    assert_eq!(resp.status(), StatusCode::OK);

    server.shutdown().await;
    Ok(())
}
