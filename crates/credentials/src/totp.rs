//! RFC 6238 TOTP (HMAC-SHA1, 30 s step, 6 digits).

use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use zeroize::Zeroizing;

const STEP_SECS: u64 = 30;
const DIGITS_MOD: u32 = 1_000_000;

/// Errors produced while computing a TOTP code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TotpError {
    /// The shared secret is empty or not valid RFC 4648 base32.
    #[error("totp secret is not valid base32")]
    InvalidSecret,
}

/// RFC 6238 time-based one-time password generator.
pub struct Totp;

impl Totp {
    /// Computes the 6-digit code for `secret_base32` at `unix_time` (seconds).
    pub fn code(secret_base32: &str, unix_time: u64) -> Result<String, TotpError> {
        let key = decode_base32(secret_base32)?;
        let counter = (unix_time / STEP_SECS).to_be_bytes();
        let mut mac =
            <Hmac<Sha1> as KeyInit>::new_from_slice(&key).map_err(|_| TotpError::InvalidSecret)?;
        mac.update(&counter);
        let digest = mac.finalize().into_bytes();
        let offset = usize::from(digest[digest.len() - 1] & 0x0f);
        let truncated = u32::from_be_bytes([
            digest[offset] & 0x7f,
            digest[offset + 1],
            digest[offset + 2],
            digest[offset + 3],
        ]);
        Ok(format!("{:06}", truncated % DIGITS_MOD))
    }
}

/// Decodes RFC 4648 base32, ignoring case, spaces, hyphens and `=` padding.
fn decode_base32(input: &str) -> Result<Zeroizing<Vec<u8>>, TotpError> {
    let mut out = Zeroizing::new(Vec::new());
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for ch in input.chars().filter(|c| !matches!(c, ' ' | '-' | '=')) {
        let value = match ch.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u32 - 'A' as u32,
            c @ '2'..='7' => c as u32 - '2' as u32 + 26,
            _ => return Err(TotpError::InvalidSecret),
        };
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    if out.is_empty() {
        return Err(TotpError::InvalidSecret);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238 Appendix B secret "12345678901234567890" in base32; 6-digit
    // codes are the last six digits of the RFC's 8-digit vectors.
    const RFC_SECRET: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

    #[test]
    fn matches_rfc_6238_vectors() {
        for (time, expected) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(Totp::code(RFC_SECRET, time).unwrap(), expected, "t={time}");
        }
    }

    #[test]
    fn tolerates_lowercase_spaces_and_padding() {
        let messy = "gezd gnbv gy3t qojq gezd gnbv gy3t qojq====";
        assert_eq!(Totp::code(messy, 59).unwrap(), "287082");
    }

    #[test]
    fn rejects_invalid_base32() {
        assert_eq!(Totp::code("not*base32!", 59), Err(TotpError::InvalidSecret));
        assert_eq!(Totp::code("", 59), Err(TotpError::InvalidSecret));
    }
}
