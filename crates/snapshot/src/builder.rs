//! Bounded snapshot construction from untrusted page-bridge output.

use browser_domain::{
    BrowserError, DocumentRevision, RandomSource, Snapshot, SnapshotElement, SnapshotLimits, TabId,
};
use page_bridge::{RawBridgeElement, RawSnapshot};

use crate::masking::is_sensitive;
use crate::registry::ElementRegistry;

/// Default hard cap on accumulated element text/metadata bytes per snapshot
/// (1 MiB, matching `RequestLimits::DEFAULT_MAX_BODY_BYTES`).
pub const DEFAULT_MAX_TOTAL_BYTES: usize = 1024 * 1024;

/// Transforms a [`RawSnapshot`] into a bounded, masked [`Snapshot`] while
/// minting tab- and revision-scoped [`ElementId`](browser_domain::ElementId)s
/// in an [`ElementRegistry`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotBuilder {
    limits: SnapshotLimits,
    max_total_bytes: usize,
}

impl Default for SnapshotBuilder {
    fn default() -> Self {
        Self::new(SnapshotLimits::default())
    }
}

impl SnapshotBuilder {
    /// Creates a builder enforcing `limits` and [`DEFAULT_MAX_TOTAL_BYTES`].
    pub const fn new(limits: SnapshotLimits) -> Self {
        Self {
            limits,
            max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
        }
    }

    /// Overrides the maximum total UTF-8 byte budget for elements in a snapshot.
    pub fn with_max_total_bytes(mut self, max_total_bytes: usize) -> Result<Self, BrowserError> {
        if max_total_bytes == 0 {
            return Err(BrowserError::InvalidArgument {
                message: "max_total_bytes must be at least 1, got 0".to_owned(),
            });
        }
        self.max_total_bytes = max_total_bytes;
        Ok(self)
    }

    /// Consumes `raw` bridge output for `(tab_id, revision)`, applies limits and
    /// sensitivity masking, registers kept elements in `registry`, and returns
    /// the spec-compliant [`Snapshot`].
    pub fn build(
        &self,
        tab_id: TabId,
        revision: DocumentRevision,
        raw: RawSnapshot,
        registry: &mut ElementRegistry,
        rng: &mut dyn RandomSource,
    ) -> Result<Snapshot, BrowserError> {
        self.build_with_baseline(tab_id, revision, raw, registry, rng, None)
    }

    /// Like [`Self::build`], but preserves `ElementId`s for semantically
    /// unchanged elements from `baseline` when `baseline.document_revision == revision`.
    pub fn build_with_baseline(
        &self,
        tab_id: TabId,
        revision: DocumentRevision,
        raw: RawSnapshot,
        registry: &mut ElementRegistry,
        rng: &mut dyn RandomSource,
        baseline: Option<&Snapshot>,
    ) -> Result<Snapshot, BrowserError> {
        registry.begin_snapshot(tab_id, revision)?;

        let mut truncated = raw.truncated;
        let mut warnings = Vec::with_capacity(raw.warnings.len());
        for w in raw.warnings {
            let trimmed = w.trim();
            if !trimmed.is_empty() {
                push_warning_once(&mut warnings, trimmed);
            }
        }
        let mut text_truncated_warned = false;
        let mut total_chars: usize = 0;
        let mut total_bytes: usize = 0;
        let mut elements = Vec::with_capacity(raw.elements.len().min(self.limits.max_elements));
        let same_rev_base = baseline.filter(|b| b.document_revision == revision);
        let mut base_matched =
            same_rev_base.map_or_else(Vec::new, |b| vec![false; b.elements.len()]);

        let title = normalize_title(&raw.title, self.limits.max_text_chars, &mut truncated);

        for raw_el in raw.elements {
            if elements.len() >= self.limits.max_elements {
                truncated = true;
                push_warning_once(&mut warnings, "element limit reached");
                break;
            }

            let prepared = prepare_element(&raw_el, self.limits.max_text_chars);
            if prepared.was_truncated {
                truncated = true;
                if !text_truncated_warned {
                    text_truncated_warned = true;
                    push_warning_once(&mut warnings, "element text truncated");
                }
            }

            let (el_chars, el_bytes) = prepared.measure();
            if total_chars.saturating_add(el_chars) > self.limits.max_total_chars {
                truncated = true;
                push_warning_once(&mut warnings, "total text limit reached");
                break;
            }
            if total_bytes.saturating_add(el_bytes) > self.max_total_bytes {
                truncated = true;
                push_warning_once(&mut warnings, "total byte limit reached");
                break;
            }

            let element_id =
                match find_matching_baseline(same_rev_base, &mut base_matched, &prepared) {
                    Some(preserved_id) => {
                        registry.reregister_preserved(
                            tab_id,
                            revision,
                            preserved_id,
                            raw_el.bridge_id,
                            raw_el.frame_id,
                        )?;
                        preserved_id
                    }
                    None => registry.register_in_frame(
                        tab_id,
                        revision,
                        raw_el.bridge_id,
                        raw_el.frame_id,
                        rng,
                    )?,
                };
            let element = prepared.into_element(element_id);

            total_chars = total_chars.saturating_add(el_chars);
            total_bytes = total_bytes.saturating_add(el_bytes);
            elements.push(element);
        }

        Ok(Snapshot {
            tab_id,
            url: raw.url,
            title,
            document_revision: revision,
            elements,
            truncated,
            warnings,
            diff_fallback: None,
        })
    }
}

struct PreparedElement {
    role: String,
    name: Option<String>,
    text: Option<String>,
    visible: bool,
    enabled: bool,
    checked: Option<bool>,
    selected: Option<bool>,
    sensitive: bool,
    value: Option<String>,
    was_truncated: bool,
}

impl PreparedElement {
    fn measure(&self) -> (usize, usize) {
        let chars = opt_chars(&self.name) + opt_chars(&self.text) + opt_chars(&self.value);
        let bytes = self.role.len()
            + opt_bytes(&self.name)
            + opt_bytes(&self.text)
            + opt_bytes(&self.value);
        (chars, bytes)
    }

    fn into_element(self, element_id: browser_domain::ElementId) -> SnapshotElement {
        let mut element = SnapshotElement::new(element_id, self.role);
        element.name = self.name;
        element.text = self.text;
        element.visible = self.visible;
        element.enabled = self.enabled;
        element.checked = self.checked;
        element.selected = self.selected;
        element.sensitive = self.sensitive;
        element.value = self.value;
        element
    }
}

fn find_matching_baseline(
    baseline: Option<&Snapshot>,
    matched: &mut [bool],
    prepared: &PreparedElement,
) -> Option<browser_domain::ElementId> {
    let base = baseline?;
    let bi = base.elements.iter().enumerate().position(|(i, b)| {
        !matched[i]
            && b.role == prepared.role
            && b.name == prepared.name
            && b.text == prepared.text
            && b.visible == prepared.visible
            && b.enabled == prepared.enabled
            && b.checked == prepared.checked
            && b.selected == prepared.selected
            && b.sensitive == prepared.sensitive
            && b.value == prepared.value
    })?;
    matched[bi] = true;
    Some(base.elements[bi].element_id)
}

fn prepare_element(raw: &RawBridgeElement, max_text_chars: usize) -> PreparedElement {
    let sensitive = is_sensitive(raw);
    let mut was_truncated = false;

    let name = cap_opt(raw.name.as_deref(), max_text_chars, &mut was_truncated);
    let text = cap_opt(raw.text.as_deref(), max_text_chars, &mut was_truncated);
    let value = if sensitive {
        None
    } else {
        cap_opt(raw.value.as_deref(), max_text_chars, &mut was_truncated)
    };

    PreparedElement {
        role: raw.role.clone(),
        name,
        text,
        visible: raw.visible,
        enabled: raw.enabled,
        checked: raw.checked,
        selected: raw.selected,
        sensitive,
        value,
        was_truncated,
    }
}

fn normalize_title(title: &str, max_chars: usize, truncated: &mut bool) -> Option<String> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(cap_str(trimmed, max_chars, truncated))
    }
}

fn cap_opt(input: Option<&str>, max_chars: usize, truncated: &mut bool) -> Option<String> {
    input.map(|s| cap_str(s, max_chars, truncated))
}

fn cap_str(input: &str, max_chars: usize, truncated: &mut bool) -> String {
    let mut chars = input.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        *truncated = true;
    }
    prefix
}

fn opt_chars(s: &Option<String>) -> usize {
    s.as_deref().map_or(0, |v| v.chars().count())
}

fn opt_bytes(s: &Option<String>) -> usize {
    s.as_deref().map_or(0, str::len)
}

fn push_warning_once(warnings: &mut Vec<String>, message: &str) {
    if !warnings.iter().any(|w| w == message) {
        warnings.push(message.to_owned());
    }
}
