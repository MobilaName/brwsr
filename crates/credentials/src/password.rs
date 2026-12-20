//! CSPRNG password generation.

use crate::secret::SecretValue;

const LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
const UPPER: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS: &[u8] = b"0123456789";
const SYMBOLS: &[u8] = b"!@#$%^&*-_=+?";
const LENGTH: usize = 24;

/// Errors from password generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PasswordError {
    /// The OS random number generator failed.
    #[error("os randomness unavailable")]
    RandomUnavailable,
}

/// Generates a 24-character password containing lower, upper, digit and
/// symbol characters, using the OS CSPRNG (unbiased selection and shuffle).
pub fn generate_password() -> Result<SecretValue, PasswordError> {
    let classes = [LOWER, UPPER, DIGITS, SYMBOLS];
    let all: Vec<u8> = classes.concat();

    let mut chars = zeroize::Zeroizing::new(Vec::with_capacity(LENGTH));
    for class in classes {
        chars.push(pick(class)?);
    }
    while chars.len() < LENGTH {
        chars.push(pick(&all)?);
    }
    for i in (1..chars.len()).rev() {
        chars.swap(i, random_below(i + 1)?);
    }
    Ok(SecretValue::new(
        chars.iter().copied().map(char::from).collect(),
    ))
}

fn pick(set: &[u8]) -> Result<u8, PasswordError> {
    Ok(set[random_below(set.len())?])
}

/// Uniform value in `0..n` (`1 <= n <= 256`) via rejection sampling.
fn random_below(n: usize) -> Result<usize, PasswordError> {
    let limit = 256 - 256 % n;
    loop {
        let mut byte = [0u8; 1];
        getrandom::fill(&mut byte).map_err(|_| PasswordError::RandomUnavailable)?;
        if usize::from(byte[0]) < limit {
            return Ok(usize::from(byte[0]) % n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_password_is_long_and_mixed() {
        let pw = generate_password().unwrap();
        let text = pw.expose();
        assert!(text.chars().count() >= 20);
        assert!(text.chars().any(|c| c.is_ascii_lowercase()));
        assert!(text.chars().any(|c| c.is_ascii_uppercase()));
        assert!(text.chars().any(|c| c.is_ascii_digit()));
        assert!(text.chars().any(|c| c.is_ascii_punctuation()));
        assert!(text.chars().all(|c| c.is_ascii_graphic()));
    }

    #[test]
    fn generated_passwords_differ() {
        let a = generate_password().unwrap();
        let b = generate_password().unwrap();
        assert_ne!(a.expose(), b.expose());
    }
}
