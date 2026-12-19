#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use persistence::{Db, McpEndpointMetadata, PersistenceError, PortPolicy};
use tempfile::tempdir;

#[test]
fn fresh_database_returns_default_mcp_endpoint() {
    let db = Db::open_in_memory().unwrap();

    let endpoint = db.mcp_endpoint().get().unwrap();

    assert_eq!(endpoint, McpEndpointMetadata::default());
    assert!(endpoint.enabled);
    assert_eq!(endpoint.port_policy, PortPolicy::Ephemeral);
    assert_eq!(endpoint.token_file, None);
}

#[test]
fn saved_mcp_endpoint_persists_across_database_reopen() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("mcp.sqlite");

    let custom = McpEndpointMetadata {
        enabled: false,
        port_policy: PortPolicy::Fixed(43127),
        token_file: Some(PathBuf::from("/tmp/agent-browser/mcp-token")),
    };

    {
        let db = Db::open(&db_path).unwrap();
        db.mcp_endpoint().save(&custom).unwrap();
    }

    let reopened = Db::open(&db_path).unwrap();
    let loaded = reopened.mcp_endpoint().get().unwrap();
    assert_eq!(loaded, custom);
}

#[test]
fn save_rejects_fixed_port_zero() {
    let db = Db::open_in_memory().unwrap();
    let invalid = McpEndpointMetadata {
        port_policy: PortPolicy::Fixed(0),
        ..McpEndpointMetadata::default()
    };

    let err = db.mcp_endpoint().save(&invalid).unwrap_err();
    assert!(matches!(
        err,
        PersistenceError::InvalidMcpEndpoint {
            field: "port_policy",
            ..
        }
    ));
}

#[test]
fn reset_restores_default_mcp_endpoint() {
    let db = Db::open_in_memory().unwrap();
    let custom = McpEndpointMetadata {
        enabled: false,
        port_policy: PortPolicy::Fixed(8765),
        token_file: Some(PathBuf::from("/tmp/mcp-token")),
    };
    db.mcp_endpoint().save(&custom).unwrap();

    let reset = db.mcp_endpoint().reset().unwrap();

    assert_eq!(reset, McpEndpointMetadata::default());
    assert_eq!(
        db.mcp_endpoint().get().unwrap(),
        McpEndpointMetadata::default()
    );
}
