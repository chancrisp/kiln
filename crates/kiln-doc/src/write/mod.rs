//! Writers: a [`Document`] in, the bytes of a document file out.

pub mod docx;
pub mod epub;
pub mod html;
pub mod md;
pub mod odt;
pub mod rtf;
pub mod txt;

use crate::error::{Error, Result};
use crate::model::{Block, Document, Inline};

/// Writes `doc` as a file of the type `ext`.
pub fn write(doc: &Document, ext: &str) -> Result<Vec<u8>> {
    write_with(doc, ext, &|| false)
}

/// As [`write`], polling `cancel` between pictures where the format converts
/// them.
pub fn write_with(doc: &Document, ext: &str, cancel: &dyn Fn() -> bool) -> Result<Vec<u8>> {
    match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "docx" => Ok(docx::write_docx(doc)),
        "odt" => Ok(odt::write_odt(doc)),
        "rtf" => rtf::write_rtf_with(doc, cancel),
        "epub" => epub::write_epub(doc),
        "txt" | "text" => Ok(txt::write_txt(doc).into_bytes()),
        "md" | "markdown" => Ok(md::write_md(doc).into_bytes()),
        "html" | "htm" => Ok(html::write_html(doc, false).into_bytes()),
        other => Err(Error::Unsupported(format!("writing .{other} files"))),
    }
}

/// The text of some inlines, with no links or marks.
pub(crate) fn plain_inlines(inlines: &[Inline]) -> String {
    let mut out = String::new();
    let mut stack: Vec<&Inline> = inlines.iter().rev().collect();
    while let Some(i) = stack.pop() {
        match i {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::Link { content, .. } | Inline::Span { content, .. } => {
                stack.extend(content.iter().rev())
            }
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::Break => out.push(' '),
            Inline::Note(_) | Inline::Anchor(_) | Inline::Float(_) => {}
        }
    }
    out
}

/// The text of some blocks, one space between blocks.
pub(crate) fn plain_blocks(blocks: &[Block]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut stack: Vec<&Block> = blocks.iter().rev().collect();
    while let Some(b) = stack.pop() {
        match b {
            Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                parts.push(plain_inlines(content));
            }
            Block::Code { text, .. } => parts.push(text.clone()),
            Block::List { items, .. } => stack.extend(items.iter().flatten().rev()),
            Block::Quote(inner) => stack.extend(inner.iter().rev()),
            Block::Styled { block, .. } => stack.push(block),
            Block::Table(t) => {
                stack.extend(
                    t.rows
                        .iter()
                        .flatten()
                        .flat_map(|c| &c.blocks)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev(),
                );
            }
            Block::Rule | Block::PageBreak => {}
        }
    }
    parts.retain(|p| !p.is_empty());
    parts.join(" ")
}
