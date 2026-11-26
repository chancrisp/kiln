//! The package of an EPUB: the container file, the package document (OPF) and
//! the rules for the paths inside the zip file.

use std::collections::HashMap;

use crate::error::{Error, Result};
use crate::model::Meta;
use crate::text::decode;
use crate::xml;
use crate::zipped::Archive;

/// The spine and metadata of a book.
pub(super) struct Package {
    pub(super) meta: Meta,
    /// The package paths of the chapters, in reading order.
    pub(super) spine: Vec<String>,
}

/// The folder of a path, with its trailing slash, or an empty string.
pub(super) fn split_dir(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..=i])
}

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

fn percent_decode(s: &str) -> String {
    String::from_utf8_lossy(&crate::media::percent_decode(s.as_bytes())).into_owned()
}

/// The package path that `target` names, relative to the folder `dir` (which
/// ends in a slash, or is empty). `.` and `..` parts are resolved. A target
/// that leaves the package, is absolute, has a URL scheme or a drive letter,
/// or names nothing gives `None`. A fragment or a query is dropped.
pub(super) fn resolve(dir: &str, target: &str) -> Option<String> {
    let target = target.trim();
    if has_scheme(target) || target.starts_with(['/', '\\']) {
        return None;
    }
    let target = target.split(['#', '?']).next().unwrap_or("");
    let target = percent_decode(target);
    if target.contains(|c: char| c.is_control()) {
        return None;
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for seg in target.split(['/', '\\']) {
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

/// The two ways of obscuring a font. Anything else in `encryption.xml` is
/// copy protection.
const FONT_ALGORITHMS: [&str; 2] = [
    "http://www.idpf.org/2008/embedding",
    "http://ns.adobe.com/pdf/enc#RC",
];

fn load_text(zip: &mut Archive<'_>, path: &str) -> Result<Option<String>> {
    Ok(zip.read(path)?.map(|b| decode(&b)))
}

fn check_encryption(zip: &mut Archive<'_>) -> Result<()> {
    let Some(text) = load_text(zip, "META-INF/encryption.xml")? else {
        return Ok(());
    };
    let doc = xml::parse(&text)?;
    for data in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "EncryptedData")
    {
        let algorithm = data
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "EncryptionMethod")
            .and_then(|n| n.attribute("Algorithm"));
        if !algorithm.is_some_and(|a| FONT_ALGORITHMS.contains(&a)) {
            return Err(Error::Protected);
        }
    }
    Ok(())
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn first_text(node: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    node.children()
        .filter(|n| n.is_element() && n.tag_name().name() == name)
        .filter_map(|n| n.text())
        .map(squash)
        .find(|t| !t.is_empty())
}

struct Item {
    href: String,
    media_type: String,
    nav: bool,
}

fn is_chapter(item: &Item) -> bool {
    let ty = item.media_type.to_ascii_lowercase();
    if ty == "application/xhtml+xml" || ty == "text/html" {
        return true;
    }
    let href = item.href.to_ascii_lowercase();
    ty.is_empty()
        && [".xhtml", ".html", ".htm"]
            .iter()
            .any(|e| href.ends_with(e))
}

fn child<'a, 'i>(node: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
}

/// Reads the container, checks for copy protection and reads the package
/// document.
pub(super) fn read(zip: &mut Archive<'_>) -> Result<Package> {
    check_encryption(zip)?;
    let container = load_text(zip, "META-INF/container.xml")?
        .ok_or_else(|| Error::Damaged("the book has no container file".into()))?;
    let container = xml::parse(&container)?;
    let opf_path = container
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "rootfile")
        .find_map(|n| n.attribute("full-path"))
        .and_then(|p| resolve("", p))
        .ok_or_else(|| Error::Damaged("the container names no package file".into()))?;
    let opf_text = load_text(zip, &opf_path)?
        .ok_or_else(|| Error::Damaged("the package file is missing".into()))?;
    let opf = xml::parse(&opf_text)?;
    let dir = split_dir(&opf_path);
    let root = opf.root_element();

    let mut meta = Meta::default();
    if let Some(m) = child(root, "metadata") {
        meta.title = first_text(m, "title");
        meta.language = first_text(m, "language");
        meta.date = first_text(m, "date");
        meta.authors = m
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "creator")
            .filter_map(|n| n.text())
            .map(squash)
            .filter(|t| !t.is_empty())
            .collect();
    }

    let mut manifest: HashMap<&str, Item> = HashMap::new();
    if let Some(m) = child(root, "manifest") {
        for n in m
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "item")
        {
            let (Some(id), Some(href)) = (n.attribute("id"), n.attribute("href")) else {
                continue;
            };
            manifest.insert(
                id,
                Item {
                    href: href.to_string(),
                    media_type: n.attribute("media-type").unwrap_or("").to_string(),
                    nav: n
                        .attribute("properties")
                        .is_some_and(|p| p.split_whitespace().any(|w| w == "nav")),
                },
            );
        }
    }

    let mut spine = Vec::new();
    if let Some(s) = child(root, "spine") {
        for r in s
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "itemref")
        {
            let Some(item) = r.attribute("idref").and_then(|id| manifest.get(id)) else {
                continue;
            };
            if !is_chapter(item) || item.nav {
                continue;
            }
            let path = resolve(dir, &item.href)
                .ok_or_else(|| Error::Damaged("a chapter lies outside the package".into()))?;
            spine.push(path);
        }
    }
    if spine.is_empty() {
        return Err(Error::Damaged("the book has no chapters".into()));
    }
    Ok(Package { meta, spine })
}
