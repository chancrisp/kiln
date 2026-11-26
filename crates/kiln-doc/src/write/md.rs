//! Markdown writer: CommonMark with GFM tables, strike-through and footnotes.
//! Text is escaped so that it reads back as the same text. A table whose
//! cells are not all one paragraph of inline text, or that has spans, is
//! written as an HTML block. Pictures are `data:` URIs, so the file stands
//! alone.

use std::fmt::Write as _;

use super::html::{escape_attr, HtmlWriter};
use crate::media::to_data_uri;
use crate::model::{Align, Block, Cell, Document, Inline, Media, Style, Table};

/// Writes `doc` as Markdown.
pub fn write_md(doc: &Document) -> String {
    let flat = crate::model::without_floats(doc);
    let doc = flat.as_ref().unwrap_or(doc);
    let mut w = Md {
        media: &doc.media,
        notes: Vec::new(),
        cell: false,
    };
    let mut out = String::new();
    let title = doc
        .meta
        .title
        .as_deref()
        .filter(|t| !t.is_empty() && !doc.meta.title_is_fallback);
    if title.is_some() || !doc.meta.authors.is_empty() {
        out.push_str("---\n");
        if let Some(t) = title {
            let _ = writeln!(out, "title: {}", yaml_quote(t));
        }
        match doc.meta.authors.as_slice() {
            [] => {}
            [one] => {
                let _ = writeln!(out, "author: {}", yaml_quote(one));
            }
            many => {
                out.push_str("author:\n");
                for a in many {
                    let _ = writeln!(out, "  - {}", yaml_quote(a));
                }
            }
        }
        out.push_str("---\n\n");
    }
    let mut body = w.blocks(&doc.blocks);
    let mut i = 0;
    let mut defs: Vec<String> = Vec::new();
    // Writing a note may add more notes, so the list is read by index.
    while i < w.notes.len() {
        let inner = w.blocks(w.notes[i]);
        let mut text = format!("[^{}]: ", i + 1);
        for (n, line) in inner.lines().enumerate() {
            if n > 0 {
                text.push('\n');
                if !line.is_empty() {
                    text.push_str("    ");
                }
            }
            text.push_str(line);
        }
        defs.push(text);
        i += 1;
    }
    if !defs.is_empty() {
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        body.push_str(&defs.join("\n\n"));
    }
    if body.is_empty() {
        return if out.is_empty() {
            out
        } else {
            out.trim_end().to_string() + "\n"
        };
    }
    out.push_str(&body);
    out.push('\n');
    out
}

fn yaml_quote(s: &str) -> String {
    let s = s.replace(['\n', '\r'], " ");
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

struct Md<'a> {
    media: &'a Media,
    notes: Vec<&'a [Block]>,
    /// Whether the inlines being written sit in a table cell.
    cell: bool,
}

impl<'a> Md<'a> {
    fn blocks(&mut self, blocks: &'a [Block]) -> String {
        let mut parts: Vec<String> = Vec::new();
        // The kind and marker of the list just written, so that a list that
        // follows it does not join it.
        let mut prev_list: Option<(bool, bool)> = None;
        for block in blocks {
            let mut this_list = None;
            let text = match block.plain() {
                Block::Styled { .. } => continue,
                Block::Heading { level, content, .. } => {
                    let mut line = "#".repeat(usize::from((*level).clamp(1, 6)));
                    line.push(' ');
                    line.push_str(&self.inlines(content).replace("\\\n", " "));
                    line
                }
                Block::Paragraph { content, .. } => {
                    let mut text = self.inlines(content);
                    if text.is_empty() {
                        continue;
                    }
                    if let Some(rest) = text.strip_prefix(' ') {
                        text = format!("&#32;{rest}");
                    } else if let Some(rest) = text.strip_prefix('\t') {
                        text = format!("&#9;{rest}");
                    }
                    text
                }
                Block::List { ordered, items } => {
                    let is_ordered = ordered.is_some();
                    let alt = match prev_list {
                        Some((o, a)) if o == is_ordered => !a,
                        _ => false,
                    };
                    this_list = Some((is_ordered, alt));
                    self.list(ordered.map(|o| o.start), alt, items)
                }
                Block::Table(table) => {
                    let text = self.table(table);
                    if text.is_empty() {
                        continue;
                    }
                    text
                }
                Block::Quote(inner) => {
                    let inner = self.blocks(inner);
                    if inner.is_empty() {
                        ">".to_string()
                    } else {
                        inner
                            .lines()
                            .map(|l| {
                                if l.is_empty() {
                                    ">".to_string()
                                } else {
                                    format!("> {l}")
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    }
                }
                Block::Code { text, lang } => {
                    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
                    let fence = "`".repeat(longest.max(2) + 1);
                    let info: String = lang
                        .as_deref()
                        .unwrap_or("")
                        .chars()
                        .filter(|c| !c.is_whitespace() && *c != '`')
                        .collect();
                    format!("{fence}{info}\n{text}\n{fence}")
                }
                Block::Rule => "***".to_string(),
                Block::PageBreak => continue,
            };
            prev_list = this_list;
            parts.push(text);
        }
        parts.join("\n\n")
    }

    fn list(&mut self, start: Option<u32>, alt: bool, items: &'a [Vec<Block>]) -> String {
        let mut rendered: Vec<String> = Vec::new();
        let mut loose = false;
        for (i, item) in items.iter().enumerate() {
            let marker = match start {
                Some(s) => format!(
                    "{}{} ",
                    u64::from(s) + i as u64,
                    if alt { ')' } else { '.' }
                ),
                None => (if alt { "* " } else { "- " }).to_string(),
            };
            let inner = self.blocks(item);
            loose |= inner.contains("\n\n");
            let pad = " ".repeat(marker.len());
            let mut text = String::new();
            if inner.is_empty() {
                text.push_str(marker.trim_end());
            }
            for (n, line) in inner.lines().enumerate() {
                if n == 0 {
                    text.push_str(&marker);
                } else {
                    text.push('\n');
                    if !line.is_empty() {
                        text.push_str(&pad);
                    }
                }
                text.push_str(line);
            }
            rendered.push(text);
        }
        rendered.join(if loose { "\n\n" } else { "\n" })
    }

    fn table(&mut self, table: &'a Table) -> String {
        if table.rows.is_empty() {
            return String::new();
        }
        let simple = table.head_rows <= 1
            && table.rows.iter().flatten().all(|c| {
                c.col_span == 1
                    && c.row_span == 1
                    && match c.blocks.as_slice() {
                        [] => true,
                        [Block::Paragraph { content, .. }] => {
                            !content.iter().any(|i| matches!(i, Inline::Break))
                        }
                        _ => false,
                    }
            });
        if !simple {
            let mut hw = HtmlWriter::new(self.media, true);
            hw.table(table);
            let html = hw.out;
            return html
                .trim_end()
                .lines()
                .map(|l| if l.trim().is_empty() { "&#10;" } else { l })
                .collect::<Vec<_>>()
                .join("\n");
        }
        let columns = table.rows.iter().map(Vec::len).max().unwrap_or(0);
        if columns == 0 {
            return String::new();
        }
        let mut lines: Vec<String> = Vec::new();
        if !table.caption.is_empty() {
            let caption = self.inlines(&table.caption);
            lines.push(caption);
            lines.push(String::new());
        }
        let was = std::mem::replace(&mut self.cell, true);
        let first: &[Cell] = &table.rows[0];
        let (header, body): (String, &[Vec<Cell>]) = if table.head_rows == 1 {
            (self.row(first, columns), &table.rows[1..])
        } else {
            (self.row(&[], columns), &table.rows[..])
        };
        let mut sep = String::from("|");
        for i in 0..columns {
            sep.push_str(match first.get(i).map(|c| c.align) {
                Some(Align::Center) => " :---: |",
                Some(Align::Right) => " ---: |",
                _ => " --- |",
            });
        }
        lines.push(header);
        lines.push(sep);
        for row in body {
            let t = self.row(row, columns);
            lines.push(t);
        }
        self.cell = was;
        lines.join("\n")
    }

    fn row(&mut self, row: &'a [Cell], columns: usize) -> String {
        let mut s = String::from("|");
        for i in 0..columns {
            let text = match row.get(i).map(|c| c.blocks.as_slice()) {
                Some([Block::Paragraph { content, .. }]) => self.inlines(content),
                _ => String::new(),
            };
            let _ = write!(s, " {text} |");
        }
        s
    }

    fn inlines(&mut self, inlines: &'a [Inline]) -> String {
        let mut out = String::new();
        for inline in inlines {
            self.inline(inline, &mut out);
        }
        out
    }

    fn inline(&mut self, inline: &'a Inline, out: &mut String) {
        match inline {
            Inline::Float(_) => {} // Floats are made what they hold before a document gets here.
            Inline::Span { content, .. } => {
                for i in content {
                    self.inline(i, out);
                }
            }
            Inline::Text { text, style } => self.text(text, *style, out),
            Inline::Link { href, content } => {
                let inner = self.inlines(content);
                let target = if href.contains(|c: char| c.is_whitespace() || "()<>".contains(c)) {
                    format!(
                        "<{}>",
                        href.replace('\\', "\\\\")
                            .replace('<', "\\<")
                            .replace('>', "\\>")
                    )
                } else {
                    href.clone()
                };
                let _ = write!(out, "[{inner}]({target})");
            }
            Inline::Image {
                media,
                alt,
                width_pt,
                height_pt,
            } => match self.media.get(*media) {
                Some(item) => {
                    let uri = to_data_uri(&item.mime, &item.bytes);
                    if width_pt.is_some() || height_pt.is_some() {
                        let _ = write!(out, "<img src=\"{uri}\" alt=\"{}\"", escape_attr(alt));
                        if let Some(w) = width_pt {
                            let _ = write!(out, " width=\"{}\"", px(*w));
                        }
                        if let Some(h) = height_pt {
                            let _ = write!(out, " height=\"{}\"", px(*h));
                        }
                        out.push('>');
                    } else {
                        let _ = write!(out, "![{}]({uri})", escape(alt, false, self.cell));
                    }
                }
                None => out.push_str(&escape(alt, false, self.cell)),
            },
            Inline::Break => out.push_str("\\\n"),
            Inline::Note(blocks) => {
                self.notes.push(blocks);
                let _ = write!(out, "[^{}]", self.notes.len());
            }
            Inline::Anchor(name) => {
                let _ = write!(out, "<a id=\"{}\"></a>", escape_attr(name));
            }
        }
    }

    fn text(&mut self, text: &str, style: Style, out: &mut String) {
        let text = text.replace(['\n', '\r'], " ");
        let body = text.trim_matches(' ');
        // Marks around nothing but spaces and tabs are not marks in Markdown.
        if body.trim_matches('\t').is_empty() {
            out.push_str(&text);
            return;
        }
        let lead = &text[..text.len() - text.trim_start_matches(' ').len()];
        let trail = &text[text.trim_end_matches(' ').len()..];
        out.push_str(lead);
        let mut open = String::new();
        let mut close = String::new();
        for (flag, tag) in [
            (Style::UNDERLINE, "u"),
            (Style::SUP, "sup"),
            (Style::SUB, "sub"),
        ] {
            if style.contains(flag) {
                let _ = write!(open, "<{tag}>");
                close = format!("</{tag}>{close}");
            }
        }
        for (flag, mark) in [
            (Style::STRIKE, "~~"),
            (Style::BOLD, "**"),
            (Style::ITALIC, "*"),
        ] {
            if style.contains(flag) {
                open.push_str(mark);
                close = format!("{mark}{close}");
            }
        }
        out.push_str(&open);
        if style.contains(Style::CODE) {
            let code = if self.cell {
                body.replace('|', "\\|")
            } else {
                body.to_string()
            };
            let longest = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
            let ticks = "`".repeat(longest + 1);
            let pad = if code.starts_with('`') || code.ends_with('`') {
                " "
            } else {
                ""
            };
            let _ = write!(out, "{ticks}{pad}{code}{pad}{ticks}");
        } else {
            let at_line_start = out.is_empty() || out.ends_with('\n');
            out.push_str(&escape(body, at_line_start && open.is_empty(), self.cell));
        }
        out.push_str(&close);
        out.push_str(trail);
    }
}

fn px(pt: f32) -> String {
    format!("{}", (pt * 4.0 / 3.0 * 100.0).round() / 100.0)
}

/// Escapes `text` so that it reads back as itself. `line_start` says that the
/// text opens a line, where a list or heading marker would take effect.
fn escape(text: &str, line_start: bool, cell: bool) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '~' | '&' | '#' => {
                out.push('\\');
                out.push(c);
            }
            '|' if cell => out.push_str("\\|"),
            '+' | '-' | '=' if line_start && i == 0 => {
                out.push('\\');
                out.push(c);
            }
            '.' | ')' if line_start && i > 0 && chars[..i].iter().all(|d| d.is_ascii_digit()) => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}
