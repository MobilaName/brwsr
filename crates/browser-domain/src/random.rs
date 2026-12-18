//! Random sources used to mint opaque identifiers.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// How many times [`OsRandom`] retries the OS RNG before falling back.
const OS_RETRIES: u8 = 8;

/// Fills buffers with the bytes used to mint opaque IDs.
pub trait RandomSource {
    /// Fills `dest` entirely with random bytes.
    fn fill_bytes(&mut self, dest: &mut [u8]);
}

/// Production source: OS cryptographic randomness via `getrandom`.
pub struct OsRandom;

impl RandomSource for OsRandom {
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        for _ in 0..OS_RETRIES {
            if getrandom::fill(dest).is_ok() {
                return;
            }
        }
        // The OS RNG is persistently unavailable. IDs are opaque handles,
        // not secrets, so we fall back to mixed local entropy instead of
        // panicking. Documented limitation: the fallback is only as
        // unpredictable as this host's clocks, addresses, and counter.
        let mut state = fallback_state();
        for chunk in dest.chunks_mut(8) {
            let z = splitmix64(&mut state);
            chunk.copy_from_slice(&z.to_be_bytes()[..chunk.len()]);
        }
    }
}

/// Deterministic source for tests and fixtures.
///
/// Yields a reproducible byte stream for a given seed (SplitMix64), so
/// generated IDs can be asserted against or regenerated exactly.
pub struct DeterministicRandom {
    state: u64,
}

impl DeterministicRandom {
    /// Creates a source that always produces the same sequence for `seed`.
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }
}

impl RandomSource for DeterministicRandom {
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        for chunk in dest.chunks_mut(8) {
            let z = splitmix64(&mut self.state);
            chunk.copy_from_slice(&z.to_be_bytes()[..chunk.len()]);
        }
    }
}

/// Mixes clock, address, and counter entropy into a SplitMix64 seed.
/// Last-resort path only; see [`OsRandom`].
fn fallback_state() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let address = &nanos as *const u64 as u64;
    let mut state = nanos ^ counter.wrapping_mul(0x9E3779B97F4A7C15) ^ address.rotate_left(17);
    splitmix64(&mut state)
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E3779B97F4A7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{ElementId, ProfileId, TabId};

    #[test]
    fn deterministic_source_is_reproducible() {
        let mut left = [0u8; 24];
        let mut right = [0u8; 24];
        DeterministicRandom::new(42).fill_bytes(&mut left);
        DeterministicRandom::new(42).fill_bytes(&mut right);
        assert_eq!(left, right);

        let mut other = [0u8; 24];
        DeterministicRandom::new(43).fill_bytes(&mut other);
        assert_ne!(left, other);
    }

    #[test]
    fn deterministic_source_fills_partial_chunks() {
        let mut first = [0u8; 5];
        let mut second = [0u8; 5];
        DeterministicRandom::new(7).fill_bytes(&mut first);
        DeterministicRandom::new(7).fill_bytes(&mut second);
        assert_eq!(first, second);
    }

    #[test]
    fn deterministic_generation_yields_parseable_ids() {
        let mut rng = DeterministicRandom::new(1234);
        let tab = TabId::generate(&mut rng);
        let element = ElementId::generate(&mut rng);
        let profile = ProfileId::generate(&mut rng);

        assert!(tab.to_string().parse::<TabId>().is_ok());
        assert!(element.to_string().parse::<ElementId>().is_ok());
        assert!(profile.to_string().parse::<ProfileId>().is_ok());
        // The stream advances, so consecutive IDs differ.
        assert_ne!(TabId::generate(&mut rng), tab);
    }

    #[test]
    fn os_generation_yields_parseable_ids() {
        let mut rng = OsRandom;
        let tab = TabId::generate(&mut rng);
        let element = ElementId::generate(&mut rng);

        assert!(tab.to_string().parse::<TabId>().is_ok());
        assert!(element.to_string().parse::<ElementId>().is_ok());
        assert_ne!(TabId::generate(&mut rng), tab);
    }
}
