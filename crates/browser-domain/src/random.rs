//! Random sources used to mint opaque identifiers.
//!
//! Production uses [`OsRandom`]: OS cryptographic randomness via
//! `getrandom`, retried up to [`OS_RETRIES`] times. If every retry
//! fails, the source degrades to mixed local entropy (clock, address,
//! counter through SplitMix64) — weaker, but IDs remain opaque handles
//! rather than secrets, so a panic would be worse.
//!
//! The degradation is never silent to callers: the first time the
//! fallback runs, a process-wide flag is set and stays set. Read it
//! with [`OsRandom::fallback_used`]. No entropy bytes or failure
//! details are logged — the flag is a boolean, nothing more.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// How many times [`OsRandom`] retries the OS RNG before falling back.
const OS_RETRIES: u8 = 8;

/// Set once any [`OsRandom`] fill took the local-entropy fallback.
static FALLBACK_USED: AtomicBool = AtomicBool::new(false);

/// Fills buffers with the bytes used to mint opaque IDs.
pub trait RandomSource {
    /// Fills `dest` entirely with random bytes.
    fn fill_bytes(&mut self, dest: &mut [u8]);
}

/// Production source: OS cryptographic randomness via `getrandom`.
pub struct OsRandom;

impl OsRandom {
    /// Whether any [`OsRandom`] fill in this process had to fall back
    /// to the weaker local-entropy path because the OS RNG failed.
    ///
    /// Once `true` it stays `true` for the process lifetime. Callers
    /// (e.g. the `browser_status` tool or diagnostics surfaces) may
    /// surface this as degraded entropy; the flag carries no secret
    /// material by construction.
    pub fn fallback_used() -> bool {
        FALLBACK_USED.load(Ordering::Relaxed)
    }
}

impl RandomSource for OsRandom {
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        // The OS attempt is a seam: production calls `getrandom::fill`
        // over the process-wide flag; tests inject a failing source and
        // a local flag to exercise the fallback path deterministically
        // without touching shared state.
        Self::fill_via(dest, &FALLBACK_USED, |buf| getrandom::fill(buf).is_ok());
    }
}

impl OsRandom {
    /// Fills `dest`, trying `os_fill` up to [`OS_RETRIES`] times before
    /// recording the fallback in `flag` and mixing local entropy.
    fn fill_via<F>(dest: &mut [u8], flag: &AtomicBool, os_fill: F)
    where
        F: Fn(&mut [u8]) -> bool,
    {
        for _ in 0..OS_RETRIES {
            if os_fill(dest) {
                return;
            }
        }
        // The OS RNG is persistently unavailable. IDs are opaque handles,
        // not secrets, so we fall back to mixed local entropy instead of
        // panicking. Documented limitation: the fallback is only as
        // unpredictable as this host's clocks, addresses, and counter.
        flag.store(true, Ordering::Relaxed);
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

    #[test]
    fn failing_os_rng_sets_the_fallback_flag_and_still_fills() {
        // A stubbed OS source that never succeeds: the fill must still
        // complete with non-zero bytes and the flag must be observable
        // and sticky. Uses a local flag so parallel tests stay isolated.
        let flag = AtomicBool::new(false);
        assert!(!flag.load(Ordering::Relaxed), "flag starts clear");

        let mut dest = [0u8; 16];
        OsRandom::fill_via(&mut dest, &flag, |_| false);
        assert!(
            dest.iter().any(|b| *b != 0),
            "fallback must still fill the buffer"
        );
        assert!(flag.load(Ordering::Relaxed), "flag is set after fallback");

        // Sticky: a later successful fill does not clear it.
        let mut ok = [0u8; 16];
        OsRandom::fill_via(&mut ok, &flag, |buf| {
            buf.fill(7);
            true
        });
        assert!(ok.iter().all(|b| *b == 7));
        assert!(flag.load(Ordering::Relaxed), "flag stays set once tripped");
    }

    #[test]
    fn successful_os_rng_keeps_the_fallback_flag_clear() {
        let flag = AtomicBool::new(false);
        let mut dest = [0u8; 16];
        OsRandom::fill_via(&mut dest, &flag, |buf| {
            buf.fill(9);
            true
        });
        assert!(dest.iter().all(|b| *b == 9));
        assert!(!OsRandom::fallback_used());
    }
}
