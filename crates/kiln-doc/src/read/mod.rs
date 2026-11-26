//! Readers: bytes of a document file in, a [`Document`] out.

pub mod docx;
pub mod epub;
pub(crate) mod flow;
pub mod html;
pub mod md;
pub mod mobi;
pub mod odt;
pub mod pdf;
pub mod rtf;
pub mod txt;

use std::path::Path;

use crate::error::{Error, Result};
use crate::limits::{
    MAX_BLOCKS, MAX_IMAGE_REFERENCE_BYTES, MAX_INPUT_BYTES, MAX_MEDIA_BYTES, MAX_TABLE_CELLS,
};
use crate::media;
use crate::model::{Block, Document, FloatContent, Inline};
use crate::normalise::{grid_widths, normalise, traverse};

/// Reads a document of the type `ext` from `bytes`. `base_dir` is the folder
/// of the input file; HTML and Markdown pictures are read only from inside it.
/// `cancel` is polled while reading. The result is normalised and is within
/// the limits.
pub fn read(
    bytes: &[u8],
    ext: &str,
    base_dir: Option<&Path>,
    cancel: &dyn Fn() -> bool,
) -> Result<Document> {
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(Error::TooLarge("the input file"));
    }
    if cancel() {
        return Err(Error::Cancelled);
    }
    let resolve = |src: &str| base_dir.and_then(|dir| media::local_picture(dir, src));
    let mut doc = match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "docx" => docx::read_docx(bytes, cancel)?,
        "odt" => odt::read_odt(bytes, cancel)?,
        "rtf" => rtf::read_rtf(bytes, cancel)?,
        "epub" => epub::read_epub(bytes, cancel)?,
        "mobi" | "azw" | "prc" | "azw3" => mobi::read_mobi(bytes, cancel)?,
        "txt" | "text" => txt::read_txt(bytes)?,
        "md" | "markdown" => md::read_md(&crate::text::decode(bytes), &resolve, cancel)?,
        "html" | "htm" | "xhtml" => {
            let mut doc = Document::default();
            html::read_html_with(&html::decode_html(bytes), &resolve, &mut doc, cancel)?;
            doc
        }
        other => return Err(Error::Unsupported(format!("reading .{other} files"))),
    };
    if cancel() {
        return Err(Error::Cancelled);
    }
    check_limits_full(
        &doc,
        MAX_BLOCKS,
        MAX_TABLE_CELLS,
        MAX_MEDIA_BYTES,
        MAX_IMAGE_REFERENCE_BYTES,
        cancel,
    )?;
    normalise(&mut doc);
    Ok(doc)
}

/// Checks a document against the block, table cell and picture byte caps.
/// Blocks are counted at every depth, including those inside notes. The
/// picture references may add up to twice the picture byte cap.
pub fn check_limits(
    doc: &Document,
    max_blocks: usize,
    max_cells: usize,
    max_media: u64,
) -> Result<()> {
    check_limits_full(
        doc,
        max_blocks,
        max_cells,
        max_media,
        max_media.saturating_mul(2),
        &|| false,
    )
}

/// [`check_limits`] with its own cap on the bytes that the picture
/// references add up to, each reference counting the whole picture.
pub fn check_limits_full(
    doc: &Document,
    max_blocks: usize,
    max_cells: usize,
    max_media: u64,
    max_references: u64,
    cancel: &dyn Fn() -> bool,
) -> Result<()> {
    if doc.media.total_bytes() > max_media {
        return Err(Error::TooLarge("it holds too much picture data"));
    }
    count_blocks(&doc.blocks, max_blocks, max_cells, cancel)?;
    if !doc.media.items().is_empty() {
        image_reference_bytes(doc, max_references)?;
    }
    Ok(())
}

/// Adds up the size of the picture behind every picture reference. More than
/// `max` is `TooLarge`.
fn image_reference_bytes(doc: &Document, max: u64) -> Result<()> {
    enum Work<'a> {
        Blocks(&'a [Block]),
        Inlines(&'a [Inline]),
    }
    let mut total = 0u64;
    let mut stack = vec![Work::Blocks(&doc.blocks)];
    while let Some(work) = stack.pop() {
        match work {
            Work::Blocks(list) => {
                for block in list {
                    match block {
                        Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                            stack.push(Work::Inlines(content));
                        }
                        Block::List { items, .. } => {
                            stack.extend(items.iter().map(|i| Work::Blocks(i)));
                        }
                        Block::Table(table) => {
                            stack.push(Work::Inlines(&table.caption));
                            for cell in table.rows.iter().flatten() {
                                stack.push(Work::Blocks(&cell.blocks));
                            }
                        }
                        Block::Quote(inner) => stack.push(Work::Blocks(inner)),
                        Block::Styled { block, .. } => {
                            stack.push(Work::Blocks(std::slice::from_ref(&**block)))
                        }
                        Block::Code { .. } | Block::Rule | Block::PageBreak => {}
                    }
                }
            }
            Work::Inlines(list) => {
                for inline in list {
                    match inline {
                        Inline::Image { media, .. } => {
                            let size = doc.media.get(*media).map_or(0, |m| m.bytes.len() as u64);
                            total = total.saturating_add(size);
                            if total > max {
                                return Err(Error::TooLarge(
                                    "its pictures are used too many times",
                                ));
                            }
                        }
                        Inline::Link { content, .. } | Inline::Span { content, .. } => {
                            stack.push(Work::Inlines(content))
                        }
                        Inline::Note(inner) => stack.push(Work::Blocks(inner)),
                        Inline::Float(f) => match &f.content {
                            FloatContent::Picture { media, .. } => {
                                let size =
                                    doc.media.get(*media).map_or(0, |m| m.bytes.len() as u64);
                                total = total.saturating_add(size);
                                if total > max {
                                    return Err(Error::TooLarge(
                                        "its pictures are used too many times",
                                    ));
                                }
                            }
                            FloatContent::Text(inner) => stack.push(Work::Blocks(inner)),
                            FloatContent::Line { .. } => {}
                        },
                        _ => {}
                    }
                }
            }
        }
    }
    Ok(())
}

/// Counts the blocks, at every depth, and the table cells in `blocks`.
/// More than `max_blocks` blocks or `max_cells` cells is `TooLarge`.
pub(crate) fn count_blocks(
    top: &[Block],
    max_blocks: usize,
    max_cells: usize,
    cancel: &dyn Fn() -> bool,
) -> Result<(usize, usize)> {
    enum Work<'a> {
        Blocks(&'a [Block]),
        Inlines(&'a [Inline]),
    }
    let mut blocks = 0usize;
    let mut cells = 0usize;
    let mut stack = vec![Work::Blocks(top)];
    while let Some(work) = stack.pop() {
        match work {
            Work::Blocks(list) => {
                blocks = blocks.saturating_add(list.len());
                if blocks > max_blocks {
                    return Err(Error::TooLarge("it holds too many blocks"));
                }
                for block in list {
                    match block {
                        Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                            stack.push(Work::Inlines(content));
                        }
                        Block::List { items, .. } => {
                            stack.extend(items.iter().map(|i| Work::Blocks(i)));
                        }
                        Block::Table(table) => {
                            stack.push(Work::Inlines(&table.caption));
                            // The cap counts the padded grid, rows times the
                            // grid width, as the readers and writers lay it out.
                            let width = grid_widths(&table.rows, max_cells - cells, cancel)?
                                .into_iter()
                                .max()
                                .unwrap_or(0);
                            cells = cells.saturating_add(width.saturating_mul(table.rows.len()));
                            if cells > max_cells {
                                return Err(Error::TooLarge("it holds too many table cells"));
                            }
                            for row in &table.rows {
                                stack.extend(row.iter().map(|c| Work::Blocks(&c.blocks)));
                            }
                        }
                        Block::Quote(inner) => stack.push(Work::Blocks(inner)),
                        Block::Styled { block, .. } => {
                            stack.push(Work::Blocks(std::slice::from_ref(&**block)))
                        }
                        Block::Code { .. } | Block::Rule | Block::PageBreak => {}
                    }
                }
            }
            Work::Inlines(list) => {
                for inline in list {
                    match inline {
                        Inline::Link { content, .. } | Inline::Span { content, .. } => {
                            stack.push(Work::Inlines(content))
                        }
                        Inline::Note(inner) => stack.push(Work::Blocks(inner)),
                        Inline::Float(f) => {
                            if let FloatContent::Text(inner) = &f.content {
                                stack.push(Work::Blocks(inner));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    Ok((blocks, cells))
}

/// The bytes of text in `blocks`, at every depth: text runs, code, picture
/// alternative text and the text inside links, notes and tables.
pub(crate) fn text_bytes(blocks: &[Block]) -> u64 {
    enum Work<'a> {
        Blocks(&'a [Block]),
        Inlines(&'a [Inline]),
    }
    let mut total = 0u64;
    let mut stack = vec![Work::Blocks(blocks)];
    while let Some(work) = stack.pop() {
        match work {
            Work::Blocks(list) => {
                for block in list {
                    match block {
                        Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                            stack.push(Work::Inlines(content));
                        }
                        Block::List { items, .. } => {
                            stack.extend(items.iter().map(|i| Work::Blocks(i)));
                        }
                        Block::Table(table) => {
                            stack.push(Work::Inlines(&table.caption));
                            for cell in table.rows.iter().flatten() {
                                stack.push(Work::Blocks(&cell.blocks));
                            }
                        }
                        Block::Quote(inner) => stack.push(Work::Blocks(inner)),
                        Block::Styled { block, .. } => {
                            stack.push(Work::Blocks(std::slice::from_ref(&**block)))
                        }
                        Block::Code { text, .. } => total = total.saturating_add(text.len() as u64),
                        Block::Rule | Block::PageBreak => {}
                    }
                }
            }
            Work::Inlines(list) => {
                for inline in list {
                    match inline {
                        Inline::Text { text, .. } => {
                            total = total.saturating_add(text.len() as u64)
                        }
                        Inline::Image { alt, .. } => total = total.saturating_add(alt.len() as u64),
                        Inline::Link { content, .. } | Inline::Span { content, .. } => {
                            stack.push(Work::Inlines(content))
                        }
                        Inline::Note(inner) => stack.push(Work::Blocks(inner)),
                        Inline::Float(f) => match &f.content {
                            FloatContent::Picture { alt, .. } => {
                                total = total.saturating_add(alt.len() as u64)
                            }
                            FloatContent::Text(inner) => stack.push(Work::Blocks(inner)),
                            FloatContent::Line { .. } => {}
                        },
                        Inline::Break | Inline::Anchor(_) => {}
                    }
                }
            }
        }
    }
    total
}

/// The mark a reader leaves where a note is referred to, until the note's
/// own text is found. [`resolve_notes`] replaces it.
pub(crate) const NOTE_MARK: &str = "\u{1}note:";

/// In a note mark, the text that the link showed follows the label after
/// this, so that a reference to a note that was taken already can show it.
pub(crate) const NOTE_TEXT: char = '\u{2}';

/// Replaces every note mark in `blocks` with the note that `take` gives for
/// its label. A label that `take` has no note for becomes, in brackets, the
/// text of the link that named it, or the label when there was none.
pub(crate) fn resolve_notes(
    blocks: &mut Vec<Block>,
    take: &mut dyn FnMut(&str) -> Option<Vec<Block>>,
) {
    traverse(blocks, &mut |_, _| {}, &mut |inlines, depth, _| {
        for inline in inlines.iter_mut() {
            let Inline::Anchor(name) = inline else {
                continue;
            };
            let Some(rest) = name.strip_prefix(NOTE_MARK) else {
                continue;
            };
            let (label, shown) = rest.rsplit_once(NOTE_TEXT).unwrap_or((rest, ""));
            let note = if depth >= crate::limits::MAX_DEPTH {
                None
            } else {
                take(label)
            };
            *inline = match note {
                Some(note) => Inline::Note(note),
                None => Inline::Text {
                    text: format!("[{}]", if shown.is_empty() { label } else { shown }),
                    style: Default::default(),
                },
            };
        }
    });
}

/// A link target that a document may carry: http, https, mailto or an
/// in-page anchor.
pub(crate) fn clean_href(href: &str) -> Option<String> {
    let href: String = href.trim().chars().filter(|c| !c.is_control()).collect();
    let lower = href.to_ascii_lowercase();
    let ok = lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || (lower.starts_with('#') && lower.len() > 1);
    ok.then_some(href)
}
