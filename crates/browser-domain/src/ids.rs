//! Opaque identifiers for tabs, elements, profiles, and credential entries.
//!
//! These are the *only* agent-facing handles into the browser. They are
//! opaque by construction: they carry no page meaning and no selector
//! semantics, and must never be derived from CSS selectors or any other
//! page-visible data. An ID is a fixed prefix (`tab_`, `el_`, `prof_`)
//! followed by 16 lowercase hex digits, minted from a
//! [`RandomSource`](crate::random::RandomSource).
//!
//! Element IDs are only meaningful together with a tab and a
//! [`DocumentRevision`](crate::revision::DocumentRevision); see
//! [`ElementHandle`](crate::revision::ElementHandle).
//!
//! Wire format (MCP_SPEC.md `tab_id` / `element_id` fields): all three
//! types serialize as bare JSON strings.

use std::fmt;
use std::str::FromStr;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::BrowserError;
use crate::random::RandomSource;

/// Number of lowercase hex digits after the ID prefix.
const HEX_LEN: usize = 16;

macro_rules! opaque_id {
    (
        $(#[$meta:meta])*
        $name:ident, $prefix:literal
    ) => {
        $(#[$meta])*
        #[doc = concat!("\n\nOpaque handle, never a CSS selector. Wire format: `", $prefix, "` + 16 lowercase hex digits, serialized as a bare string.")]
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
        pub struct $name {
            /// ASCII bytes of the full prefixed ID string.
            inner: [u8; $prefix.len() + HEX_LEN],
        }

        impl $name {
            /// Prefix shared by `generate` and `parse`.
            pub const PREFIX: &'static str = $prefix;

            /// The prefixed string form of this ID.
            pub fn as_str(&self) -> &str {
                // Invariant: bytes come from the ASCII prefix and hex digits.
                std::str::from_utf8(&self.inner).unwrap_or($prefix)
            }

            /// Mints a fresh random ID from `rng`.
            pub fn generate(rng: &mut dyn RandomSource) -> Self {
                let mut raw = [0u8; 8];
                rng.fill_bytes(&mut raw);
                // Mix the raw bytes so any RandomSource output spreads over
                // all 16 hex digits, then render as lowercase hex.
                let mixed = mix64(u64::from_be_bytes(raw));
                let text = format!(concat!($prefix, "{:016x}"), mixed);
                let mut inner = [0u8; $prefix.len() + HEX_LEN];
                inner.copy_from_slice(text.as_bytes());
                Self { inner }
            }

            /// Parses the prefixed 16-hex-digit string, failing with a typed
            /// [`BrowserError::InvalidArgument`] on wrong prefix, wrong
            /// length, or non-hex characters.
            pub fn parse(s: &str) -> Result<Self, BrowserError> {
                let bad = || BrowserError::invalid_id(s);
                let body = s.strip_prefix($prefix).ok_or_else(bad)?;
                if body.len() != HEX_LEN {
                    return Err(bad());
                }
                if !body.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                    return Err(bad());
                }
                let mut inner = [0u8; $prefix.len() + HEX_LEN];
                inner.copy_from_slice(s.as_bytes());
                Ok(Self { inner })
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl FromStr for $name {
            type Err = BrowserError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::parse(s)
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let s = String::deserialize(deserializer)?;
                Self::parse(&s).map_err(|e| D::Error::custom(e.to_string()))
            }
        }
    };
}

/// SplitMix64 finalizer: spreads the entropy of `z` across all 64 bits.
fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

opaque_id!(
    /// Opaque identifier for a browser tab.
    TabId,
    "tab_"
);

opaque_id!(
    /// Opaque identifier for a page element within one document revision.
    ElementId,
    "el_"
);

opaque_id!(
    /// Opaque identifier for a browser profile.
    ProfileId,
    "prof_"
);

opaque_id!(
    /// Opaque identifier for a stored credential entry (no secret content).
    EntryId,
    "cred_"
);

opaque_id!(
    /// Opaque identifier for a managed browser download.
    DownloadId,
    "dl_"
);

#[cfg(test)]
mod tests {
    use super::*;

    // Independent source of truth: hand-written valid literals.
    const TAB_VALID: &str = "tab_0123456789abcdef";
    const EL_VALID: &str = "el_ffffffffffffffff";
    const PROF_VALID: &str = "prof_0000000000000042";

    #[test]
    fn entry_id_round_trips_cred_prefix_and_rejects_others() {
        assert_eq!(
            EntryId::parse("cred_0000000000000042")
                .expect("valid entry")
                .as_str(),
            "cred_0000000000000042"
        );
        assert!(EntryId::parse(PROF_VALID).is_err());
    }

    #[test]
    fn parse_accepts_valid_ids_for_all_types() {
        assert_eq!(
            TabId::parse(TAB_VALID).expect("valid tab").as_str(),
            TAB_VALID
        );
        assert_eq!(
            ElementId::parse(EL_VALID).expect("valid element").as_str(),
            EL_VALID
        );
        assert_eq!(
            ProfileId::parse(PROF_VALID)
                .expect("valid profile")
                .as_str(),
            PROF_VALID
        );
    }

    #[test]
    fn parse_rejects_wrong_prefix() {
        // Bodies are valid 16-hex strings; the prefix is wrong for the
        // target type (including another type's valid prefix).
        let invalid =
            |s: &str| matches!(TabId::parse(s), Err(BrowserError::InvalidArgument { .. }));
        for bad in [
            "web_0123456789abcdef",
            "prof_0123456789abcdef",
            "TAB_0123456789abcdef",
            "tab",
            "_0123456789abcdef",
        ] {
            assert!(invalid(bad), "TabId::parse({bad}) should fail");
        }
        for bad in [
            "web_0123456789abcdef",
            "tab_0123456789abcdef",
            "EL_0123456789abcdef",
        ] {
            assert!(
                matches!(
                    ElementId::parse(bad),
                    Err(BrowserError::InvalidArgument { .. })
                ),
                "ElementId::parse({bad}) should fail"
            );
        }
        for bad in [
            "web_0123456789abcdef",
            "tab_0123456789abcdef",
            "PROF_0123456789abcdef",
        ] {
            assert!(
                matches!(
                    ProfileId::parse(bad),
                    Err(BrowserError::InvalidArgument { .. })
                ),
                "ProfileId::parse({bad}) should fail"
            );
        }
    }

    #[test]
    fn parse_rejects_wrong_length() {
        for bad in [
            "tab_0123456789abcde",   // 15 hex digits
            "tab_0123456789abcdef0", // 17 hex digits
            "tab_",                  // 0 hex digits
            "",                      // empty
        ] {
            assert!(
                matches!(
                    bad.parse::<TabId>(),
                    Err(BrowserError::InvalidArgument { .. })
                ),
                "TabId::parse({bad:?}) should fail"
            );
            assert!(
                matches!(
                    bad.parse::<ElementId>(),
                    Err(BrowserError::InvalidArgument { .. })
                ),
                "ElementId::parse({bad:?}) should fail"
            );
            assert!(
                matches!(
                    bad.parse::<ProfileId>(),
                    Err(BrowserError::InvalidArgument { .. })
                ),
                "ProfileId::parse({bad:?}) should fail"
            );
        }
    }

    #[test]
    fn parse_rejects_non_hex_body() {
        for bad in [
            "tab_0123456789abcdeg", // 'g' is not hex
            "tab_0123456789ABCDEF", // uppercase rejected
            "el_0123-56789abcde",   // separator
            "prof_zzzzzzzzzzzzzzzz",
        ] {
            assert!(
                matches!(TabId::parse(bad), Err(BrowserError::InvalidArgument { message: ref value }) if value.contains(bad)),
                "TabId::parse({bad}) should fail with the input preserved"
            );
            assert!(
                matches!(
                    ElementId::parse(bad),
                    Err(BrowserError::InvalidArgument { .. })
                ),
                "ElementId::parse({bad}) should fail"
            );
            assert!(
                matches!(
                    ProfileId::parse(bad),
                    Err(BrowserError::InvalidArgument { .. })
                ),
                "ProfileId::parse({bad}) should fail"
            );
        }
    }

    #[test]
    fn display_matches_the_parsed_string() {
        assert_eq!(
            TabId::parse(TAB_VALID).expect("valid tab").to_string(),
            TAB_VALID
        );
        assert_eq!(
            ElementId::parse(EL_VALID)
                .expect("valid element")
                .to_string(),
            EL_VALID
        );
        assert_eq!(
            ProfileId::parse(PROF_VALID)
                .expect("valid profile")
                .to_string(),
            PROF_VALID
        );
    }

    #[test]
    fn display_round_trips_through_parse() {
        let mut rng = crate::random::DeterministicRandom::new(99);
        let tab = TabId::generate(&mut rng);
        let element = ElementId::generate(&mut rng);
        let profile = ProfileId::generate(&mut rng);

        assert_eq!(tab.to_string().parse::<TabId>().expect("round trip"), tab);
        assert_eq!(
            element
                .to_string()
                .parse::<ElementId>()
                .expect("round trip"),
            element
        );
        assert_eq!(
            profile
                .to_string()
                .parse::<ProfileId>()
                .expect("round trip"),
            profile
        );
    }

    #[test]
    fn generate_emits_prefix_and_hex_body() {
        let mut rng = crate::random::DeterministicRandom::new(5);
        let generated = [
            TabId::generate(&mut rng).to_string(),
            ElementId::generate(&mut rng).to_string(),
            ProfileId::generate(&mut rng).to_string(),
        ];
        let expected_prefixes = [TabId::PREFIX, ElementId::PREFIX, ProfileId::PREFIX];
        for (text, prefix) in generated.iter().zip(expected_prefixes) {
            assert_eq!(&text[..prefix.len()], prefix, "prefix of {text}");
            let body = &text[prefix.len()..];
            assert_eq!(body.len(), HEX_LEN, "body of {text}");
            assert!(
                body.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
                "hex body of {text}"
            );
        }
    }

    #[test]
    fn generated_ids_are_distinct() {
        let mut rng = crate::random::DeterministicRandom::new(1);
        let a = TabId::generate(&mut rng);
        let b = TabId::generate(&mut rng);
        assert_ne!(a, b);
    }

    #[test]
    fn serde_json_round_trips_as_bare_string() {
        let tab = TabId::parse(TAB_VALID).expect("valid tab");
        let element = ElementId::parse(EL_VALID).expect("valid element");
        let profile = ProfileId::parse(PROF_VALID).expect("valid profile");

        assert_eq!(
            serde_json::to_string(&tab).expect("tab json"),
            format!("\"{TAB_VALID}\"")
        );
        assert_eq!(
            serde_json::to_string(&element).expect("element json"),
            format!("\"{EL_VALID}\"")
        );
        assert_eq!(
            serde_json::to_string(&profile).expect("profile json"),
            format!("\"{PROF_VALID}\"")
        );

        let back: TabId = serde_json::from_str(&format!("\"{TAB_VALID}\"")).expect("tab back");
        assert_eq!(back, tab);
        let back: ElementId = serde_json::from_str(&format!("\"{EL_VALID}\"")).expect("el back");
        assert_eq!(back, element);
        let back: ProfileId =
            serde_json::from_str(&format!("\"{PROF_VALID}\"")).expect("prof back");
        assert_eq!(back, profile);
    }

    #[test]
    fn serde_golden_strings_match_the_wire_format() {
        // Goldens pinned independently of the parse/Display implementation.
        let mut rng = crate::random::DeterministicRandom::new(2026);
        let golden = [
            serde_json::to_string(&TabId::generate(&mut rng)).expect("tab json"),
            serde_json::to_string(&ElementId::generate(&mut rng)).expect("el json"),
            serde_json::to_string(&ProfileId::generate(&mut rng)).expect("prof json"),
        ];
        let expected = [
            "\"tab_77e9f34ed52609b0\"",
            "\"el_10bb4e23e5f618b7\"",
            "\"prof_41368e7e7a421924\"",
        ];
        assert_eq!(golden, expected);
    }

    #[test]
    fn serde_rejects_malformed_ids() {
        for bad in [
            "\"tab_0123\"",
            "\"\"",
            "\"tab_0123456789abcdeg\"",
            "\"el_\"",
        ] {
            assert!(
                serde_json::from_str::<TabId>(bad).is_err(),
                "serde should reject {bad}"
            );
            assert!(
                serde_json::from_str::<ElementId>(bad).is_err(),
                "serde should reject {bad}"
            );
            assert!(
                serde_json::from_str::<ProfileId>(bad).is_err(),
                "serde should reject {bad}"
            );
        }
    }

    #[test]
    fn serde_rejects_non_string_json() {
        assert!(serde_json::from_str::<TabId>("12").is_err());
        assert!(serde_json::from_str::<ElementId>("null").is_err());
        assert!(serde_json::from_str::<ProfileId>("{}").is_err());
    }
}
