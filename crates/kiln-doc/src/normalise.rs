//! The pass that every reader's output goes through.
//!
//! It merges text runs with the same style, drops empty paragraphs at the
//! ends, clamps heading levels, flattens nesting past the depth cap while
//! keeping the text, fills ragged table rows, and replaces a picture that the
//! document's media does not hold with its alternative text. Every walk uses
//! an explicit stack, so no document can overflow the call stack.

use crate::error::{Error, Result};
use crate::limits::{MAX_DEPTH, MAX_TABLE_CELLS};
use crate::model::{Block, Cell, Document, FloatContent, Inline, Media};

/// Normalises `doc` in place.
pub fn normalise(doc: &mut Document) {
    // Flatten first, so that the second pass sees only the kept nesting.
    traverse(&mut doc.blocks, &mut flatten_blocks, &mut flatten_inlines);

    let media = &doc.media;
    traverse(
        &mut doc.blocks,
        &mut |blocks, _| tidy_blocks(blocks),
        &mut |inlines, _, _| tidy_inlines(inlines, media),
    );

    let is_empty = |b: &Block| matches!(b, Block::Paragraph { content, .. } if content.is_empty());
    while doc.blocks.last().is_some_and(is_empty) {
        doc.blocks.pop();
    }
    let leading = doc.blocks.iter().take_while(|b| is_empty(b)).count();
    doc.blocks.drain(..leading);
}

enum Work<'a> {
    /// A list of blocks, with the nesting level of the containers in it (the
    /// top level is 1).
    Blocks(&'a mut Vec<Block>, usize),
    /// A list of inlines, with the block level they sit at and their own link
    /// nesting level (both start at 1).
    Inlines(&'a mut Vec<Inline>, usize, usize),
}

pub(crate) type BlockVisit<'v> = dyn FnMut(&mut Vec<Block>, usize) + 'v;
pub(crate) type InlineVisit<'v> = dyn FnMut(&mut Vec<Inline>, usize, usize) + 'v;

/// Visits every block list and inline list under `root`, each before the
/// lists inside it.
pub(crate) fn traverse(root: &mut Vec<Block>, vb: &mut BlockVisit<'_>, vi: &mut InlineVisit<'_>) {
    let mut work = vec![Work::Blocks(root, 1)];
    while let Some(item) = work.pop() {
        match item {
            Work::Blocks(blocks, depth) => {
                vb(blocks, depth);
                for block in blocks.iter_mut() {
                    match block.plain_mut() {
                        Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                            work.push(Work::Inlines(content, depth, 1));
                        }
                        Block::List { items, .. } => {
                            for item in items.iter_mut() {
                                work.push(Work::Blocks(item, depth + 1));
                            }
                        }
                        Block::Table(table) => {
                            work.push(Work::Inlines(&mut table.caption, depth, 1));
                            for row in table.rows.iter_mut() {
                                for cell in row.iter_mut() {
                                    work.push(Work::Blocks(&mut cell.blocks, depth + 1));
                                }
                            }
                        }
                        Block::Quote(inner) => work.push(Work::Blocks(inner, depth + 1)),
                        Block::Code { .. }
                        | Block::Rule
                        | Block::PageBreak
                        | Block::Styled { .. } => {}
                    }
                }
            }
            Work::Inlines(inlines, block_depth, link_depth) => {
                vi(inlines, block_depth, link_depth);
                for inline in inlines.iter_mut() {
                    match inline {
                        Inline::Link { content, .. } | Inline::Span { content, .. } => {
                            work.push(Work::Inlines(content, block_depth, link_depth + 1));
                        }
                        Inline::Note(blocks) => work.push(Work::Blocks(blocks, block_depth + 1)),
                        Inline::Float(f) => {
                            if let FloatContent::Text(blocks) = &mut f.content {
                                work.push(Work::Blocks(blocks, block_depth + 1));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

/// At a level past the cap, replaces every container block in the list with
/// its content.
fn flatten_blocks(blocks: &mut Vec<Block>, depth: usize) {
    if depth <= MAX_DEPTH {
        return;
    }
    let mut pending: Vec<Block> = std::mem::take(blocks);
    pending.reverse();
    while let Some(block) = pending.pop() {
        let mut kids: Vec<Block> = Vec::new();
        match block {
            Block::Quote(inner) => kids = inner,
            Block::List { items, .. } => kids = items.into_iter().flatten().collect(),
            Block::Table(table) => {
                if !table.caption.is_empty() {
                    kids.push(Block::Paragraph {
                        content: table.caption,
                        align: Default::default(),
                    });
                }
                kids.extend(table.rows.into_iter().flatten().flat_map(|c| c.blocks));
            }
            other => blocks.push(other),
        }
        pending.extend(kids.into_iter().rev());
    }
}

/// Past the link cap, replaces a link with its content; past the block cap,
/// replaces a note with its text.
fn flatten_inlines(inlines: &mut Vec<Inline>, block_depth: usize, link_depth: usize) {
    if link_depth > MAX_DEPTH {
        let mut pending: Vec<Inline> = std::mem::take(inlines);
        pending.reverse();
        while let Some(inline) = pending.pop() {
            match inline {
                Inline::Link { content, .. } | Inline::Span { content, .. } => {
                    pending.extend(content.into_iter().rev())
                }
                other => inlines.push(other),
            }
        }
    }
    if block_depth > MAX_DEPTH {
        for inline in inlines.iter_mut() {
            if let Inline::Note(blocks) = inline {
                *inline = Inline::Text {
                    text: plain_text(blocks),
                    style: Default::default(),
                };
            }
        }
    }
}

enum Item<'a> {
    Block(&'a Block),
    Inline(&'a Inline),
    Space,
}

/// The text of some blocks, with a space between blocks.
fn plain_text(blocks: &[Block]) -> String {
    let mut out = String::new();
    let mut stack: Vec<Item<'_>> = blocks.iter().rev().map(Item::Block).collect();
    while let Some(item) = stack.pop() {
        match item {
            Item::Space => {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            Item::Inline(inline) => match inline {
                Inline::Text { text, .. } => out.push_str(text),
                Inline::Link { content, .. } | Inline::Span { content, .. } => {
                    stack.extend(content.iter().rev().map(Item::Inline))
                }
                Inline::Image { alt, .. } => out.push_str(alt),
                Inline::Break => out.push(' '),
                Inline::Note(inner) => stack.extend(inner.iter().rev().map(Item::Block)),
                Inline::Float(f) => match &f.content {
                    FloatContent::Text(inner) => stack.extend(inner.iter().rev().map(Item::Block)),
                    FloatContent::Picture { alt, .. } => out.push_str(alt),
                    FloatContent::Line { .. } => {}
                },
                Inline::Anchor(_) => {}
            },
            Item::Block(block) => match block {
                Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                    stack.push(Item::Space);
                    stack.extend(content.iter().rev().map(Item::Inline));
                }
                Block::Code { text, .. } => {
                    out.push_str(text);
                    out.push(' ');
                }
                Block::List { items, .. } => {
                    stack.extend(items.iter().flatten().rev().map(Item::Block))
                }
                Block::Table(table) => {
                    stack.extend(
                        table
                            .rows
                            .iter()
                            .flatten()
                            .flat_map(|c| &c.blocks)
                            .collect::<Vec<_>>()
                            .into_iter()
                            .rev()
                            .map(Item::Block),
                    );
                    stack.extend(table.caption.iter().rev().map(Item::Inline));
                }
                Block::Quote(inner) => stack.extend(inner.iter().rev().map(Item::Block)),
                Block::Styled { block, .. } => stack.push(Item::Block(block)),
                Block::Rule | Block::PageBreak => {}
            },
        }
    }
    out.trim_end().to_string()
}

fn tidy_blocks(blocks: &mut [Block]) {
    for block in blocks.iter_mut() {
        match block {
            Block::Heading { level, .. } => *level = (*level).clamp(1, 6),
            Block::Table(table) => {
                // A table past the cap is refused by the readers' limit check;
                // one that arrives here some other way is left unpadded.
                let Ok(widths) = grid_widths(&table.rows, MAX_TABLE_CELLS, &|| false) else {
                    continue;
                };
                let width = widths.iter().copied().max().unwrap_or(0);
                for (row, w) in table.rows.iter_mut().zip(widths) {
                    let len = row.len() + (width - w);
                    row.resize_with(len, Cell::default);
                }
            }
            _ => {}
        }
    }
}

/// Widest column span that a cell is given when the grid is worked out.
pub(crate) const MAX_GRID_SPAN: u32 = 63;

/// The width of each row on the table's grid: its cells' column spans, plus
/// the columns that cells from rows above still cover. The model omits a
/// covered cell, so this is the number of columns a row reaches, not the
/// number of cells it holds.
///
/// The work is bounded: the walk stops with `TooLarge` as soon as the widths
/// added up pass `max_area` (the grid holds at least that many cells), so a
/// table whose merged cells cover many rows costs at most about `max_area`
/// steps. `cancel` is polled between rows.
pub(crate) fn grid_widths(
    rows: &[Vec<Cell>],
    max_area: usize,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<usize>> {
    use std::collections::HashMap;
    let too_many = || Error::TooLarge("it holds too many table cells");
    let mut sum = 0usize;
    // For each grid column where a merge started above: the rows it still
    // covers and its span.
    let mut covers: HashMap<usize, (u32, usize)> = HashMap::new();
    let mut widths = Vec::with_capacity(rows.len());
    for (n, row) in rows.iter().enumerate() {
        if n % 256 == 0 && cancel() {
            return Err(Error::Cancelled);
        }
        let mut next: HashMap<usize, (u32, usize)> = HashMap::new();
        let mut col = 0usize;
        let take_covered = |col: &mut usize, next: &mut HashMap<usize, (u32, usize)>| {
            while let Some(&(left, span)) = covers.get(col) {
                if left > 1 {
                    next.insert(*col, (left - 1, span));
                }
                *col += span;
            }
        };
        for cell in row {
            take_covered(&mut col, &mut next);
            let span = cell.col_span.clamp(1, MAX_GRID_SPAN) as usize;
            if cell.row_span > 1 {
                next.insert(col, (cell.row_span - 1, span));
            }
            col += span;
            if col > max_area {
                return Err(too_many());
            }
        }
        take_covered(&mut col, &mut next);
        covers = next;
        sum = sum.saturating_add(col);
        if sum > max_area {
            return Err(too_many());
        }
        widths.push(col);
    }
    Ok(widths)
}

fn tidy_inlines(inlines: &mut Vec<Inline>, media: &Media) {
    let mut out: Vec<Inline> = Vec::with_capacity(inlines.len());
    for inline in std::mem::take(inlines) {
        let inline = match inline {
            Inline::Image { media: id, alt, .. } if media.get(id).is_none() => Inline::Text {
                text: alt,
                style: Default::default(),
            },
            Inline::Float(f) if matches!(&f.content, FloatContent::Picture { media: id, .. } if media.get(*id).is_none()) => {
                continue
            }
            other => other,
        };
        match inline {
            Inline::Text { text, .. } if text.is_empty() => {}
            Inline::Text { text, style } => {
                if let Some(Inline::Text {
                    text: last,
                    style: last_style,
                }) = out.last_mut()
                {
                    if *last_style == style {
                        last.push_str(&text);
                        continue;
                    }
                }
                out.push(Inline::Text { text, style });
            }
            other => out.push(other),
        }
    }
    *inlines = out;
}
