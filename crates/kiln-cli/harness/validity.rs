//! The structural check of an EPUB: the mimetype comes first and is stored,
//! the package manifest covers every file, and the spine names manifest items.

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

/// `Err` names the first thing wrong with the EPUB at `path`.
pub fn check_epub(path: &Path) -> Result<(), String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("not a zip: {e}"))?;
    {
        let mut first = zip.by_index(0).map_err(|e| e.to_string())?;
        if first.name() != "mimetype" {
            return Err(format!("the first entry is {}, not mimetype", first.name()));
        }
        if first.compression() != zip::CompressionMethod::Stored {
            return Err("the mimetype is compressed".to_string());
        }
        let mut text = String::new();
        let _ = first.read_to_string(&mut text);
        if text != "application/epub+zip" {
            return Err("the mimetype is not application/epub+zip".to_string());
        }
    }
    let mut read = |name: &str| -> Result<String, String> {
        let mut f = zip
            .by_name(name)
            .map_err(|_| format!("{name} is missing"))?;
        let mut s = String::new();
        f.read_to_string(&mut s).map_err(|e| e.to_string())?;
        Ok(s)
    };
    let container = read("META-INF/container.xml")?;
    let xml = roxmltree::Document::parse(&container).map_err(|e| e.to_string())?;
    let opf_path = xml
        .descendants()
        .find(|n| n.has_tag_name("rootfile"))
        .and_then(|n| n.attribute("full-path"))
        .ok_or("container.xml names no package")?
        .to_string();
    let opf_text = read(&opf_path)?;
    let opf = roxmltree::Document::parse(&opf_text).map_err(|e| e.to_string())?;
    let base = opf_path.rsplit_once('/').map_or("", |(d, _)| d);
    let join = |href: &str| {
        let href = href.split('#').next().unwrap_or("");
        let href = percent_decode(href);
        if base.is_empty() {
            href
        } else {
            format!("{base}/{href}")
        }
    };
    let mut ids = HashSet::new();
    let mut listed = HashSet::new();
    for item in opf.descendants().filter(|n| n.has_tag_name("item")) {
        if let Some(id) = item.attribute("id") {
            ids.insert(id.to_string());
        }
        if let Some(href) = item.attribute("href") {
            listed.insert(join(href));
        }
    }
    for item in opf.descendants().filter(|n| n.has_tag_name("itemref")) {
        let idref = item.attribute("idref").unwrap_or("");
        if !ids.contains(idref) {
            return Err(format!("the spine names {idref}, which the manifest lacks"));
        }
    }
    let names: Vec<String> = zip.file_names().map(str::to_string).collect();
    for name in &names {
        let is_dir = name.ends_with('/');
        if is_dir || name == "mimetype" || name.starts_with("META-INF/") || *name == opf_path {
            continue;
        }
        if !listed.contains(name) {
            return Err(format!("the manifest does not list {name}"));
        }
    }
    for href in &listed {
        if !names.contains(href) {
            return Err(format!(
                "the manifest lists {href}, which is not in the file"
            ));
        }
    }
    Ok(())
}

/// `%20` and its like in a manifest `href`.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
