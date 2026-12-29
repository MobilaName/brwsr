//! Shared host-side file upload policy enforcement and bridge payload preparation.

use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use browser_domain::{
    infer_mime_type, sanitize_filename, BrowserError, UploadApprover, UploadPolicy,
    MAX_UPLOAD_FILE_BYTES, MAX_UPLOAD_TOTAL_BYTES,
};
use page_bridge::{BridgeUploadFile, UploadFileRequest};

/// Authorizes `raw_paths` against `policy` (and optional human `approver`), reads each
/// file's bytes in Rust with strict read caps (preventing TOCTOU memory growth), and builds
/// a bridge-safe [`UploadFileRequest`] containing only sanitized basenames, inferred MIME
/// types, and base64-encoded contents.
///
/// Raw or canonical filesystem paths are never placed in the returned request or in errors.
pub fn prepare_upload_request(
    element_id: &str,
    raw_paths: &[String],
    policy: &UploadPolicy,
    approver: Option<&UploadApprover>,
) -> Result<UploadFileRequest, BrowserError> {
    if element_id.trim().is_empty() {
        return Err(BrowserError::InvalidArgument {
            message: "element_id must not be empty".to_owned(),
        });
    }
    let canonical_paths = policy.resolve_and_authorize(raw_paths, approver)?;
    let mut files = Vec::with_capacity(canonical_paths.len());
    let mut total_read: u64 = 0;
    for canon in &canonical_paths {
        let (file, bytes_read) = read_bridge_upload_file_bounded(
            canon,
            MAX_UPLOAD_FILE_BYTES,
            MAX_UPLOAD_TOTAL_BYTES.saturating_sub(total_read),
        )?;
        total_read = total_read.saturating_add(bytes_read);
        files.push(file);
    }
    let request = UploadFileRequest {
        element_id: element_id.to_owned(),
        files,
    };
    request.validate()?;
    Ok(request)
}

fn read_bridge_upload_file_bounded(
    canon: &Path,
    max_file_bytes: u64,
    remaining_total_bytes: u64,
) -> Result<(BridgeUploadFile, u64), BrowserError> {
    let raw_name = canon.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
        BrowserError::InvalidArgument {
            message: "upload file has an invalid filename".to_owned(),
        }
    })?;
    let name = sanitize_filename(raw_name);
    let mime_type = infer_mime_type(canon).to_owned();

    let file = File::open(canon).map_err(|_| BrowserError::EngineError {
        detail: "failed to open authorized upload file".to_owned(),
    })?;
    let cap = max_file_bytes.min(remaining_total_bytes);
    let mut bytes = Vec::new();
    file.take(cap.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| BrowserError::EngineError {
            detail: "failed to read authorized upload file".to_owned(),
        })?;

    let read_len = bytes.len() as u64;
    if read_len > max_file_bytes {
        return Err(BrowserError::ResourceLimit {
            limit: format!("upload file exceeds {MAX_UPLOAD_FILE_BYTES} bytes"),
        });
    }
    if read_len > remaining_total_bytes {
        return Err(BrowserError::ResourceLimit {
            limit: format!("combined upload exceeds {MAX_UPLOAD_TOTAL_BYTES} bytes"),
        });
    }

    Ok((
        BridgeUploadFile {
            name,
            mime_type,
            content_base64: STANDARD.encode(&bytes),
        },
        read_len,
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn prepare_upload_request_strips_directory_paths_and_encodes_bytes() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        fs::write(&file, b"hello upload").unwrap();

        let policy = UploadPolicy::allow_dirs(vec![dir.path().to_path_buf()]);
        let req =
            prepare_upload_request("b_1", &[file.to_string_lossy().into_owned()], &policy, None)
                .unwrap();

        assert_eq!(req.element_id, "b_1");
        assert_eq!(req.files.len(), 1);
        assert_eq!(req.files[0].name, "notes.txt");
        assert_eq!(req.files[0].mime_type, "text/plain");
        assert_eq!(
            req.files[0].content_base64,
            STANDARD.encode(b"hello upload")
        );
        assert!(!req.files[0].name.contains('/'));
        assert!(!req.files[0].name.contains('\\'));
    }

    #[test]
    fn bounded_reader_rejects_files_exceeding_per_file_or_remaining_total_cap() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("data.bin");
        fs::write(&file, vec![0xABu8; 32]).unwrap();

        let per_file_err = read_bridge_upload_file_bounded(&file, 16, 64).unwrap_err();
        assert_eq!(per_file_err.error_code(), "RESOURCE_LIMIT");

        let total_err = read_bridge_upload_file_bounded(&file, 64, 16).unwrap_err();
        assert_eq!(total_err.error_code(), "RESOURCE_LIMIT");

        let (ok_file, len) = read_bridge_upload_file_bounded(&file, 32, 32).unwrap();
        assert_eq!(len, 32);
        assert_eq!(ok_file.name, "data.bin");
    }
}
