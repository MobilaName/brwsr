//! Accessibility-oriented snapshot extraction and element registry.
//!
//! Consumes bridge output, applies snapshot limits (bounded, with truncation
//! metadata), masks sensitive values, and assigns opaque element IDs scoped to
//! a tab and document revision, invalidating them on revision change.
