//! EPUB, read from the zip package.
//!
//! `META-INF/container.xml` leads to the package document, whose spine gives
//! the chapters. Each chapter goes through the HTML reader, with pictures
//! resolved against the chapter's own folder and kept inside the package.
//! Between two chapters the model holds a page break. The caps on blocks,
//! table cells and pictures count the whole book. A book with copy protection
//! is `Protected`.

mod notes;
mod package;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::HashSet;

use super::count_blocks;
use super::html::{decode_html, read_html_hooked, Hooks};
use crate::error::{Error, Result};
use crate::limits::{MAX_BLOCKS, MAX_MEDIA_BYTES, MAX_TABLE_CELLS};
use crate::model::{Block, Document};
use crate::write::plain_inlines;
use crate::zipped::Archive;
use notes::Notes;
use package::{resolve, split_dir};

/// The caps that the reader stops at, for the whole book.
#[derive(Clone, Copy)]
pub(crate) struct Caps {
    pub(crate) blocks: usize,
    pub(crate) cells: usize,
    pub(crate) media: u64,
}

/// Reads an EPUB file. `cancel` is polled before each chapter and while a
/// chapter is read.
pub fn read_epub(bytes: &[u8], cancel: &dyn Fn() -> bool) -> Result<Document> {
    let caps = Caps {
        blocks: MAX_BLOCKS,
        cells: MAX_TABLE_CELLS,
        media: MAX_MEDIA_BYTES,
    };
    read_epub_with(bytes, cancel, caps)
}

/// Reads an EPUB file with the given caps, which tests make small.
pub(crate) fn read_epub_with(
    bytes: &[u8],
    cancel: &dyn Fn() -> bool,
    caps: Caps,
) -> Result<Document> {
    if cancel() {
        return Err(Error::Cancelled);
    }
    let mut zip = Archive::open(bytes)?;
    let package = package::read(&mut zip)?;
    let names: HashSet<String> = zip.names().into_iter().collect();
    let zip = RefCell::new(zip);
    let notes = Notes::new(&zip, &names);

    let mut doc = Document::default();
    let mut used_blocks = 0usize;
    let mut used_cells = 0usize;
    for path in &package.spine {
        if cancel() {
            return Err(Error::Cancelled);
        }
        let data = zip
            .borrow_mut()
            .read(path)?
            .ok_or_else(|| Error::Damaged("a chapter is missing from the package".into()))?;
        let text = decode_html(&data);
        drop(data);
        let dir = split_dir(path);
        let resolve_picture = |src: &str| {
            let full = resolve(dir, src)?;
            let bytes = zip.borrow_mut().read(&full).ok().flatten()?;
            Some((String::new(), bytes))
        };
        let note = |href: &str| notes.note(dir, href);
        let link = |href: &str| notes.link(dir, href);
        let is_note = |id: &str| notes.is_note(path, id);
        let hooks = Hooks {
            note: &note,
            is_note: &is_note,
            link: &link,
        };
        // The chapter is read into a document of its own that takes over the
        // book's pictures, so that its title and language do not leak into
        // the book's.
        let mut chapter = Document {
            media: std::mem::take(&mut doc.media),
            ..Document::default()
        };
        let read = read_html_hooked(&text, &resolve_picture, &mut chapter, cancel, Some(&hooks));
        doc.media = std::mem::take(&mut chapter.media);
        read?;
        if doc.media.total_bytes() > caps.media {
            return Err(Error::TooLarge("it holds too much picture data"));
        }
        if chapter.blocks.is_empty() {
            continue;
        }
        let join = !doc.blocks.is_empty()
            && !matches!(doc.blocks.last(), Some(Block::PageBreak))
            && !matches!(chapter.blocks.first(), Some(Block::PageBreak));
        let (blocks, cells) = count_blocks(
            &chapter.blocks,
            caps.blocks.saturating_sub(used_blocks + usize::from(join)),
            caps.cells.saturating_sub(used_cells),
            cancel,
        )?;
        used_blocks += blocks + usize::from(join);
        used_cells += cells;
        if join {
            doc.blocks.push(Block::PageBreak);
        }
        doc.blocks.append(&mut chapter.blocks);
    }

    doc.meta = package.meta;
    if doc.meta.title.is_none() {
        doc.meta.title = doc
            .blocks
            .iter()
            .find_map(|b| match b {
                Block::Heading { content, .. } => Some(plain_inlines(content).trim().to_string()),
                _ => None,
            })
            .filter(|t| !t.is_empty());
    }
    Ok(doc)
}
