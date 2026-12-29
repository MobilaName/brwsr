//! Native WebView permission policy for `wry::WebViewBuilder::with_permission_handler`.

use wry::{PermissionKind, PermissionResponse};

pub(crate) fn permission_policy(kind: PermissionKind) -> PermissionResponse {
    match kind {
        PermissionKind::ClipboardRead => PermissionResponse::Deny,
        _ => PermissionResponse::Default,
    }
}

#[cfg(test)]
mod tests {
    use super::permission_policy;
    use wry::{PermissionKind, PermissionResponse};

    #[test]
    fn permission_policy_denies_clipboard_read() {
        assert_eq!(
            permission_policy(PermissionKind::ClipboardRead),
            PermissionResponse::Deny
        );
    }

    #[test]
    fn permission_policy_uses_default_for_media_and_other_permissions() {
        let default_kinds = [
            PermissionKind::Camera,
            PermissionKind::Microphone,
            PermissionKind::DisplayCapture,
            PermissionKind::Geolocation,
            PermissionKind::Notifications,
            PermissionKind::Midi,
            PermissionKind::Sensors,
            PermissionKind::MediaKeySystemAccess,
            PermissionKind::LocalFonts,
            PermissionKind::WindowManagement,
            PermissionKind::PointerLock,
            PermissionKind::AutomaticDownloads,
            PermissionKind::FileSystemAccess,
            PermissionKind::Autoplay,
            PermissionKind::Other,
        ];

        for kind in default_kinds {
            assert_eq!(
                permission_policy(kind),
                PermissionResponse::Default,
                "expected Default for {kind}"
            );
            assert_ne!(
                permission_policy(kind),
                PermissionResponse::Allow,
                "must never auto-grant {kind}"
            );
        }
    }
}
