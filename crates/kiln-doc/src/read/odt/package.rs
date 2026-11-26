//! The package: its manifest, and the paths that a picture may be read from.

use super::ns::*;
use crate::error::{Error, Result};
use crate::media::percent_decode;
use crate::xml;

/// Refuses a package whose manifest holds encryption data, which is what a
/// password-protected ODF file has.
pub(super) fn check_manifest(text: &str) -> Result<()> {
    let manifest = xml::parse(text)?;
    let protected = manifest
        .descendants()
        .any(|n| is(n, MANIFEST, "encryption-data"));
    if protected {
        Err(Error::Protected)
    } else {
        Ok(())
    }
}

/// Whether `target` starts with a URL scheme (`http:`, `file:`, `c:`).
fn has_scheme(target: &str) -> bool {
    let mut chars = target.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    for c in chars {
        match c {
            ':' => return true,
            c if c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.') => {}
            _ => return false,
        }
    }
    false
}

/// The package path that an `xlink:href` names, or `None` when it names
/// anything outside the package: a URL, a drive or UNC path, an absolute
/// path, or a path with `..` in it.
pub(super) fn package_path(href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.chars().any(char::is_control) || has_scheme(href) {
        return None;
    }
    let href = href.split('#').next().unwrap_or("");
    let decoded = String::from_utf8_lossy(&percent_decode(href.as_bytes())).into_owned();
    if decoded.starts_with(['/', '\\']) || decoded.contains('\\') || has_scheme(&decoded) {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in decoded.split('/') {
        match seg {
            "" | "." => {}
            ".." => return None,
            s => parts.push(s),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}
