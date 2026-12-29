use std::fs;

use browser_domain::UploadPolicy;
use browser_engine::{prepare_upload_request, BrowserEngine, MockEngine};
use page_bridge::{BridgeMessage, BridgeUploadFile, UploadFileRequest, BRIDGE_PROTOCOL_VERSION};
use tempfile::tempdir;

#[test]
fn security_upload_policy_fails_closed_and_blocks_traversal_and_symlinks() {
    let root = tempdir().unwrap();
    let allowed = root.path().join("approved_uploads");
    fs::create_dir(&allowed).unwrap();

    let safe_file = allowed.join("ok.txt");
    let outside_file = root.path().join("vault_secret.txt");
    fs::write(&safe_file, b"allowed-content").unwrap();
    fs::write(&outside_file, b"TOP_SECRET_FILE_CONTENTS").unwrap();

    // 1. Default policy denies everything without leaking filesystem paths
    let default_err = UploadPolicy::default()
        .resolve_and_authorize(&[safe_file.to_string_lossy().into_owned()], None)
        .unwrap_err();
    assert_eq!(default_err.error_code(), "PERMISSION_DENIED");
    assert!(!default_err.to_string().contains("ok.txt"));

    // 2. Traversal escaping allowed directory is rejected without leaking path
    let policy = UploadPolicy::allow_dirs(vec![allowed.clone()]);
    let traversal = allowed.join("..").join("vault_secret.txt");
    let trav_err = policy
        .resolve_and_authorize(&[traversal.to_string_lossy().into_owned()], None)
        .unwrap_err();
    assert_eq!(trav_err.error_code(), "PERMISSION_DENIED");
    assert!(!trav_err.to_string().contains("vault_secret.txt"));

    // 3. Symlink escaping allowed directory is rejected without leaking target
    #[cfg(unix)]
    {
        let link = allowed.join("innocent_name.txt");
        std::os::unix::fs::symlink(&outside_file, &link).unwrap();
        let sym_err = policy
            .resolve_and_authorize(&[link.to_string_lossy().into_owned()], None)
            .unwrap_err();
        assert_eq!(sym_err.error_code(), "PERMISSION_DENIED");
        assert!(!sym_err.to_string().contains("vault_secret.txt"));
        assert!(!sym_err.to_string().contains("innocent_name.txt"));
    }
}

#[test]
fn security_upload_bridge_payload_never_exposes_paths_or_logs_contents() {
    let root = tempdir().unwrap();
    let nested = root.path().join("private_dir").join("sub");
    fs::create_dir_all(&nested).unwrap();
    let file = nested.join("contract.txt");
    let secret_body = "CONFIDENTIAL_UPLOAD_PAYLOAD_999";
    fs::write(&file, secret_body.as_bytes()).unwrap();

    let policy = UploadPolicy::allow_dirs(vec![root.path().to_path_buf()]);
    let req = prepare_upload_request(
        "b_file",
        &[file.to_string_lossy().into_owned()],
        &policy,
        None,
    )
    .unwrap();

    // Bridge payload contains only basename, never parent directory paths
    assert_eq!(req.files.len(), 1);
    assert_eq!(req.files[0].name, "contract.txt");
    let serialized = serde_json::to_string(&req).unwrap();
    assert!(!serialized.contains("private_dir"));

    // Debug representation redacts base64 content
    let debug_str = format!("{req:?}");
    assert!(!debug_str.contains(&req.files[0].content_base64));
    assert!(debug_str.contains("<redacted>"));

    // Bridge schema rejects raw path smuggling into upload_file op
    let smuggled = format!(
        r#"{{"version":{BRIDGE_PROTOCOL_VERSION},"payload":{{"kind":"request","request_id":"r_up","revision":1,"op":{{"op":"upload_file","element_id":"b_1","paths":["/etc/passwd"]}}}}}}"#
    );
    assert!(BridgeMessage::from_json(&smuggled).is_err());

    // UploadFileRequest validation rejects path separators in bridge filenames
    let bad_req = UploadFileRequest {
        element_id: "b_1".to_owned(),
        files: vec![BridgeUploadFile {
            name: "../../etc/passwd".to_owned(),
            mime_type: "text/plain".to_owned(),
            content_base64: "YQ==".to_owned(),
        }],
    };
    assert!(bad_req.validate().is_err());

    // MockEngine defaults to UploadPolicy::deny()
    let mut engine = MockEngine::new();
    let tab = engine.create_tab(None).unwrap();
    let denied = engine
        .upload_files(tab.tab_id, "b_1", &[file.to_string_lossy().into_owned()])
        .unwrap_err();
    assert_eq!(denied.error_code(), "PERMISSION_DENIED");
}
