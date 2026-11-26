//! The body reader: containers, paragraphs, lists and tables.

use std::collections::HashMap;

use roxmltree::Node;

use super::super::docx::Caps;
use super::super::flow::{Flow, Last};
use super::super::text_bytes;
use super::inline::{code_text, is_blank, plain_text};
use super::ns::*;
use super::styles::{Family, Kind, Styles};
use crate::error::{Error, Result};
use crate::limits::MAX_DEPTH;
use crate::model::{Align, Block, Cell, Inline, Media, MediaId, Style, Table};
use crate::zipped::Archive;

/// The most columns whose widths are read.
const MAX_COLUMNS: usize = 4096;

/// Where a container sits: its nesting depth, the nesting level of the list
/// it is in, and that list's style.
#[derive(Clone, Copy)]
pub(super) struct Ctx<'a> {
    pub(super) depth: usize,
    pub(super) level: usize,
    pub(super) list: Option<&'a str>,
}

/// What a paragraph is, from its style.
struct Sem {
    heading: Option<u8>,
    kind: Kind,
    align: Align,
    rule: bool,
    before: bool,
    after: bool,
}

pub(super) struct Reader<'r, 'z> {
    pub(super) zip: &'r mut Archive<'z>,
    pub(super) cancel: &'r dyn Fn() -> bool,
    pub(super) styles: Styles,
    pub(super) media: Media,
    pub(super) pictures: HashMap<String, Option<MediaId>>,
    /// Bookmarks seen between paragraphs, for the next paragraph.
    pub(super) pending: Vec<String>,
    pub(super) first_title: Option<String>,
    pub(super) in_note: bool,
    /// Bytes of text that repeated rows and cells have copied so far.
    pub(super) text_copied: u64,
    /// Blocks from text boxes met in the paragraph being read: they are put
    /// after it.
    pub(super) boxes: Vec<Block>,
    /// The number that the next list of a style and nesting level would
    /// continue from.
    pub(super) list_next: HashMap<(String, usize), u32>,
    /// The same, by the `xml:id` of the list.
    pub(super) list_ids: HashMap<String, u32>,
    pub(super) blocks: usize,
    pub(super) cells: usize,
    pub(super) ticks: usize,
    pub(super) caps: Caps,
}

fn count(n: Option<&str>) -> usize {
    n.and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .max(1)
}

/// The rows and columns of a table, in order, with the groups unwrapped. A
/// row says whether it is in the header rows.
fn grid<'a, 'i>(t: Node<'a, 'i>) -> (Vec<(Node<'a, 'i>, bool)>, Vec<Node<'a, 'i>>) {
    let (mut rows, mut cols) = (Vec::new(), Vec::new());
    let mut stack: Vec<(Node<'a, 'i>, bool)> = t.children().rev().map(|c| (c, false)).collect();
    while let Some((n, head)) = stack.pop() {
        if !n.is_element() || n.tag_name().namespace() != Some(TABLE) {
            continue;
        }
        match n.tag_name().name() {
            "table-header-rows" => stack.extend(n.children().rev().map(|c| (c, true))),
            "table-rows"
            | "table-row-group"
            | "table-columns"
            | "table-column-group"
            | "table-header-columns" => stack.extend(n.children().rev().map(|c| (c, head))),
            "table-column" => cols.push(n),
            "table-row" => rows.push((n, head)),
            _ => {}
        }
    }
    (rows, cols)
}

impl<'r, 'z> Reader<'r, 'z> {
    pub(super) fn tick(&mut self) -> Result<()> {
        self.ticks += 1;
        if self.ticks % 1024 == 0 && (self.cancel)() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    fn count_block(&mut self) -> Result<()> {
        self.blocks += 1;
        if self.blocks > self.caps.blocks {
            return Err(Error::TooLarge("it holds too many blocks"));
        }
        Ok(())
    }

    fn count_cell(&mut self) -> Result<()> {
        self.cells += 1;
        if self.cells > self.caps.cells {
            return Err(Error::TooLarge("it holds too many table cells"));
        }
        Ok(())
    }

    /// Counts the copies that a repeated row or cell makes, before they are
    /// made, so that a huge repeat count is refused rather than expanded.
    fn count_copies(
        &mut self,
        blocks: usize,
        cells: usize,
        text: u64,
        copies: usize,
    ) -> Result<()> {
        let copied = text.saturating_mul(copies as u64);
        match self.text_copied.checked_add(copied) {
            Some(total) if total <= self.caps.text => self.text_copied = total,
            _ => return Err(Error::TooLarge("it repeats too much text")),
        }
        let cells = cells.max(1).checked_mul(copies);
        let blocks = blocks.checked_mul(copies);
        match cells.map(|c| self.cells.saturating_add(c)) {
            Some(total) if total <= self.caps.cells => self.cells = total,
            _ => return Err(Error::TooLarge("it holds too many table cells")),
        }
        match blocks.map(|b| self.blocks.saturating_add(b)) {
            Some(total) if total <= self.caps.blocks => self.blocks = total,
            _ => return Err(Error::TooLarge("it holds too many blocks")),
        }
        Ok(())
    }

    /// Reads the block-level children of `root`. Wrappers are unwrapped. A
    /// list or table nested past the depth cap is flattened into its
    /// container.
    pub(super) fn container<'a, 'i>(
        &mut self,
        root: Node<'a, 'i>,
        ctx: Ctx<'a>,
        flow: &mut Flow,
    ) -> Result<()> {
        let mut stack: Vec<Node<'a, 'i>> = root.children().rev().collect();
        while let Some(n) = stack.pop() {
            if !n.is_element() {
                continue;
            }
            let name = n.tag_name().name();
            match n.tag_name().namespace() {
                Some(TEXT) => match name {
                    "p" | "h" => self.paragraph(n, ctx, flow)?,
                    "list" => self.list(n, ctx, flow)?,
                    "section" | "index-body" | "table-of-content" | "alphabetical-index"
                    | "illustration-index" | "table-index" | "object-index" | "user-index"
                    | "bibliography" => stack.extend(n.children().rev()),
                    _ => {}
                },
                Some(TABLE) if name == "table" => self.table(n, ctx, flow)?,
                Some(DRAW) if name == "frame" => {
                    let outer = std::mem::take(&mut self.boxes);
                    let inlines = self.frame_inlines(n, ctx)?;
                    let sem = Sem {
                        heading: None,
                        kind: Kind::Normal,
                        align: Align::Left,
                        rule: false,
                        before: false,
                        after: false,
                    };
                    self.emit(flow, &sem, inlines)?;
                    self.put_boxes(outer, flow);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Puts the blocks of the text boxes that were met since `outer` was set
    /// aside after the block they belong to, and takes `outer` back.
    fn put_boxes(&mut self, outer: Vec<Block>, flow: &mut Flow) {
        for block in std::mem::replace(&mut self.boxes, outer) {
            flow.push_block(block);
        }
    }

    /// Reads the content of a `draw:text-box` into `self.boxes`. A box
    /// nested past the depth cap is flattened to plain paragraphs.
    pub(super) fn text_box<'a>(&mut self, tb: Node<'a, '_>, ctx: Ctx<'a>) -> Result<()> {
        if ctx.depth >= MAX_DEPTH {
            return self.flat_box(tb);
        }
        let inner = Ctx {
            depth: ctx.depth + 1,
            level: 0,
            list: None,
        };
        let mut flow = Flow::default();
        self.container(tb, inner, &mut flow)?;
        let blocks = flow.finish();
        self.boxes.extend(blocks);
        Ok(())
    }

    fn flat_box(&mut self, tb: Node<'_, '_>) -> Result<()> {
        for p in tb
            .descendants()
            .filter(|d| is(*d, TEXT, "p") || is(*d, TEXT, "h"))
        {
            self.tick()?;
            let mut text = String::new();
            let mut stack: Vec<Node<'_, '_>> = p.children().rev().collect();
            while let Some(n) = stack.pop() {
                if n.is_text() {
                    text.push_str(n.text().unwrap_or(""));
                } else if n.is_element() && !is(n, DRAW, "frame") {
                    stack.extend(n.children().rev());
                }
            }
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !text.is_empty() {
                self.count_block()?;
                self.boxes.push(Block::Paragraph {
                    content: vec![Inline::Text {
                        text,
                        style: Style::empty(),
                    }],
                    align: Align::Left,
                });
            }
        }
        Ok(())
    }

    fn paragraph<'a>(&mut self, p: Node<'a, '_>, ctx: Ctx<'a>, flow: &mut Flow) -> Result<()> {
        self.tick()?;
        let is_h = p.tag_name().name() == "h";
        let rs = attr(p, TEXT, "style-name")
            .map(|s| self.styles.resolve(Family::Paragraph, s))
            .unwrap_or_default();
        let heading = if is_h {
            let level = attr(p, TEXT, "outline-level")
                .and_then(|v| v.trim().parse::<u32>().ok())
                .map(|l| l.min(6) as u8)
                .or(rs.heading);
            Some(level.unwrap_or(1).clamp(1, 6))
        } else {
            rs.heading.map(|l| l.min(6))
        };
        let mut base = Style::empty();
        if heading.is_none() && rs.kind == Kind::Normal {
            let mut text = rs.text;
            text.mono = None;
            text.apply(&mut base);
        }
        let outer = std::mem::take(&mut self.boxes);
        let inlines = self.inlines(p, base, ctx)?;
        if rs.title && self.first_title.is_none() && !is_blank(&inlines) {
            self.first_title = Some(plain_text(&inlines));
        }
        let sem = Sem {
            heading,
            kind: rs.kind,
            align: rs.align.unwrap_or(Align::Left),
            rule: rs.border_bottom,
            before: rs.break_before,
            after: rs.break_after,
        };
        self.emit(flow, &sem, inlines)?;
        self.put_boxes(outer, flow);
        Ok(())
    }

    fn emit(&mut self, flow: &mut Flow, sem: &Sem, inlines: Vec<Inline>) -> Result<()> {
        if sem.before {
            self.count_block()?;
            flow.push_block(Block::PageBreak);
        }
        self.emit_content(flow, sem, inlines)?;
        if sem.after {
            self.count_block()?;
            flow.push_block(Block::PageBreak);
        }
        Ok(())
    }

    fn emit_content(&mut self, flow: &mut Flow, sem: &Sem, mut inlines: Vec<Inline>) -> Result<()> {
        let blank = is_blank(&inlines);
        if blank {
            for i in &inlines {
                if let Inline::Anchor(a) = i {
                    self.pending.push(a.clone());
                }
            }
        }
        if blank && sem.heading.is_none() && (sem.rule || sem.kind == Kind::Rule) {
            self.pending.clear();
            self.count_block()?;
            flow.push_block(Block::Rule);
            return Ok(());
        }
        if let Some(level) = sem.heading {
            if blank {
                return Ok(());
            }
            self.count_block()?;
            let pending = std::mem::take(&mut self.pending);
            let mut id = pending.into_iter().next();
            if let Some(Inline::Anchor(name)) = inlines.first() {
                id = Some(name.clone());
                inlines.remove(0);
            }
            flow.push_block(Block::Heading {
                level,
                content: inlines,
                id,
            });
            return Ok(());
        }
        if sem.kind == Kind::Code {
            if blank && flow.last != Last::Code {
                return Ok(());
            }
            self.count_block()?;
            flow.push_code(code_text(&inlines));
            return Ok(());
        }
        if blank {
            return Ok(());
        }
        self.count_block()?;
        let mut content: Vec<Inline> = std::mem::take(&mut self.pending)
            .into_iter()
            .map(Inline::Anchor)
            .collect();
        content.append(&mut inlines);
        let para = Block::Paragraph {
            content,
            align: sem.align,
        };
        match sem.kind {
            Kind::Quote => flow.push_quote(para),
            Kind::Caption => flow.hold_caption(match para {
                Block::Paragraph { content, .. } => content,
                _ => Vec::new(),
            }),
            _ => flow.push_block(para),
        }
        Ok(())
    }

    fn list<'a, 'i>(&mut self, l: Node<'a, 'i>, ctx: Ctx<'a>, flow: &mut Flow) -> Result<()> {
        let style = attr(l, TEXT, "style-name").or(ctx.list);
        let items: Vec<Node<'a, 'i>> = l
            .children()
            .filter(|c| is(*c, TEXT, "list-item") || is(*c, TEXT, "list-header"))
            .collect();
        if ctx.depth >= MAX_DEPTH {
            for item in items {
                self.tick()?;
                self.container(item, ctx, flow)?;
            }
            return Ok(());
        }
        let level = ctx.level + 1;
        let inner = Ctx {
            depth: ctx.depth + 1,
            level,
            list: style,
        };
        let mut start = None;
        let mut out: Vec<Vec<Block>> = Vec::new();
        for item in items {
            self.tick()?;
            if out.is_empty() {
                start = attr(item, TEXT, "start-value")
                    .and_then(|v| v.trim().parse::<u32>().ok())
                    .filter(|v| *v >= 1);
            }
            let mut f = Flow::default();
            self.container(item, inner, &mut f)?;
            let blocks = f.finish();
            if blocks.is_empty() {
                self.count_block()?;
            }
            out.push(blocks);
        }
        if out.is_empty() {
            return Ok(());
        }
        self.count_block()?;
        let mut ordered = self.styles.list_level(style, level);
        let key = (style.unwrap_or("").to_string(), level);
        let id = attr(l, XML, "id");
        if let Some(o) = ordered.as_mut() {
            let by_id = attr(l, TEXT, "continue-list").and_then(|c| self.list_ids.get(c));
            let by_style = (attr(l, TEXT, "continue-numbering") == Some("true"))
                .then(|| self.list_next.get(&key))
                .flatten();
            if let Some(s) = start.or(by_id.or(by_style).copied()) {
                o.start = s;
            }
            let numbered = l
                .children()
                .filter(|c| is(*c, TEXT, "list-item"))
                .count()
                .max(1) as u32;
            let next = o.start.saturating_add(numbered);
            self.list_next.insert(key, next);
            if let Some(id) = id {
                self.list_ids.insert(id.to_string(), next);
            }
        }
        flow.push_block(Block::List {
            ordered,
            items: out,
        });
        Ok(())
    }

    fn table<'a, 'i>(&mut self, t: Node<'a, 'i>, ctx: Ctx<'a>, flow: &mut Flow) -> Result<()> {
        let (row_nodes, col_nodes) = grid(t);
        if ctx.depth >= MAX_DEPTH {
            for (tr, _) in row_nodes {
                self.tick()?;
                for tc in tr.children().filter(|c| is(*c, TABLE, "table-cell")) {
                    self.container(tc, ctx, flow)?;
                }
            }
            return Ok(());
        }
        let inner = Ctx {
            depth: ctx.depth + 1,
            level: 0,
            list: None,
        };
        let mut rows: Vec<Vec<Cell>> = Vec::new();
        let mut head_rows = 0usize;
        let mut head_open = true;
        for (tr, head) in row_nodes {
            self.tick()?;
            let repeat = count(attr(tr, TABLE, "number-rows-repeated"));
            let (b0, c0) = (self.blocks, self.cells);
            let row = self.row(tr, inner)?;
            if repeat > 1 {
                let text = row.iter().map(|c| text_bytes(&c.blocks)).sum::<u64>();
                self.count_copies(self.blocks - b0, self.cells - c0, text, repeat - 1)?;
            }
            if head && head_open && head_rows == rows.len() {
                head_rows += repeat;
            } else {
                head_open = false;
            }
            for _ in 1..repeat {
                rows.push(row.clone());
            }
            rows.push(row);
        }
        if rows.is_empty() {
            return Ok(());
        }
        self.count_block()?;
        let widths = self.widths(&col_nodes);
        flow.push_table(Table {
            look: None,
            caption: Vec::new(),
            head_rows,
            rows,
            widths,
        });
        Ok(())
    }

    fn row<'a>(&mut self, tr: Node<'a, '_>, ctx: Ctx<'a>) -> Result<Vec<Cell>> {
        let mut cells = Vec::new();
        // A covered cell is the part of a spanning cell that lies under or
        // beside it, so it is not a cell of its own.
        for tc in tr.children().filter(|c| is(*c, TABLE, "table-cell")) {
            let repeat = count(attr(tc, TABLE, "number-columns-repeated"));
            let span = |name: &str, max: usize| count(attr(tc, TABLE, name)).min(max) as u32;
            let (col_span, row_span) = (
                span("number-columns-spanned", 63),
                span("number-rows-spanned", 65_535),
            );
            let b0 = self.blocks;
            self.count_cell()?;
            let mut flow = Flow::default();
            self.container(tc, ctx, &mut flow)?;
            let mut blocks = flow.finish();
            let align = match blocks.first() {
                Some(Block::Paragraph { align, .. }) => *align,
                _ => Align::Left,
            };
            if align != Align::Left {
                for b in blocks.iter_mut() {
                    if let Block::Paragraph { align: a, .. } = b {
                        if *a == align {
                            *a = Align::Left;
                        }
                    }
                }
            }
            let cell = Cell {
                blocks,
                col_span,
                row_span,
                align,
            };
            if repeat > 1 {
                let text = text_bytes(&cell.blocks);
                self.count_copies(self.blocks - b0, 1, text, repeat - 1)?;
            }
            for _ in 1..repeat {
                cells.push(cell.clone());
            }
            cells.push(cell);
        }
        Ok(cells)
    }

    /// The column widths as fractions of the table, or none when the columns
    /// have no widths or are all the same.
    fn widths(&self, cols: &[Node<'_, '_>]) -> Vec<f32> {
        let mut widths: Vec<Option<f32>> = Vec::new();
        for c in cols {
            let n = count(attr(*c, TABLE, "number-columns-repeated"));
            let w = attr(*c, TABLE, "style-name")
                .and_then(|s| self.styles.resolve(Family::Column, s).column_width);
            let room = MAX_COLUMNS.saturating_sub(widths.len());
            widths.extend(std::iter::repeat_n(w, n.min(room)));
        }
        let all: Option<Vec<f32>> = widths.into_iter().collect();
        let Some(all) = all.filter(|w| w.len() > 1 && w.iter().all(|v| *v > 0.0)) else {
            return Vec::new();
        };
        let first = all[0];
        if all.iter().all(|w| (w - first).abs() <= first * 0.005) {
            return Vec::new();
        }
        let total: f32 = all.iter().sum();
        all.iter().map(|w| w / total).collect()
    }
}
