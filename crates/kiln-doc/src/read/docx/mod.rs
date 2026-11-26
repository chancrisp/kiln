//! DOCX, read from the zip package with the guarded zip and XML primitives.
//!
//! The reader keeps what the model holds: headings, paragraphs, lists,
//! tables, quotes, code, pictures, links, notes and page setup. A picture is
//! read only from inside the package, and an external relationship is never
//! followed. Nothing that the file contains is run.

mod body;
mod inline;
mod numbering;
mod ooxml;
mod package;
mod styles;

use std::collections::HashMap;

use roxmltree::{Document as Xml, Node};

use super::flow::Flow;
use crate::error::{Error, Result};
use crate::limits::{MAX_BLOCKS, MAX_TABLE_CELLS};
use crate::model::{Document, Media};
use crate::xml;
use crate::zipped::Archive;
use body::{note_index, Reader};
use numbering::Numbering;
use ooxml::is;
use package::{parse_rels, rels_path, resolve_target, split_dir, Rels};
use styles::Styles;

/// The first bytes of an OLE compound file, which is what a password-protected
/// OOXML file is.
const OLE: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// The caps that the reader stops at while it builds blocks.
#[derive(Clone, Copy)]
pub(crate) struct Caps {
    pub(crate) blocks: usize,
    pub(crate) cells: usize,
    /// Bytes of text that repeated ODT rows and cells may copy.
    pub(crate) text: u64,
}

/// Reads a DOCX file. `cancel` is polled while the body is read.
pub fn read_docx(bytes: &[u8], cancel: &dyn Fn() -> bool) -> Result<Document> {
    let caps = Caps {
        blocks: MAX_BLOCKS,
        cells: MAX_TABLE_CELLS,
        text: crate::limits::MAX_REPEAT_TEXT_BYTES,
    };
    read_docx_with(bytes, cancel, caps)
}

/// Reads a DOCX file with the given caps, which tests make small.
pub(crate) fn read_docx_with(
    bytes: &[u8],
    cancel: &dyn Fn() -> bool,
    caps: Caps,
) -> Result<Document> {
    if bytes.starts_with(&OLE) {
        return Err(ole_error(bytes));
    }
    let mut zip = Archive::open(bytes)?;
    let root_rels = match load(&mut zip, "_rels/.rels")? {
        Some(text) => parse_rels(&text)?,
        None => Rels::default(),
    };
    let doc_path = root_rels
        .find("/officeDocument")
        .and_then(|r| resolve_target("", &r.target))
        .unwrap_or_else(|| "word/document.xml".to_string());
    let Some(doc_text) = load(&mut zip, &doc_path)? else {
        return Err(Error::Damaged("the file has no document part".into()));
    };
    let dir = split_dir(&doc_path).to_string();
    let doc_rels = match load(&mut zip, &rels_path(&doc_path))? {
        Some(text) => parse_rels(&text)?,
        None => Rels::default(),
    };
    let part = |rels: &Rels, suffix: &str, default: &str| -> String {
        rels.find(suffix)
            .and_then(|r| resolve_target(&dir, &r.target))
            .unwrap_or_else(|| format!("{dir}{default}"))
    };
    let styles_text = load(&mut zip, &part(&doc_rels, "/styles", "styles.xml"))?;
    let numbering_text = load(&mut zip, &part(&doc_rels, "/numbering", "numbering.xml"))?;
    let note_paths = [
        part(&doc_rels, "/footnotes", "footnotes.xml"),
        part(&doc_rels, "/endnotes", "endnotes.xml"),
    ];
    let note_texts = [
        load(&mut zip, &note_paths[0])?,
        load(&mut zip, &note_paths[1])?,
    ];
    let mut note_rels = [Rels::default(), Rels::default()];
    for (i, path) in note_paths.iter().enumerate() {
        if note_texts[i].is_some() {
            if let Some(text) = load(&mut zip, &rels_path(path))? {
                note_rels[i] = parse_rels(&text)?;
            }
        }
    }
    let core_path = root_rels
        .find("/core-properties")
        .and_then(|r| resolve_target("", &r.target))
        .unwrap_or_else(|| "docProps/core.xml".to_string());
    let core_text = load(&mut zip, &core_path)?;
    if cancel() {
        return Err(Error::Cancelled);
    }

    let doc_xml = xml::parse(&doc_text)?;
    let styles_xml = styles_text.as_deref().map(xml::parse).transpose()?;
    let numbering_xml = numbering_text.as_deref().map(xml::parse).transpose()?;
    let note_xml = [
        note_texts[0].as_deref().map(xml::parse).transpose()?,
        note_texts[1].as_deref().map(xml::parse).transpose()?,
    ];
    let core_xml = core_text.as_deref().map(xml::parse).transpose()?;

    let body_root = doc_xml.root_element();
    if body_root.tag_name().name() != "document" {
        return Err(Error::Damaged("the document part is not a document".into()));
    }
    let [foot_rels, end_rels] = note_rels;
    let mut reader = Reader {
        zip: &mut zip,
        cancel,
        styles: styles_xml
            .as_ref()
            .map_or_else(Styles::default, Styles::parse),
        numbering: numbering_xml
            .as_ref()
            .map_or_else(Numbering::default, Numbering::parse),
        rels: [doc_rels, foot_rels, end_rels],
        dirs: [
            dir.clone(),
            split_dir(&note_paths[0]).to_string(),
            split_dir(&note_paths[1]).to_string(),
        ],
        part: 0,
        in_note: false,
        counters: Default::default(),
        noted: Default::default(),
        note_docs: [note_xml[0].as_ref(), note_xml[1].as_ref()],
        note_ids: [
            note_index(note_xml[0].as_ref()),
            note_index(note_xml[1].as_ref()),
        ],
        media: Media::default(),
        pictures: HashMap::new(),
        pending: Vec::new(),
        boxes: Vec::new(),
        depth: 0,
        page: None,
        first_title: None,
        blocks: 0,
        cells: 0,
        ticks: 0,
        caps,
    };
    let mut flow = Flow::default();
    let Some(body) = body_root.children().find(|n| is(*n, "body")) else {
        return Err(Error::Unsupported(
            "a Word document that is not in the Transitional OOXML namespace".into(),
        ));
    };
    reader.container(body, 1, &mut flow)?;
    let blocks = flow.finish();
    let mut doc = Document {
        blocks,
        media: reader.media,
        page: reader.page,
        ..Document::default()
    };
    if let Some(core) = &core_xml {
        read_core(core, &mut doc);
    }
    if doc.meta.title.is_none() {
        doc.meta.title = reader.first_title;
    }
    if doc.meta.language.is_none() {
        doc.meta.language = reader.styles.lang.clone();
    }
    Ok(doc)
}

fn ole_error(bytes: &[u8]) -> Error {
    let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
    if !has(&utf16("EncryptedPackage")) && has(&utf16("WordDocument")) {
        Error::Unsupported("a Word 97-2003 file with the name of a DOCX file".into())
    } else {
        Error::Protected
    }
}

fn load(zip: &mut Archive<'_>, path: &str) -> Result<Option<String>> {
    Ok(zip.read(path)?.map(|b| crate::text::decode(&b)))
}

fn read_core(core: &Xml<'_>, doc: &mut Document) {
    for n in core.root_element().children().filter(Node::is_element) {
        let text = n.text().unwrap_or("").trim();
        if text.is_empty() {
            continue;
        }
        match n.tag_name().name() {
            "title" => doc.meta.title = Some(text.to_string()),
            "creator" => {
                doc.meta.authors = text
                    .split(';')
                    .map(str::trim)
                    .filter(|a| !a.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            "language" => doc.meta.language = Some(text.to_string()),
            "created" => doc.meta.date = Some(text.to_string()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zipped::Writer;

    fn package(body: &str) -> Vec<u8> {
        let mut zip = Writer::new();
        zip.deflated(
            "word/document.xml",
            format!(
                "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{body}</w:body></w:document>"
            )
            .as_bytes(),
        );
        zip.finish()
    }

    fn read(body: &str, blocks: usize, cells: usize) -> Result<Document> {
        read_docx_with(
            &package(body),
            &|| false,
            Caps {
                blocks,
                cells,
                text: u64::MAX,
            },
        )
    }

    #[test]
    fn the_block_cap_stops_the_read_at_the_cap() {
        let para = "<w:p><w:r><w:t>x</w:t></w:r></w:p>";
        assert_eq!(read(&para.repeat(10), 10, 10).unwrap().blocks.len(), 10);
        assert!(matches!(
            read(&para.repeat(11), 10, 10),
            Err(Error::TooLarge(_))
        ));
        // Blocks inside a table cell count too.
        let table = format!(
            "<w:tbl><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>",
            para.repeat(11)
        );
        assert!(matches!(read(&table, 10, 10), Err(Error::TooLarge(_))));
    }

    #[test]
    fn the_cell_cap_stops_the_read_at_the_cap() {
        let cell = "<w:tc><w:p/></w:tc>";
        let table = |n: usize| format!("<w:tbl><w:tr>{}</w:tr></w:tbl>", cell.repeat(n));
        assert!(read(&table(5), 100, 5).is_ok());
        assert!(matches!(read(&table(6), 100, 5), Err(Error::TooLarge(_))));
    }
}
