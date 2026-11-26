//! Tests of the RTF reader and writer.

#![allow(clippy::field_reassign_with_default)]

#[path = "common/mod.rs"]
mod common;
#[path = "rtf/reading.rs"]
mod reading;
#[path = "rtf/writing.rs"]
mod writing;

use std::path::PathBuf;

use kiln_doc::model::{Block, Document, Inline};
use kiln_doc::read::read;

pub fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub fn no_cancel() -> bool {
    false
}

pub fn read_rtf(bytes: &[u8]) -> Document {
    read(bytes, "rtf", None, &no_cancel).unwrap()
}

/// Reads `{\rtf1\ansi <body>}`.
pub fn body(body: &str) -> Document {
    read_rtf(format!("{{\\rtf1\\ansi {body}}}").as_bytes())
}

pub fn plain(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|i| match i {
            Inline::Text { text, .. } => text.clone(),
            Inline::Link { content, .. } => plain(content),
            Inline::Image { alt, .. } => alt.clone(),
            Inline::Break => "\n".to_string(),
            _ => String::new(),
        })
        .collect()
}

pub fn blocks_text(blocks: &[Block]) -> String {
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

pub fn has_image(blocks: &[Block]) -> bool {
    blocks.iter().any(|b| match b {
        Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
            content.iter().any(|i| matches!(i, Inline::Image { .. }))
        }
        Block::List { items, .. } => items.iter().any(|i| has_image(i)),
        Block::Quote(inner) => has_image(inner),
        Block::Table(t) => t.rows.iter().flatten().any(|c| has_image(&c.blocks)),
        _ => false,
    })
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
