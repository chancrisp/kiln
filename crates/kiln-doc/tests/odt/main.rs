//! Tests of the ODT reader and writer.

#![allow(clippy::field_reassign_with_default)]

#[path = "../common/mod.rs"]
mod common;
mod reading;
mod writing;

use std::path::PathBuf;

use kiln_doc::model::{Block, Document, Inline};
use kiln_doc::read::read;
use kiln_doc::zipped::Writer;

const NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:dc="http://purl.org/dc/elements/1.1/""#;

fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn no_cancel() -> bool {
    false
}

fn read_odt(bytes: &[u8]) -> Document {
    read(bytes, "odt", None, &no_cancel).unwrap()
}

fn content(auto: &str, body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content {NS} office:version="1.3"><office:automatic-styles>{auto}</office:automatic-styles><office:body><office:text>{body}</office:text></office:body></office:document-content>"#
    )
}

/// A package with the given `content.xml` and extra parts.
fn package(content: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = Writer::new();
    zip.stored("mimetype", b"application/vnd.oasis.opendocument.text");
    zip.deflated("content.xml", content.as_bytes());
    for (name, data) in extra {
        zip.deflated(name, data);
    }
    zip.finish()
}

fn odt(auto: &str, body: &str) -> Vec<u8> {
    package(&content(auto, body), &[])
}

fn plain(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|i| match i {
            Inline::Text { text, .. } => text.clone(),
            Inline::Link { content, .. } => plain(content),
            Inline::Image { alt, .. } => alt.clone(),
            _ => String::new(),
        })
        .collect()
}

fn blocks_text(blocks: &[Block]) -> String {
    let mut out = String::new();
    for b in blocks {
        match b {
            Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                out.push_str(&plain(content));
                out.push('|');
            }
            Block::List { items, .. } => {
                for item in items {
                    out.push_str(&blocks_text(item));
                }
            }
            Block::Quote(inner) => out.push_str(&blocks_text(inner)),
            Block::Table(t) => {
                for row in &t.rows {
                    for cell in row {
                        out.push_str(&blocks_text(&cell.blocks));
                    }
                }
            }
            Block::Code { text, .. } => {
                out.push_str(text);
                out.push('|');
            }
            _ => {}
        }
    }
    out
}

fn first_inlines(doc: &Document) -> &[Inline] {
    match &doc.blocks[0] {
        Block::Paragraph { content, .. } | Block::Heading { content, .. } => content,
        other => panic!("{other:?}"),
    }
}

fn p(s: &str) -> String {
    format!("<text:p>{s}</text:p>")
}
