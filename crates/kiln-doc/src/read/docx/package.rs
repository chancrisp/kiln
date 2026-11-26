//! Relationships and part paths inside the package.

use std::collections::HashMap;

use crate::error::Result;
use crate::xml;

#[derive(Default)]
pub(super) struct Rels {
    pub(super) by_id: HashMap<String, Rel>,
}

pub(super) struct Rel {
    pub(super) ty: String,
    pub(super) target: String,
    pub(super) external: bool,
}

impl Rels {
    pub(super) fn find(&self, suffix: &str) -> Option<&Rel> {
        let mut found: Vec<&Rel> = self
            .by_id
            .values()
            .filter(|r| !r.external && r.ty.ends_with(suffix))
            .collect();
        // The hash map has no order, so the choice is made by target.
        found.sort_by(|a, b| a.target.cmp(&b.target));
        found.into_iter().next()
    }
}

pub(super) fn parse_rels(text: &str) -> Result<Rels> {
    let doc = xml::parse(text)?;
    let mut rels = Rels::default();
    for n in doc
        .root_element()
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "Relationship")
    {
        let (Some(id), Some(target)) = (n.attribute("Id"), n.attribute("Target")) else {
            continue;
        };
        rels.by_id.insert(
            id.to_string(),
            Rel {
                ty: n.attribute("Type").unwrap_or("").to_string(),
                target: target.to_string(),
                external: n
                    .attribute("TargetMode")
                    .is_some_and(|m| m.eq_ignore_ascii_case("external")),
            },
        );
    }
    Ok(rels)
}

/// The folder of a part, with its trailing slash, or an empty string.
pub(super) fn split_dir(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..=i])
}

pub(super) fn rels_path(part: &str) -> String {
    let dir = split_dir(part);
    format!("{dir}_rels/{}.rels", &part[dir.len()..])
}

pub(super) fn has_scheme(target: &str) -> bool {
    let mut chars = target.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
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

pub(super) fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The package path that a relationship target names, relative to the part's
/// folder `dir`. A target outside the package, or with a URL scheme, gives
/// `None`.
pub(super) fn resolve_target(dir: &str, target: &str) -> Option<String> {
    if has_scheme(target) {
        return None;
    }
    let target = target.split('#').next().unwrap_or("");
    let target = percent_decode(target);
    let joined = match target.strip_prefix('/') {
        Some(absolute) => absolute.to_string(),
        None => format!("{dir}{target}"),
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in joined.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}
