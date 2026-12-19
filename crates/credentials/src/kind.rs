//! Agent-facing credential field kinds.

use serde::{Deserialize, Serialize};

/// Which credential field `credential_fill` should type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CredentialKind {
    /// The login name (an email goes here if the site uses email as login).
    Username,
    /// The account password.
    Password,
    /// The current TOTP code.
    Otp,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_lowercase_and_rejects_unknown() {
        assert_eq!(
            serde_json::to_string(&CredentialKind::Otp).unwrap(),
            "\"otp\""
        );
        assert_eq!(
            serde_json::from_str::<CredentialKind>("\"username\"").unwrap(),
            CredentialKind::Username
        );
        assert!(serde_json::from_str::<CredentialKind>("\"Password\"").is_err());
        assert!(serde_json::from_str::<CredentialKind>("\"pin\"").is_err());
    }
}
