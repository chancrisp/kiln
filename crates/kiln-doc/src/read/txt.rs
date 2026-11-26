//! Plain text: each line that is not empty becomes a paragraph, except that
//! lines that start with a bullet make a bulleted list.

use crate::error::{Error, Result};
use crate::limits::MAX_BLOCKS;
use crate::model::{Align, Block, Document, Inline};
use crate::text::decode;

/// The characters that a line may start with to be a bulleted item, when a
/// space or tab follows them.
const BULLETS: [char; 9] = [
    '\u{2022}', '\u{2023}', '\u{25E6}', '\u{25AA}', '\u{25CF}', '\u{25A0}', '\u{25CB}', '\u{25AB}',
    '\u{2043}',
];

/// The text of a bulleted item, when `line` is one.
fn bulleted(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix(BULLETS)?;
    rest.starts_with([' ', '\t'])
        .then(|| rest.trim())
        .filter(|item| !item.is_empty())
}

fn paragraph(text: &str) -> Block {
    Block::Paragraph {
        content: vec![Inline::Text {
            text: text.to_owned(),
            style: Default::default(),
        }],
        align: Align::Left,
    }
}

/// Reads a plain text file. A file of more than [`MAX_BLOCKS`] lines is
/// refused as it is read. A run of lines that start with a bullet is one
/// list, and a blank line inside it does not end it.
pub fn read_txt(bytes: &[u8]) -> Result<Document> {
    let text = decode(bytes);
    let mut doc = Document::default();
    let mut lines = 0usize;
    for line in text.split(['\n', '\r']) {
        let line: String = line.chars().filter(|&c| c != '\0').collect();
        if line.trim().is_empty() {
            continue;
        }
        lines += 1;
        if lines > MAX_BLOCKS {
            return Err(Error::TooLarge("it holds too many blocks"));
        }
        match bulleted(&line) {
            Some(item) => match doc.blocks.last_mut() {
                Some(Block::List {
                    ordered: None,
                    items,
                }) => items.push(vec![paragraph(item)]),
                _ => doc.blocks.push(Block::List {
                    ordered: None,
                    items: vec![vec![paragraph(item)]],
                }),
            },
            None => doc.blocks.push(paragraph(&line)),
        }
    }
    Ok(doc)
}
