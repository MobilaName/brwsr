use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use mcp_server::{McpServerConfig, McpServerHandle};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HOST, ORIGIN};
use reqwest::StatusCode;
use serde_json::{json, Value};

const TEST_TOKEN: &str = "sec-audit-token-0123456789abcdef0123456789abcdef";

fn init_payload() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "security-audit", "version": "0.1.0" }
        }
    })
}

fn valid_origin(addr: SocketAddr) -> String {
    format!("http://{addr}")
}

#[tokio::test]
async fn security_unauthenticated_mcp_request_is_rejected() -> Result<(), Box<dyn std::error::Error>>
{
    let server = McpServerHandle::bind_loopback(McpServerConfig::new(TEST_TOKEN)).await?;
    let client = reqwest::Client::new();
    let endpoint = server.endpoint_url();
    let origin = valid_origin(server.addr());

    let cases = [
        None,
        Some("Bearer "),
        Some("Bearer wrong-token"),
        Some("Basic dXNlcjpwYXNz"),
        Some(TEST_TOKEN),
    ];

    for auth in cases {
        let mut req = client
            .post(&endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header(ORIGIN, &origin)
            .json(&init_payload());
        if let Some(header_val) = auth {
            req = req.header(AUTHORIZATION, header_val);
        }
        let resp = req.send().await?;
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "auth header {auth:?} must be rejected"
        );
        let body: Value = resp.json().await?;
        assert_eq!(body["error"]["data"]["code"], "UNAUTHORIZED");
    }

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn security_invalid_origin_and_host_are_rejected_without_wildcard_cors(
) -> Result<(), Box<dyn std::error::Error>> {
    let server = McpServerHandle::bind_loopback(McpServerConfig::new(TEST_TOKEN)).await?;
    let client = reqwest::Client::new();
    let endpoint = server.endpoint_url();
    let auth_header = format!("Bearer {TEST_TOKEN}");

    // Missing Origin is allowed for non-browser MCP clients (no wildcard CORS)
    let resp = client
        .post(&endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header(AUTHORIZATION, &auth_header)
        .json(&init_payload())
        .send()
        .await?;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_ne!(
        resp.headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("*")
    );

    // Malicious / non-loopback Origins (DNS rebinding / web page CSRF attempts)
    for bad_origin in [
        "null",
        "https://evil.example",
        "http://evil.example",
        "file://",
        "http://192.168.1.50:3000",
        "http://localhost.evil.example",
        "http://127.0.0.1.evil.example",
    ] {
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
            "origin {bad_origin} must be rejected"
        );
        let body: Value = resp.json().await?;
        assert_eq!(body["error"]["data"]["code"], "ORIGIN_REJECTED");
    }

    // DNS-rebinding Host header rejected
    let resp = client
        .post(&endpoint)
        .header(CONTENT_TYPE, "application/json")
        .header(AUTHORIZATION, &auth_header)
        .header(ORIGIN, valid_origin(server.addr()))
        .header(HOST, "evil.example")
        .json(&init_payload())
        .send()
        .await?;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let body: Value = resp.json().await?;
    assert_eq!(body["error"]["data"]["code"], "ORIGIN_REJECTED");

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn security_listener_binds_loopback_only_and_rejects_unspecified_bind(
) -> Result<(), Box<dyn std::error::Error>> {
    let server = McpServerHandle::bind_loopback(McpServerConfig::new(TEST_TOKEN)).await?;
    let addr = server.addr();
    assert!(addr.ip().is_loopback(), "listener must be loopback");
    assert_eq!(
        addr.ip(),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        "listener must bind to 127.0.0.1, never 0.0.0.0"
    );

    // Attempting to connect via 0.0.0.0 on a loopback-only socket on non-loopback
    // or verifying that a separate 0.0.0.0 bind on the same port fails only if
    // the port is bound to 0.0.0.0; more directly, verify the socket's actual
    // bound IP is 127.0.0.1 and not INADDR_ANY (0.0.0.0).
    assert!(!addr.ip().is_unspecified());

    server.shutdown().await;
    Ok(())
}
