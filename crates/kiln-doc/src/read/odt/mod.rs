//! ODT, read from the zip package with the guarded zip and XML primitives.
//!
//! The reader keeps what the model holds: headings, paragraphs, lists,
//! tables, quotes, code, pictures, links, notes and page setup. A picture is
//! read only from inside the package, and nothing outside it is ever
//! resolved. Nothing that the file contains is run.

mod body;
mod inline;
mod ns;
mod package;
mod styles;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use roxmltree::Document as Xml;

use super::docx::Caps;
use super::flow::Flow;
use crate::error::{Error, Result};
use crate::limits::{MAX_BLOCKS, MAX_TABLE_CELLS};
use crate::model::{Document, Media};
use crate::xml;
use crate::zipped::Archive;
use body::{Ctx, Reader};
use ns::*;
use styles::{page_setup, Styles};

/// The type of file that this reader reads.
const MIME: &str = "application/vnd.oasis.opendocument.text";

/// Reads an ODT file. `cancel` is polled while the body is read.
pub fn read_odt(bytes: &[u8], cancel: &dyn Fn() -> bool) -> Result<Document> {
    let caps = Caps {
        blocks: MAX_BLOCKS,
        cells: MAX_TABLE_CELLS,
        text: crate::limits::MAX_REPEAT_TEXT_BYTES,
    };
    read_odt_with(bytes, cancel, caps)
}

fn load(zip: &mut Archive<'_>, path: &str) -> Result<Option<String>> {
    Ok(zip.read(path)?.map(|b| crate::text::decode(&b)))
}

/// Reads an ODT file with the given caps, which tests make small.
pub(crate) fn read_odt_with(
    bytes: &[u8],
    cancel: &dyn Fn() -> bool,
    caps: Caps,
) -> Result<Document> {
    let mut zip = Archive::open(bytes)?;
    if let Some(text) = load(&mut zip, "META-INF/manifest.xml")? {
        package::check_manifest(&text)?;
    }
    if let Some(kind) = load(&mut zip, "mimetype")? {
        let kind = kind.trim();
        if kind.starts_with("application/vnd.oasis.opendocument.") && !kind.starts_with(MIME) {
            return Err(Error::Unsupported(format!(
                "a {kind} file as a text document"
            )));
        }
    }
    let Some(content_text) = load(&mut zip, "content.xml")? else {
        return Err(Error::Damaged("the file has no content part".into()));
    };
    let styles_text = load(&mut zip, "styles.xml")?;
    let meta_text = load(&mut zip, "meta.xml")?;
    if cancel() {
        return Err(Error::Cancelled);
    }

    let content = xml::parse(&content_text)?;
    let styles_xml = styles_text.as_deref().map(xml::parse).transpose()?;
    let meta_xml = meta_text.as_deref().map(xml::parse).transpose()?;

    let root = content.root_element();
    if !is(root, OFFICE, "document-content") {
        return Err(Error::Damaged("the content part is not a document".into()));
    }
    let Some(body) = child(root, OFFICE, "body") else {
        return Err(Error::Damaged("the content part has no body".into()));
    };
    let Some(text) = child(body, OFFICE, "text") else {
        return Err(Error::Unsupported(
            "a file that is not a text document".into(),
        ));
    };

    let mut parts: Vec<&Xml<'_>> = Vec::new();
    if let Some(s) = &styles_xml {
        parts.push(s);
    }
    parts.push(&content);
    let mut reader = Reader {
        zip: &mut zip,
        cancel,
        styles: Styles::parse(&parts),
        media: Media::default(),
        pictures: HashMap::new(),
        pending: Vec::new(),
        first_title: None,
        in_note: false,
        text_copied: 0,
        boxes: Vec::new(),
        list_next: HashMap::new(),
        list_ids: HashMap::new(),
        blocks: 0,
        cells: 0,
        ticks: 0,
        caps,
    };
    let mut flow = Flow::default();
    let ctx = Ctx {
        depth: 1,
        level: 0,
        list: None,
    };
    reader.container(text, ctx, &mut flow)?;
    let blocks = flow.finish();
    let mut doc = Document {
        blocks,
        media: reader.media,
        page: page_setup(styles_xml.as_ref(), &parts),
        ..Document::default()
    };
    if let Some(meta) = &meta_xml {
        read_meta(meta, &mut doc);
    }
    if doc.meta.title.is_none() {
        doc.meta.title = reader.first_title;
    }
    Ok(doc)
}

fn read_meta(meta: &Xml<'_>, doc: &mut Document) {
    let Some(m) = child(meta.root_element(), OFFICE, "meta") else {
        return;
    };
    let text = |ns: &str, name: &str| child(m, ns, name).map(own_text).filter(|t| !t.is_empty());
    doc.meta.title = text(DC, "title");
    doc.meta.language = text(DC, "language");
    doc.meta.date = text(META, "creation-date").or_else(|| text(DC, "date"));
    if let Some(authors) = text(DC, "creator").or_else(|| text(META, "initial-creator")) {
        doc.meta.authors = authors
            .split(';')
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map(str::to_string)
            .collect();
    }
}
