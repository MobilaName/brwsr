//! Cryptographic primitives for the portable PIN-protected credential vault.
//!
//! Provides PIN complexity validation, Argon2id KEK derivation, CSPRNG DEK/salt/nonce
//! generation, and XChaCha20-Poly1305 AEAD key wrapping and secret encryption.

use argon2::{Algorithm, Argon2, Params, Version};
use browser_domain::BrowserError;
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    XChaCha20Poly1305, XNonce,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// Errors from vault cryptographic operations. Messages never contain PINs or key material.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VaultCryptoError {
    /// The supplied PIN does not meet complexity requirements.
    #[error("{message}")]
    InvalidPin {
        /// Human-readable reason the PIN was rejected.
        message: String,
    },
    /// Argon2id key derivation failed.
    #[error("vault key derivation failed")]
    KdfFailed,
    /// AEAD encryption failed.
    #[error("vault encryption failed")]
    EncryptFailed,
    /// AEAD decryption or authentication failed (wrong PIN or tampered data).
    #[error("vault decryption failed")]
    DecryptFailed,
    /// The OS random number generator failed.
    #[error("os randomness unavailable")]
    RandomUnavailable,
}

impl From<VaultCryptoError> for BrowserError {
    fn from(err: VaultCryptoError) -> Self {
        match err {
            VaultCryptoError::InvalidPin { message } => BrowserError::InvalidArgument { message },
            other => BrowserError::EngineError {
                detail: other.to_string(),
            },
        }
    }
}

/// Argon2id KDF parameters stored in the vault envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultKdfParams {
    /// Memory cost in KiB (default: 65536 = 64 MiB).
    pub m_cost: u32,
    /// Time cost / iterations (default: 3).
    pub t_cost: u32,
    /// Parallelism / lanes (default: 1).
    pub p_cost: u32,
}

impl Default for VaultKdfParams {
    fn default() -> Self {
        Self {
            m_cost: 65_536,
            t_cost: 3,
            p_cost: 1,
        }
    }
}

const MIN_PIN_LEN: usize = 6;
const MAX_PIN_LEN: usize = 128;
const MIN_CHAR_CLASSES: usize = 3;
const TRIVIAL_RUN_LEN: usize = 4;

fn invalid_pin(message: impl Into<String>) -> VaultCryptoError {
    VaultCryptoError::InvalidPin {
        message: message.into(),
    }
}

/// Validates PIN complexity before initializing or changing a vault PIN.
///
/// Rules:
/// - 6 to 128 characters (no control characters)
/// - At least 3 of 4 character classes (uppercase, lowercase, digit, symbol)
/// - No trivial repeated or sequential runs of 4 or more characters
pub fn validate_pin(pin: &str) -> Result<(), VaultCryptoError> {
    let chars: Vec<char> = pin.chars().collect();
    if chars.len() < MIN_PIN_LEN || chars.len() > MAX_PIN_LEN {
        return Err(invalid_pin(format!(
            "PIN must be between {MIN_PIN_LEN} and {MAX_PIN_LEN} characters"
        )));
    }
    if chars.iter().any(|c| c.is_control()) {
        return Err(invalid_pin("PIN must not contain control characters"));
    }

    let classes = [
        chars.iter().any(|c| c.is_uppercase()),
        chars.iter().any(|c| c.is_lowercase()),
        chars.iter().any(|c| c.is_numeric()),
        chars
            .iter()
            .any(|c| !c.is_alphanumeric() && !c.is_control()),
    ]
    .into_iter()
    .filter(|&present| present)
    .count();

    if classes < MIN_CHAR_CLASSES {
        return Err(invalid_pin(
            "PIN must include at least 3 of 4 character classes (uppercase, lowercase, digit, symbol)",
        ));
    }

    if has_trivial_run(&chars) {
        return Err(invalid_pin(
            "PIN must not contain trivial repeated or sequential patterns",
        ));
    }

    Ok(())
}

fn random_bytes<const N: usize>() -> Result<[u8; N], VaultCryptoError> {
    let mut buf = [0u8; N];
    getrandom::fill(&mut buf).map_err(|_| VaultCryptoError::RandomUnavailable)?;
    Ok(buf)
}

/// Generates a 16-byte CSPRNG salt for Argon2id.
pub fn generate_salt() -> Result<[u8; 16], VaultCryptoError> {
    random_bytes::<16>()
}

/// Generates a 24-byte CSPRNG nonce for XChaCha20-Poly1305.
pub fn generate_nonce() -> Result<[u8; 24], VaultCryptoError> {
    random_bytes::<24>()
}

/// Generates a 32-byte CSPRNG Data Encryption Key (DEK).
pub fn generate_dek() -> Result<Zeroizing<[u8; 32]>, VaultCryptoError> {
    Ok(Zeroizing::new(random_bytes::<32>()?))
}

/// Derives a 32-byte Key Encryption Key (KEK) from `pin` and `salt` using Argon2id.
pub fn derive_kek(
    pin: &str,
    salt: &[u8; 16],
    params: VaultKdfParams,
) -> Result<Zeroizing<[u8; 32]>, VaultCryptoError> {
    let argon_params = Params::new(params.m_cost, params.t_cost, params.p_cost, Some(32))
        .map_err(|_| VaultCryptoError::KdfFailed)?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, argon_params);
    let mut out = Zeroizing::new([0u8; 32]);
    argon2
        .hash_password_into(pin.as_bytes(), salt, out.as_mut())
        .map_err(|_| VaultCryptoError::KdfFailed)?;
    Ok(out)
}

fn aead_encrypt(
    key: &[u8; 32],
    nonce: &[u8; 24],
    msg: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, VaultCryptoError> {
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .encrypt(XNonce::from_slice(nonce), Payload { msg, aad })
        .map_err(|_| VaultCryptoError::EncryptFailed)
}

fn aead_decrypt(
    key: &[u8; 32],
    nonce: &[u8; 24],
    msg: &[u8],
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, VaultCryptoError> {
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .decrypt(XNonce::from_slice(nonce), Payload { msg, aad })
        .map(Zeroizing::new)
        .map_err(|_| VaultCryptoError::DecryptFailed)
}

/// Wraps a 32-byte DEK using `kek` and `nonce` with XChaCha20-Poly1305.
pub fn wrap_dek(
    kek: &[u8; 32],
    dek: &[u8; 32],
    nonce: &[u8; 24],
) -> Result<Vec<u8>, VaultCryptoError> {
    aead_encrypt(kek, nonce, dek.as_slice(), &[])
}

/// Unwraps a wrapped DEK using `kek` and `nonce` with XChaCha20-Poly1305.
pub fn unwrap_dek(
    kek: &[u8; 32],
    wrapped: &[u8],
    nonce: &[u8; 24],
) -> Result<Zeroizing<[u8; 32]>, VaultCryptoError> {
    let plain = aead_decrypt(kek, nonce, wrapped, &[])?;
    let dek_bytes: [u8; 32] = plain
        .as_slice()
        .try_into()
        .map_err(|_| VaultCryptoError::DecryptFailed)?;
    Ok(Zeroizing::new(dek_bytes))
}

/// Encrypts `plaintext` with `dek`, `nonce`, and associated data `aad` using XChaCha20-Poly1305.
pub fn encrypt_secrets(
    dek: &[u8; 32],
    nonce: &[u8; 24],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, VaultCryptoError> {
    aead_encrypt(dek, nonce, plaintext, aad)
}

/// Decrypts `ciphertext` with `dek`, `nonce`, and associated data `aad` using XChaCha20-Poly1305.
pub fn decrypt_secrets(
    dek: &[u8; 32],
    nonce: &[u8; 24],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, VaultCryptoError> {
    aead_decrypt(dek, nonce, ciphertext, aad)
}

fn has_trivial_run(chars: &[char]) -> bool {
    if chars.len() < TRIVIAL_RUN_LEN {
        return false;
    }
    chars.windows(TRIVIAL_RUN_LEN).any(|w| {
        let same = w.windows(2).all(|p| p[0] == p[1]);
        let asc = w.windows(2).all(|p| (p[1] as i64) - (p[0] as i64) == 1);
        let desc = w.windows(2).all(|p| (p[0] as i64) - (p[1] as i64) == 1);
        same || asc || desc
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_pin_accepts_complex_pins_and_rejects_weak_pins() {
        let max_valid = format!("A1!{}", "x9Y#".repeat(31)) + "z"; // 3 + 124 + 1 = 128 chars
        assert_eq!(max_valid.chars().count(), 128);
        for valid in ["A1!b2@", "A1b2c3", "MyVault#2026", max_valid.as_str()] {
            assert!(validate_pin(valid).is_ok(), "expected valid PIN: {valid}");
        }

        let too_long = format!("{max_valid}q");
        assert_eq!(too_long.chars().count(), 129);
        for weak in [
            "A1!b2",           // 5 chars (< 6)
            too_long.as_str(), // 129 chars (> 128)
            "123456",          // 1 class + sequence
            "aaaaaa",          // 1 class + repeat
            "abc12",           // 5 chars + 2 classes
            "password",        // 1 class
            "abcdef12",        // 2 classes (lower + digit)
            "12345678",        // 1 class + sequence
            "abcdef",          // 1 class + sequence
            "654321",          // 1 class + descending
            "A1!aaaa",         // 4+ repeated chars despite 3 classes
            "A1!1234",         // 4+ ascending chars despite 3 classes
            "A1!4321",         // 4+ descending chars despite 3 classes
            "A1!b2\n",         // control char
        ] {
            let err = validate_pin(weak).unwrap_err();
            assert!(
                matches!(err, VaultCryptoError::InvalidPin { .. }),
                "expected InvalidPin for {weak:?}"
            );
            let browser_err: BrowserError = err.into();
            assert_eq!(browser_err.error_code(), "INVALID_ARGUMENT");
        }
    }

    #[test]
    fn default_kdf_params_match_owasp_baseline_and_csprng_outputs_differ() {
        let params = VaultKdfParams::default();
        assert_eq!(params.m_cost, 65_536);
        assert_eq!(params.t_cost, 3);
        assert_eq!(params.p_cost, 1);

        let salt_a = generate_salt().unwrap();
        let salt_b = generate_salt().unwrap();
        assert_ne!(salt_a, salt_b);

        let nonce_a = generate_nonce().unwrap();
        let nonce_b = generate_nonce().unwrap();
        assert_ne!(nonce_a, nonce_b);

        let dek_a = generate_dek().unwrap();
        let dek_b = generate_dek().unwrap();
        assert_ne!(*dek_a, *dek_b);

        let kek = derive_kek("MyVault#2026", &salt_a, params).unwrap();
        assert_ne!(*kek, [0u8; 32]);
    }

    #[test]
    fn kdf_and_dek_wrap_round_trip_and_reject_wrong_pin_or_tampering() {
        let fast_params = VaultKdfParams {
            m_cost: 1024,
            t_cost: 1,
            p_cost: 1,
        };
        let salt = generate_salt().unwrap();
        let nonce = generate_nonce().unwrap();
        let dek = generate_dek().unwrap();

        let kek = derive_kek("MyVault#2026", &salt, fast_params).unwrap();
        let kek_again = derive_kek("MyVault#2026", &salt, fast_params).unwrap();
        assert_eq!(*kek, *kek_again);

        let wrong_kek = derive_kek("OtherVault#2026", &salt, fast_params).unwrap();
        assert_ne!(*kek, *wrong_kek);

        let wrapped = wrap_dek(&kek, &dek, &nonce).unwrap();
        let unwrapped = unwrap_dek(&kek, &wrapped, &nonce).unwrap();
        assert_eq!(*unwrapped, *dek);

        assert_eq!(
            unwrap_dek(&wrong_kek, &wrapped, &nonce).unwrap_err(),
            VaultCryptoError::DecryptFailed
        );

        let mut tampered = wrapped.clone();
        tampered[0] ^= 0xff;
        assert_eq!(
            unwrap_dek(&kek, &tampered, &nonce).unwrap_err(),
            VaultCryptoError::DecryptFailed
        );
    }

    #[test]
    fn secrets_aead_round_trips_and_rejects_tampered_aad_or_ciphertext() {
        let dek = generate_dek().unwrap();
        let nonce = generate_nonce().unwrap();
        let plaintext = b"{\"cred_1\":{\"password\":\"s3cr3t\"}}";
        let aad = b"vault:v1:metadata-hash";

        let ciphertext = encrypt_secrets(&dek, &nonce, plaintext, aad).unwrap();
        let decrypted = decrypt_secrets(&dek, &nonce, &ciphertext, aad).unwrap();
        assert_eq!(decrypted.as_slice(), plaintext);

        // Tampered AAD must fail authentication.
        assert_eq!(
            decrypt_secrets(&dek, &nonce, &ciphertext, b"vault:v1:tampered").unwrap_err(),
            VaultCryptoError::DecryptFailed
        );

        // Tampered ciphertext must fail authentication.
        let mut bad_ct = ciphertext.clone();
        bad_ct[0] ^= 0x01;
        assert_eq!(
            decrypt_secrets(&dek, &nonce, &bad_ct, aad).unwrap_err(),
            VaultCryptoError::DecryptFailed
        );

        // Wrong DEK must fail authentication.
        let other_dek = generate_dek().unwrap();
        assert_eq!(
            decrypt_secrets(&other_dek, &nonce, &ciphertext, aad).unwrap_err(),
            VaultCryptoError::DecryptFailed
        );
    }
}
