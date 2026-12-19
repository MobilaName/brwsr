use app::lifecycle::{AppConfig, AppRuntime};
use browser_domain::UrlPolicy;
use browser_engine::MockEngine;
use serde_json::json;
use tempfile::tempdir;

use crate::support::McpTestClient;

const MALICIOUS_URLS: &[&str] = &[
    "javascript:alert(1)",
    "data:text/html,<script>alert(1)</script>",
    "file:///etc/passwd",
    "about:blank",
    "chrome://settings",
    "ftp://evil.example/payload",
    "ws://evil.example/socket",
    "agentbrowser://internal",
];

#[test]
fn security_url_policy_rejects_malicious_schemes() {
    let policy = UrlPolicy::default();
    for url in MALICIOUS_URLS {
        let err = policy
            .validate(url)
            .expect_err("malicious URL scheme must be rejected");
        assert_eq!(err.error_code(), "INVALID_ARGUMENT", "url: {url}");
    }
}

#[tokio::test]
async fn security_mcp_navigation_rejects_malicious_url_schemes(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempdir()?;
    {
        let db = persistence::Db::open(dir.path().join(app::lifecycle::DEFAULT_DB_FILENAME))?;
        let mut settings = db.settings().get()?;
        settings.mcp_port = None;
        db.settings().save(&settings)?;
    }
    let runtime = AppRuntime::boot_headless(AppConfig::new(dir.path()), MockEngine::new).await?;

    let (mut mcp, _) = McpTestClient::from_manifest_dir(dir.path())?;
    mcp.initialize().await?;

    let open_ok = mcp
        .call_tool("tabs_open", json!({ "url": "https://example.com" }))
        .await?;
    let tab_id = open_ok["result"]["structuredContent"]["tab_id"]
        .as_str()
        .expect("tab_id")
        .to_owned();

    for bad_url in MALICIOUS_URLS {
        let open_bad = mcp
            .call_tool("tabs_open", json!({ "url": bad_url }))
            .await?;
        assert_eq!(
            open_bad["result"]["isError"],
            json!(true),
            "tabs_open must reject {bad_url}"
        );
        assert_eq!(
            open_bad["result"]["structuredContent"]["code"],
            "INVALID_ARGUMENT"
        );

        let nav_bad = mcp
            .call_tool("page_navigate", json!({ "tab_id": tab_id, "url": bad_url }))
            .await?;
        assert_eq!(
            nav_bad["result"]["isError"],
            json!(true),
            "page_navigate must reject {bad_url}"
        );
        assert_eq!(
            nav_bad["result"]["structuredContent"]["code"],
            "INVALID_ARGUMENT"
        );
    }

    runtime.shutdown().await?;
    Ok(())
}
