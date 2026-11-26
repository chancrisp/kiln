//! Plain text writer: one line per paragraph, with no wrapping.

use super::{plain_blocks, plain_inlines};
use crate::model::{Block, Document, Inline, Table};

/// A table wider than this many characters is written one tab-separated line
/// per row.
const MAX_TABLE_WIDTH: usize = 120;

/// Writes `doc` as plain text.
pub fn write_txt(doc: &Document) -> String {
    let flat = crate::model::without_floats(doc);
    let doc = flat.as_ref().unwrap_or(doc);
    let mut w = Txt { notes: Vec::new() };
    let mut lines = Vec::new();
    w.blocks(&doc.blocks, &mut lines);
    let mut i = 0;
    let mut note_lines: Vec<String> = Vec::new();
    while i < w.notes.len() {
        let blocks = w.notes[i];
        let mut inner = Vec::new();
        w.blocks(blocks, &mut inner);
        let marker = format!("[{}] ", i + 1);
        let pad = " ".repeat(marker.len());
        for (n, line) in inner.into_iter().enumerate() {
            note_lines.push(if n == 0 {
                format!("{marker}{line}")
            } else if line.is_empty() {
                line
            } else {
                format!("{pad}{line}")
            });
        }
        i += 1;
    }
    if !note_lines.is_empty() {
        blank(&mut lines);
        lines.extend(note_lines);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    while lines.first().is_some_and(|l| l.is_empty()) {
        lines.remove(0);
    }
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn blank(lines: &mut Vec<String>) {
    if lines.last().is_some_and(|l| !l.is_empty()) {
        lines.push(String::new());
    }
}

struct Txt<'a> {
    notes: Vec<&'a [Block]>,
}

impl<'a> Txt<'a> {
    fn blocks(&mut self, blocks: &'a [Block], out: &mut Vec<String>) {
        for block in blocks {
            match block.plain() {
                Block::Styled { .. } => {}
                Block::Heading { content, .. } => {
                    blank(out);
                    self.push_text(content, out);
                    out.push(String::new());
                }
                Block::Paragraph { content, .. } => self.push_text(content, out),
                Block::List { ordered, items } => {
                    for (i, item) in items.iter().enumerate() {
                        let marker = match ordered {
                            Some(o) => format!("{}. ", u64::from(o.start) + i as u64),
                            None => "- ".to_string(),
                        };
                        let mut inner = Vec::new();
                        self.blocks(item, &mut inner);
                        while inner.first().is_some_and(|l| l.is_empty()) {
                            inner.remove(0);
                        }
                        let pad = " ".repeat(marker.len());
                        if inner.is_empty() {
                            out.push(marker.trim_end().to_string());
                        }
                        for (n, line) in inner.into_iter().enumerate() {
                            out.push(if n == 0 {
                                format!("{marker}{line}")
                            } else if line.is_empty() {
                                line
                            } else {
                                format!("{pad}{line}")
                            });
                        }
                    }
                }
                Block::Table(table) => {
                    blank(out);
                    self.table(table, out);
                    out.push(String::new());
                }
                Block::Quote(inner) => {
                    let mut lines = Vec::new();
                    self.blocks(inner, &mut lines);
                    for line in lines {
                        out.push(if line.is_empty() {
                            ">".to_string()
                        } else {
                            format!("> {line}")
                        });
                    }
                }
                Block::Code { text, .. } => {
                    blank(out);
                    out.extend(text.split('\n').map(str::to_string));
                    out.push(String::new());
                }
                Block::Rule => {
                    blank(out);
                    out.push("---".to_string());
                    out.push(String::new());
                }
                Block::PageBreak => {}
            }
        }
    }

    /// Writes a paragraph's text; a line break starts a new line.
    fn push_text(&mut self, content: &'a [Inline], out: &mut Vec<String>) {
        let mut line = String::new();
        self.inlines(content, &mut line, out);
        out.push(line);
    }

    fn inlines(&mut self, content: &'a [Inline], line: &mut String, out: &mut Vec<String>) {
        for inline in content {
            match inline {
                Inline::Float(_) => {} // Floats are made what they hold before a document gets here.
                Inline::Span { content, .. } => self.inlines(content, line, out),
                Inline::Text { text, .. } => line.push_str(&text.replace(['\n', '\r'], " ")),
                Inline::Link { href, content } => {
                    let text = plain_inlines(content);
                    self.inlines(content, line, out);
                    let bare = href.strip_prefix("mailto:").unwrap_or(href);
                    if !href.starts_with('#') && text != *href && text != bare {
                        line.push_str(&format!(" ({href})"));
                    }
                }
                Inline::Image { alt, .. } => line.push_str(alt),
                Inline::Break => out.push(std::mem::take(line)),
                Inline::Note(blocks) => {
                    self.notes.push(blocks);
                    line.push_str(&format!("[{}]", self.notes.len()));
                }
                Inline::Anchor(_) => {}
            }
        }
    }

    fn table(&mut self, table: &Table, out: &mut Vec<String>) {
        let rows: Vec<Vec<String>> = table
            .rows
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| plain_blocks(&c.blocks).replace(['\t', '\n'], " "))
                    .collect()
            })
            .collect();
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut widths = vec![0usize; columns];
        for row in &rows {
            for (i, cell) in row.iter().enumerate() {
                widths[i] = widths[i].max(cell.chars().count());
            }
        }
        let total = widths.iter().sum::<usize>() + 2 * columns.saturating_sub(1);
        if !table.caption.is_empty() {
            out.push(plain_inlines(&table.caption));
        }
        for row in rows {
            if total > MAX_TABLE_WIDTH {
                out.push(row.join("\t"));
            } else {
                let mut line = String::new();
                for (i, cell) in row.iter().enumerate() {
                    line.push_str(cell);
                    if i + 1 < row.len() {
                        let pad = widths[i] - cell.chars().count() + 2;
                        line.extend(std::iter::repeat_n(' ', pad));
                    }
                }
                out.push(line.trim_end().to_string());
            }
        }
    }
}
