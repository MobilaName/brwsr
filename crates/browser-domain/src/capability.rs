//! Engine capability declarations (ARCHITECTURE.md §6).
//!
//! A native engine publishes an [`EngineCapabilities`] set when the
//! `browser_status` capability report is built. Tools check
//! [`EngineCapabilities::has`] before dispatching and answer unsupported
//! requests with a clear
//! [`UNSUPPORTED_CAPABILITY`](crate::error::BrowserError::UnsupportedCapability)
//! error instead of pretending success.

use std::fmt;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// One capability an engine may declare, from the conceptual operations
/// listed in ARCHITECTURE.md §6.
///
/// Interaction primitives (click, type, scroll, select, wait) are grouped
/// under [`Capability::Input`]: the abstraction treats them as one
/// capability because the engine adapters expose them together.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Capability {
    /// Create, close, and focus tabs.
    Tabs,
    /// Navigate, reload, back, forward.
    Navigation,
    /// Query URL, title, loading state.
    State,
    /// Evaluate the restricted internal bridge script.
    BridgeScript,
    /// Obtain a structured page snapshot.
    Snapshot,
    /// Click, type, scroll, select, wait.
    Input,
    /// Capture screenshots.
    Screenshot,
    /// Read and write supported cookies, where the platform permits.
    Cookies,
    /// Manage downloads, where supported.
    Downloads,
    /// Intercept and respond to native JavaScript dialogs (`alert`, `confirm`, `prompt`, `beforeunload`).
    Dialogs,
    /// Extract main readable page content and tables as bounded Markdown.
    Read,
    /// Attach local files to `<input type="file">` elements under explicit policy.
    FileUpload,
}

impl Capability {
    /// Number of capabilities; also the discriminant one past the last.
    pub const COUNT: usize = 12;
}
/// The single source of truth for the capability vocabulary: each
/// capability paired with its stable wire name, in canonical
/// (declaration) order. `ALL`, `WIRE_NAMES`, `name`, and the serde
/// implementations all derive from this table.
const WIRE: [(Capability, &str); Capability::COUNT] = [
    (Capability::Tabs, "tabs"),
    (Capability::Navigation, "navigation"),
    (Capability::State, "state"),
    (Capability::BridgeScript, "bridge_script"),
    (Capability::Snapshot, "snapshot"),
    (Capability::Input, "input"),
    (Capability::Screenshot, "screenshot"),
    (Capability::Cookies, "cookies"),
    (Capability::Downloads, "downloads"),
    (Capability::Dialogs, "dialogs"),
    (Capability::Read, "read"),
    (Capability::FileUpload, "file_upload"),
];
/// [`EngineCapabilities`].
const _: () = {
    let mut i = 0;
    while i < Capability::COUNT {
        assert!(
            WIRE[i].0 as usize == i,
            "WIRE order must match discriminants"
        );
        i += 1;
    }
};
impl Capability {
    /// All capabilities, in canonical (declaration) order.
    pub const ALL: [Capability; Capability::COUNT] = [
        WIRE[0].0, WIRE[1].0, WIRE[2].0, WIRE[3].0, WIRE[4].0, WIRE[5].0, WIRE[6].0, WIRE[7].0,
        WIRE[8].0, WIRE[9].0, WIRE[10].0, WIRE[11].0,
    ];

    /// The stable wire name, used for serialization and `Display`.
    pub const fn name(self) -> &'static str {
        WIRE[self as usize].1
    }

    /// Wire names for serde's unknown-variant message, derived from
    /// [`WIRE`]. Private because it only feeds the serde error text.
    const WIRE_NAMES: [&'static str; Capability::COUNT] = [
        WIRE[0].1, WIRE[1].1, WIRE[2].1, WIRE[3].1, WIRE[4].1, WIRE[5].1, WIRE[6].1, WIRE[7].1,
        WIRE[8].1, WIRE[9].1, WIRE[10].1, WIRE[11].1,
    ];
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl Serialize for Capability {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for Capability {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        WIRE.iter()
            .find(|(_, name)| *name == text)
            .map(|(cap, _)| *cap)
            .ok_or_else(|| D::Error::unknown_variant(&text, &Self::WIRE_NAMES))
    }
}

/// A set of capabilities declared by an engine.
///
/// Hand-rolled: a fixed-order bitset over the nine [`Capability`] values
/// (one bit each, `u16` storage), so equality, `has`, and serialization
/// stay trivial and dependency-free.
///
/// Serialization is a canonical-order JSON array of capability wire names;
/// `Display` is the same names joined by commas. This is the shape the
/// `browser_status` tool reports as `supported capabilities`.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct EngineCapabilities {
    /// One bit per capability, indexed by canonical order.
    bits: u16,
}

impl EngineCapabilities {
    /// Declares a set of capabilities from an iterable.
    pub fn declare<I: IntoIterator<Item = Capability>>(caps: I) -> Self {
        let mut set = Self::default();
        for cap in caps {
            set = set.with(cap);
        }
        set
    }

    /// Returns a copy of this set with `cap` added (idempotent).
    pub const fn with(mut self, cap: Capability) -> Self {
        self.bits |= Self::bit(cap);
        self
    }

    /// Whether `cap` was declared.
    pub const fn has(self, cap: Capability) -> bool {
        self.bits & Self::bit(cap) != 0
    }

    /// The declared capabilities, in canonical order.
    pub fn iter(self) -> impl Iterator<Item = Capability> {
        let bits = self.bits;
        Capability::ALL
            .into_iter()
            .filter(move |cap| bits & Self::bit(*cap) != 0)
    }

    /// The single bit for `cap` in the set's storage.
    const fn bit(cap: Capability) -> u16 {
        1 << (cap as u16)
    }
}

impl fmt::Display for EngineCapabilities {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        for cap in self.iter() {
            if !first {
                f.write_str(",")?;
            }
            first = false;
            f.write_str(cap.name())?;
        }
        Ok(())
    }
}

impl Serialize for EngineCapabilities {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

impl<'de> Deserialize<'de> for EngineCapabilities {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let names = Vec::<Capability>::deserialize(deserializer)?;
        // Duplicates are accepted and collapse; ordering normalizes on
        // serialization, so round-trip equality holds.
        let mut set = Self::default();
        for cap in names {
            set.bits |= Self::bit(cap);
        }
        Ok(set)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declare_and_has_report_membership() {
        let caps = EngineCapabilities::declare([Capability::Navigation, Capability::Screenshot]);
        assert!(caps.has(Capability::Navigation));
        assert!(caps.has(Capability::Screenshot));
        for absent in [
            Capability::Tabs,
            Capability::State,
            Capability::BridgeScript,
            Capability::Snapshot,
            Capability::Input,
            Capability::Cookies,
            Capability::Downloads,
            Capability::Dialogs,
        ] {
            assert!(!caps.has(absent), "unexpected capability {}", absent.name());
        }
    }

    #[test]
    fn default_set_is_empty() {
        let caps = EngineCapabilities::default();
        assert!(!caps.has(Capability::Tabs));
        assert_eq!(caps.to_string(), "");
    }

    #[test]
    fn with_adds_capabilities() {
        let caps = EngineCapabilities::default()
            .with(Capability::Tabs)
            .with(Capability::Snapshot);
        assert!(caps.has(Capability::Tabs));
        assert!(caps.has(Capability::Snapshot));
        assert!(!caps.has(Capability::Input));
    }

    #[test]
    fn duplicates_collapse_into_one_set_entry() {
        let once = EngineCapabilities::declare([Capability::Snapshot]);
        let thrice = EngineCapabilities::declare([
            Capability::Snapshot,
            Capability::Snapshot,
            Capability::Snapshot,
        ]);
        assert_eq!(once, thrice);
    }

    #[test]
    fn serde_round_trips_as_canonical_capability_names() {
        // Declared out of canonical order on purpose: output must normalize.
        let caps = EngineCapabilities::declare([
            Capability::Screenshot,
            Capability::Navigation,
            Capability::BridgeScript,
        ]);
        let json = serde_json::to_string(&caps).expect("serialize");
        assert_eq!(json, r#"["navigation","bridge_script","screenshot"]"#);
        let back: EngineCapabilities = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, caps);
    }

    #[test]
    fn serde_empty_set_is_empty_array() {
        let json = serde_json::to_string(&EngineCapabilities::default()).expect("serialize");
        assert_eq!(json, "[]");
        let back: EngineCapabilities = serde_json::from_str("[]").expect("deserialize");
        assert_eq!(back, EngineCapabilities::default());
    }

    #[test]
    fn serde_rejects_unknown_capability_names() {
        let bad = serde_json::from_str::<EngineCapabilities>(r#"["teleport"]"#);
        assert!(bad.is_err(), "unknown capability must be rejected");
    }

    #[test]
    fn display_lists_declared_names_in_canonical_order() {
        let caps = EngineCapabilities::declare([Capability::Screenshot, Capability::Navigation]);
        assert_eq!(caps.to_string(), "navigation,screenshot");
    }

    #[test]
    fn capability_display_matches_wire_name() {
        // Independent literal pairs pin the wire vocabulary.
        for (cap, wire) in [
            (Capability::Tabs, "tabs"),
            (Capability::Navigation, "navigation"),
            (Capability::State, "state"),
            (Capability::BridgeScript, "bridge_script"),
            (Capability::Snapshot, "snapshot"),
            (Capability::Input, "input"),
            (Capability::Screenshot, "screenshot"),
            (Capability::Cookies, "cookies"),
            (Capability::Downloads, "downloads"),
            (Capability::Dialogs, "dialogs"),
            (Capability::Read, "read"),
            (Capability::FileUpload, "file_upload"),
        ] {
            assert_eq!(cap.to_string(), wire);
            assert_eq!(
                serde_json::to_string(&cap).expect("cap json"),
                format!("\"{wire}\"")
            );
        }
    }
}
