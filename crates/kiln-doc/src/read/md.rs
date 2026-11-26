//! Markdown, read with pulldown-cmark: CommonMark with tables, footnotes,
//! strike-through and a YAML block at the top for the title and the author.

use std::collections::HashMap;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use super::html::{html_blocks, inline_tag, InlineTag};
use super::{clean_href, resolve_notes, NOTE_MARK};
use crate::error::{Error, Result};
use crate::limits::{MAX_BLOCKS, MAX_DEPTH, MAX_TABLE_CELLS};
use crate::media::{Pictures, Resolve};
use crate::model::{Align, Block, Cell, Document, Inline, Meta, Ordered, Style, Table};

/// Reads Markdown text. `resolve` fetches pictures that are not `data:` URIs.
pub fn read_md(text: &str, resolve: Resolve<'_>, cancel: &dyn Fn() -> bool) -> Result<Document> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut b = Builder {
        doc: Document::default(),
        pictures: Pictures::new(resolve),
        conts: vec![Cont::default()],
        structure: Vec::new(),
        lists: Vec::new(),
        frames: Vec::new(),
        style: Style::empty(),
        style_stack: Vec::new(),
        code: None,
        meta_text: None,
        html_block: None,
        table: None,
        defs: HashMap::new(),
        inline_html: Vec::new(),
        failure: None,
        blocks: 0,
        cells: 0,
    };
    for (n, event) in Parser::new_ext(text, options).enumerate() {
        if n % 4096 == 0 && cancel() {
            return Err(Error::Cancelled);
        }
        b.event(event);
        if let Some(e) = b.failure.take() {
            return Err(e);
        }
        if b.blocks > MAX_BLOCKS {
            return Err(Error::TooLarge("it holds too many blocks"));
        }
        if b.cells > MAX_TABLE_CELLS {
            return Err(Error::TooLarge("it holds too many table cells"));
        }
    }
    b.finish_all();
    let Builder {
        mut doc,
        mut conts,
        mut defs,
        ..
    } = b;
    doc.blocks = std::mem::take(&mut conts[0].blocks);
    resolve_notes(&mut doc.blocks, &mut |label| defs.remove(label));
    Ok(doc)
}

#[derive(Default)]
struct Cont {
    blocks: Vec<Block>,
}

enum Struct {
    Quote,
    List,
    Item,
    Footnote(String),
    /// A container past the depth cap: its content joins the parent.
    Flat,
}

enum Kind {
    Para { implicit: bool },
    Heading(u8),
    Link(Option<String>),
    Image(String),
    Cell(Align),
}

struct Frame {
    kind: Kind,
    items: Vec<Inline>,
}

struct ListState {
    ordered: Option<Ordered>,
    items: Vec<Vec<Block>>,
}

struct TableState {
    aligns: Vec<Alignment>,
    rows: Vec<Vec<Cell>>,
    row: Vec<Cell>,
    head_rows: usize,
}

struct Builder<'a> {
    doc: Document,
    pictures: Pictures<'a>,
    conts: Vec<Cont>,
    structure: Vec<Struct>,
    lists: Vec<ListState>,
    frames: Vec<Frame>,
    style: Style,
    style_stack: Vec<Style>,
    code: Option<(String, Option<String>)>,
    meta_text: Option<String>,
    html_block: Option<String>,
    table: Option<TableState>,
    defs: HashMap<String, Vec<Block>>,
    /// Styles that raw inline tags (u, sup, sub) have opened and not closed.
    /// The raw style tags that are open, each style with how many are open.
    /// There are only a few styles, so this stays short however many tags a
    /// paragraph opens.
    inline_html: Vec<(Style, usize)>,
    /// An error from a part of the file that another reader took.
    failure: Option<Error>,
    /// Blocks and table cells built so far, for the early stop.
    blocks: usize,
    cells: usize,
}

impl<'a> Builder<'a> {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => {
                if let Some((code, _)) = &mut self.code {
                    code.push_str(&t);
                } else if let Some(meta) = &mut self.meta_text {
                    meta.push_str(&t);
                } else {
                    self.emit_text(&t, self.cur());
                }
            }
            Event::Code(t) => self.emit_text(&t, self.cur() | Style::CODE),
            Event::Html(h) => {
                if let Some(buf) = &mut self.html_block {
                    buf.push_str(&h);
                } else {
                    self.emit_text(&h, self.cur());
                }
            }
            Event::InlineHtml(h) => self.inline_html(&h),
            Event::SoftBreak => self.emit_text(" ", self.cur()),
            Event::HardBreak => self.emit(Inline::Break),
            Event::Rule => {
                self.flush_implicit();
                self.push_block(Block::Rule);
            }
            Event::FootnoteReference(label) => {
                self.emit(Inline::Anchor(format!("{NOTE_MARK}{label}")));
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        if !matches!(
            tag,
            Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. }
        ) {
            // A raw tag left open does not reach into the next block.
            self.inline_html.clear();
        }
        match tag {
            Tag::Paragraph => {
                self.flush_implicit();
                self.frames.push(Frame {
                    kind: Kind::Para { implicit: false },
                    items: Vec::new(),
                });
            }
            Tag::Heading { level, .. } => {
                self.flush_implicit();
                let level = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                };
                self.frames.push(Frame {
                    kind: Kind::Heading(level),
                    items: Vec::new(),
                });
            }
            Tag::BlockQuote(_) => {
                self.flush_implicit();
                if self.too_deep() {
                    self.structure.push(Struct::Flat);
                } else {
                    self.structure.push(Struct::Quote);
                    self.conts.push(Cont::default());
                }
            }
            Tag::CodeBlock(kind) => {
                self.flush_implicit();
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .map(|s| s.to_string())
                        .filter(|s| !s.is_empty()),
                    CodeBlockKind::Indented => None,
                };
                self.code = Some((String::new(), lang));
            }
            Tag::HtmlBlock => {
                self.flush_implicit();
                self.html_block = Some(String::new());
            }
            Tag::List(start) => {
                self.flush_implicit();
                if self.too_deep() {
                    self.structure.push(Struct::Flat);
                } else {
                    self.structure.push(Struct::List);
                    self.lists.push(ListState {
                        ordered: start.map(|n| Ordered {
                            start: n.min(u64::from(u32::MAX)) as u32,
                            ..Default::default()
                        }),
                        items: Vec::new(),
                    });
                }
            }
            Tag::Item => {
                self.flush_implicit();
                let in_list = matches!(self.structure.last(), Some(Struct::List));
                if in_list && !self.too_deep() {
                    self.structure.push(Struct::Item);
                    self.conts.push(Cont::default());
                } else {
                    self.structure.push(Struct::Flat);
                }
            }
            Tag::FootnoteDefinition(label) => {
                self.flush_implicit();
                self.structure.push(Struct::Footnote(label.to_string()));
                self.conts.push(Cont::default());
            }
            Tag::Table(aligns) => {
                self.flush_implicit();
                self.table = Some(TableState {
                    aligns,
                    rows: Vec::new(),
                    row: Vec::new(),
                    head_rows: 0,
                });
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(t) = &mut self.table {
                    t.row = Vec::new();
                }
            }
            Tag::TableCell => {
                let col = self.table.as_ref().map_or(0, |t| t.row.len());
                let align =
                    self.table
                        .as_ref()
                        .and_then(|t| t.aligns.get(col))
                        .map_or(Align::Left, |a| match a {
                            Alignment::Center => Align::Center,
                            Alignment::Right => Align::Right,
                            _ => Align::Left,
                        });
                self.frames.push(Frame {
                    kind: Kind::Cell(align),
                    items: Vec::new(),
                });
            }
            Tag::Emphasis => self.push_style(Style::ITALIC),
            Tag::Strong => self.push_style(Style::BOLD),
            Tag::Strikethrough => self.push_style(Style::STRIKE),
            Tag::Link { dest_url, .. } => {
                self.frames.push(Frame {
                    kind: Kind::Link(clean_href(&dest_url)),
                    items: Vec::new(),
                });
            }
            Tag::Image { dest_url, .. } => {
                self.frames.push(Frame {
                    kind: Kind::Image(dest_url.to_string()),
                    items: Vec::new(),
                });
            }
            Tag::MetadataBlock(_) => self.meta_text = Some(String::new()),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Heading(_) => {
                if let Some(frame) = self.frames.pop() {
                    self.finish_block_frame(frame);
                }
            }
            TagEnd::BlockQuote(_) => {
                self.flush_implicit();
                if let Some(Struct::Quote) = self.structure.pop() {
                    let cont = self.conts.pop().unwrap_or_default();
                    self.push_block(Block::Quote(cont.blocks));
                }
            }
            TagEnd::CodeBlock => {
                if let Some((mut text, lang)) = self.code.take() {
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    self.push_block(Block::Code { text, lang });
                }
            }
            TagEnd::HtmlBlock => {
                if let Some(raw) = self.html_block.take() {
                    let pictures = &mut self.pictures;
                    match html_blocks(&raw, &mut self.doc.media, pictures) {
                        Ok(blocks) => {
                            for block in blocks {
                                self.push_block(block);
                            }
                        }
                        Err(e) => self.failure = Some(e),
                    }
                }
            }
            TagEnd::List(_) => {
                if let Some(Struct::List) = self.structure.pop() {
                    if let Some(list) = self.lists.pop() {
                        self.push_block(Block::List {
                            ordered: list.ordered,
                            items: list.items,
                        });
                    }
                }
            }
            TagEnd::Item => {
                self.flush_implicit();
                if let Some(Struct::Item) = self.structure.pop() {
                    let cont = self.conts.pop().unwrap_or_default();
                    if let Some(list) = self.lists.last_mut() {
                        list.items.push(cont.blocks);
                    }
                }
            }
            TagEnd::FootnoteDefinition => {
                self.flush_implicit();
                if let Some(Struct::Footnote(label)) = self.structure.pop() {
                    let cont = self.conts.pop().unwrap_or_default();
                    self.defs.insert(label, cont.blocks);
                }
            }
            TagEnd::Table => {
                if let Some(t) = self.table.take() {
                    self.push_block(Block::Table(Table {
                        look: None,
                        caption: Vec::new(),
                        head_rows: t.head_rows,
                        rows: t.rows,
                        widths: Vec::new(),
                    }));
                }
            }
            TagEnd::TableHead => {
                if let Some(t) = &mut self.table {
                    t.rows.push(std::mem::take(&mut t.row));
                    t.head_rows = 1;
                }
            }
            TagEnd::TableRow => {
                if let Some(t) = &mut self.table {
                    t.rows.push(std::mem::take(&mut t.row));
                }
            }
            TagEnd::TableCell => {
                if let Some(frame) = self.frames.pop() {
                    if let Kind::Cell(align) = frame.kind {
                        let blocks = if frame.items.is_empty() {
                            Vec::new()
                        } else {
                            vec![Block::Paragraph {
                                content: frame.items,
                                align: Align::Left,
                            }]
                        };
                        self.cells += 1;
                        if let Some(t) = &mut self.table {
                            t.row.push(Cell {
                                blocks,
                                align,
                                ..Default::default()
                            });
                        }
                    }
                }
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                if let Some(s) = self.style_stack.pop() {
                    self.style = s;
                }
            }
            TagEnd::Link => {
                if let Some(frame) = self.frames.pop() {
                    if let Kind::Link(href) = frame.kind {
                        match href {
                            Some(href) if !frame.items.is_empty() => {
                                self.emit(Inline::Link {
                                    href,
                                    content: frame.items,
                                });
                            }
                            _ => {
                                for inline in frame.items {
                                    self.emit(inline);
                                }
                            }
                        }
                    }
                }
            }
            TagEnd::Image => {
                if let Some(frame) = self.frames.pop() {
                    if let Kind::Image(src) = frame.kind {
                        let alt = plain(&frame.items);
                        match self.pictures.get(&mut self.doc.media, &src) {
                            Some(media) => self.emit(Inline::Image {
                                media,
                                alt,
                                width_pt: None,
                                height_pt: None,
                            }),
                            None => self.emit_text(&alt, self.cur()),
                        }
                    }
                }
            }
            TagEnd::MetadataBlock(_) => {
                if let Some(text) = self.meta_text.take() {
                    read_yaml(&text, &mut self.doc.meta);
                }
            }
            _ => {}
        }
    }

    fn too_deep(&self) -> bool {
        self.conts.len() + self.lists.len() > MAX_DEPTH
    }

    fn push_style(&mut self, s: Style) {
        self.style_stack.push(self.style);
        self.style |= s;
    }

    /// The style in force: emphasis marks plus open raw tags.
    fn cur(&self) -> Style {
        self.inline_html
            .iter()
            .fold(self.style, |a, &(style, _)| a | style)
    }

    fn push_block(&mut self, block: Block) {
        self.blocks += 1;
        if let Some(cont) = self.conts.last_mut() {
            cont.blocks.push(block);
        }
    }

    /// Closes a paragraph that was opened only to hold loose text in a tight
    /// list item.
    fn flush_implicit(&mut self) {
        if matches!(
            self.frames.last(),
            Some(Frame {
                kind: Kind::Para { implicit: true },
                ..
            })
        ) {
            if let Some(frame) = self.frames.pop() {
                self.finish_block_frame(frame);
            }
        }
    }

    fn finish_block_frame(&mut self, frame: Frame) {
        match frame.kind {
            Kind::Para { .. } => self.push_block(Block::Paragraph {
                content: frame.items,
                align: Align::Left,
            }),
            Kind::Heading(level) => self.push_block(Block::Heading {
                level,
                content: frame.items,
                id: None,
            }),
            _ => {}
        }
    }

    fn emit(&mut self, inline: Inline) {
        if self.frames.is_empty() {
            self.frames.push(Frame {
                kind: Kind::Para { implicit: true },
                items: Vec::new(),
            });
        }
        if let Some(frame) = self.frames.last_mut() {
            frame.items.push(inline);
        }
    }

    fn emit_text(&mut self, text: &str, style: Style) {
        if !text.is_empty() {
            self.emit(Inline::Text {
                text: text.to_string(),
                style,
            });
        }
    }

    /// Raw HTML inside a paragraph: a few tags are understood and the rest is
    /// kept as text.
    fn inline_html(&mut self, raw: &str) {
        match inline_tag(raw) {
            Some(InlineTag::Break) => self.emit(Inline::Break),
            Some(InlineTag::Style { style, open }) => {
                let at = self.inline_html.iter().position(|&(s, _)| s == style);
                if open {
                    match at {
                        Some(at) => self.inline_html[at].1 += 1,
                        None => self.inline_html.push((style, 1)),
                    }
                } else if let Some(at) = at {
                    self.inline_html[at].1 -= 1;
                    if self.inline_html[at].1 == 0 {
                        self.inline_html.remove(at);
                    }
                }
            }
            Some(InlineTag::Anchor(name)) => self.emit(Inline::Anchor(name)),
            Some(InlineTag::Ignore) => {}
            Some(InlineTag::Image {
                src,
                alt,
                width,
                height,
            }) => match self.pictures.get(&mut self.doc.media, &src) {
                Some(media) => self.emit(Inline::Image {
                    media,
                    alt,
                    width_pt: width,
                    height_pt: height,
                }),
                None => self.emit_text(&alt, self.cur()),
            },
            None => self.emit_text(raw, self.cur()),
        }
    }

    fn finish_all(&mut self) {
        while !self.frames.is_empty() {
            let Some(frame) = self.frames.pop() else {
                break;
            };
            self.finish_block_frame(frame);
        }
        while self.conts.len() > 1 {
            let cont = self.conts.pop().unwrap_or_default();
            for block in cont.blocks {
                self.push_block(block);
            }
        }
    }
}

/// The text of some inlines, for a picture's alternative text.
fn plain(items: &[Inline]) -> String {
    let mut out = String::new();
    let mut stack: Vec<&Inline> = items.iter().rev().collect();
    while let Some(i) = stack.pop() {
        match i {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::Link { content, .. } => stack.extend(content.iter().rev()),
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::Break => out.push(' '),
            _ => {}
        }
    }
    out
}

/// Takes the title and the authors from a YAML block. Only the `title:` and
/// `author:` lines are read.
fn read_yaml(text: &str, meta: &mut Meta) {
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(v) = line.strip_prefix("title:") {
            let v = unquote(v);
            if !v.is_empty() && meta.title.is_none() {
                meta.title = Some(v);
            }
        } else if let Some(v) = line.strip_prefix("author:") {
            let v = v.trim();
            if v.is_empty() {
                while let Some(next) = lines.peek() {
                    let Some(item) = next.trim_start().strip_prefix("- ") else {
                        break;
                    };
                    let item = unquote(item);
                    if !item.is_empty() {
                        meta.authors.push(item);
                    }
                    lines.next();
                }
            } else if let Some(list) = v.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                meta.authors
                    .extend(list.split(',').map(unquote).filter(|a| !a.is_empty()));
            } else {
                meta.authors.push(unquote(v));
            }
        }
    }
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    if let Some(inner) = v.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some(o) => out.push(o),
                    None => {}
                }
            } else {
                out.push(c);
            }
        }
        out
    } else if let Some(inner) = v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        inner.replace("''", "'")
    } else {
        v.to_string()
    }
}
