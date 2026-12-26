//! Sparse scalar edits preserve DSS inheritance and independent desktop data.
use crate::Settings;
use alloc::string::String;

/// A staged snapshot determines intent; current unrelated source changes survive.
pub fn scalar_changes(before: &Settings, after: &Settings) -> Result<String, &'static str> {
    if !crate::version_supported(after.meta.schema_version) {
        return Err("unsupported settings schema");
    }
    if before.meta.schema_version != after.meta.schema_version {
        return Err("schema metadata is read-only");
    }
    if !crate::roundtrip_ok(after) {
        return Err("settings failed serialization validation");
    }
    Ok(crate::preserve::changes(
        &crate::to_toml(before),
        &crate::to_toml(after),
    ))
}

/// Apply checked scalar fields to source without expanding omitted settings.
/// This pure function checks the overlay; save APIs additionally validate the
/// complete source/result against installed manifests before writing.
pub fn apply_scalar_overlay(document: &str, overlay: &str) -> Result<String, &'static str> {
    if document.len() > 64 * 1024 || overlay.len() > 64 * 1024 {
        return Err("desktop document exceeds limit");
    }
    let mut values = Settings::defaults();
    crate::parse_into(document, &mut values);
    let patch = crate::normalize_overlay(&values, overlay)?;
    let result = crate::preserve::patch(document, &patch);
    if result.len() > 64 * 1024 {
        return Err("desktop document exceeds limit");
    }
    Ok(result)
}

pub(super) fn save_to(source: &str, patch: &str) -> Option<Settings> {
    let current = crate::validate_installed_document(source).ok()?;
    if !current.valid {
        return None;
    }
    if patch.is_empty() {
        return Some(current.settings);
    }
    drop(current);
    let result = apply_scalar_overlay(source, patch).ok()?;
    crate::save_merged_document(&result).ok()
}

/// Persist only fields the caller changed, not a complete Settings snapshot.
/// Writes to the selected fields retain existing last-writer-wins semantics;
/// unrelated changes made since the snapshot are retained.
pub fn save_changes(before: &Settings, after: &Settings) -> bool {
    save_changes_resolved(before, after).is_some()
}

/// Like save_changes, but returns the actual resolved saved values (including
/// unrelated edits merged from the current source). A failed save returns no
/// candidate. A no-op returns the current validated values without writing.
#[inline(never)]
pub fn save_changes_resolved(before: &Settings, after: &Settings) -> Option<Settings> {
    let patch = scalar_changes(before, after).ok()?;
    let source = crate::load_document().ok()?;
    save_to(&source, &patch)
}

/// Save explicitly declared fields, even when equal to a fallback/default.
/// This is the writer for staged CLI commands and partial theme imports.
pub fn save_overlay(overlay: &str) -> bool {
    save_overlay_resolved(overlay).is_some()
}

/// Like save_overlay, but returns the resolved values of the committed source.
#[inline(never)]
pub fn save_overlay_resolved(overlay: &str) -> Option<Settings> {
    if overlay.is_empty() {
        return None;
    }
    let source = crate::load_document().ok()?;
    save_to(&source, overlay)
}
