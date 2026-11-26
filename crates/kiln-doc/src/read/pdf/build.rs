//! The third stage: the document's blocks, each with the look it has on the
//! page: where it starts and how far in, the space above it, the distance
//! between its lines, its fonts, sizes and colours; and the page's size and
//! margins.

use std::collections::HashMap;

use super::collect::Font;
use super::layout::{Bounds, Elem, Geo, Look, Runs, SAME_INDENT};
use super::region::Edge;
use crate::limits::MAX_DEPTH;
use crate::model::{
    Align, Block, BlockLook, Border, Cell, CellLook, Float, FloatContent, Inline, MediaId, Ordered,
    PageSetup, RunLook, Style, TabLeader, TabStop, Table, TableLook,
};

/// How far below the baseline the bottom of a line is, as a share of the
/// size, when Word sets lines an exact distance apart.
const DESCENT: f32 = 0.22;

/// A table, before its blocks are made.
pub(super) struct TableItem {
    /// The page it starts on and the one it ends on.
    pub page: usize,
    pub last_page: usize,
    /// Its top on the first page and its bottom on the last.
    pub top: f32,
    pub bottom: f32,
    /// Column edges, left to right.
    pub xs: Vec<f32>,
    /// Each row's top on its page, and its height.
    pub row_tops: Vec<f32>,
    pub heights: Vec<f32>,
    pub rows: Vec<Vec<CellItem>>,
    pub head_rows: usize,
    pub pad: f32,
}

/// A cell of a table, before its blocks are made.
pub(super) struct CellItem {
    pub col: usize,
    pub cols: usize,
    pub rows: usize,
    pub elems: Vec<Elem>,
    /// The distance from one baseline to the next of its lines, when known.
    pub pitch: Option<f32>,
    pub top: Edge,
    pub bottom: Edge,
    pub left: Edge,
    pub right: Edge,
    pub shade: Option<u32>,
    /// Whether its lines end together at its right, set flush right.
    pub flush_right: bool,
}

/// A paragraph of a box of text set where it is on the page, before its
/// blocks are made.
pub(super) struct FramePara {
    /// Its lines, each kept as it breaks.
    pub lines: Vec<Runs>,
    pub look: BlockLook,
    pub align: Align,
}

/// Something set where it is on the page, before its inline is made.
pub(super) enum FloatItem {
    Picture {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        media: MediaId,
        behind: bool,
        /// Drawn at this place on page after page.
        repeats: bool,
    },
    /// A line from (x0, y0) to (x1, y1), across or down the page.
    Line {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        color: u32,
    },
    /// A box of text, turned `turn` degrees clockwise about its middle.
    Text {
        x0: f32,
        y0: f32,
        width: f32,
        height: f32,
        turn: f32,
        paras: Vec<FramePara>,
    },
}

/// One thing on a page, in reading order.
pub(super) enum Item {
    /// What is set where it is on a page, at the page's start; `fixed` when
    /// it is all the page holds.
    Floats {
        page: usize,
        fixed: bool,
        floats: Vec<FloatItem>,
    },
    Text(Elem),
    Table(TableItem),
    Picture {
        page: usize,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        media: MediaId,
    },
    /// A line across the text, not part of a table.
    Rule {
        page: usize,
        x0: f32,
        x1: f32,
        y: f32,
        width: f32,
        color: u32,
        /// The parts of a line drawn in two colours or more, side by side:
        /// each one's left, right and colour. None for a line of one colour.
        stripes: Vec<(f32, f32, u32)>,
    },
}

/// What every block's look is measured against.
pub(super) struct Ctx<'a> {
    pub fonts: &'a [Font],
    pub links: &'a [String],
    pub bounds: &'a HashMap<usize, Bounds>,
    /// The lowest any text, table or picture reaches on any page.
    pub content_bottom: f32,
    /// The size of the body text.
    pub body_size: f32,
    /// The usual distance from one baseline of body text to the next.
    pub body_pitch: f32,
    /// Bold or italic that is everywhere, and so not emphasis.
    pub ignore: Style,
    /// Heading sizes, biggest first, in tenths of a point.
    pub levels: Vec<i32>,
    /// The usual distance between lines, as a share of their size.
    pub ratio: f32,
    /// Whether the document's paragraphs are justified.
    pub justified: bool,
    /// The item that is the document's title.
    pub title: Option<usize>,
}

fn rgb(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

fn border(e: Edge) -> Option<Border> {
    e.map(|(w, c)| Border {
        width_pt: w.clamp(0.25, 6.0),
        color: rgb(c),
        space_pt: 0.0,
    })
}

/// The line drawn below a paragraph, as its bottom border.
fn rule_below(g: &Geo) -> Option<Border> {
    g.rule_below.map(|(y, w, c)| Border {
        width_pt: w.clamp(0.25, 6.0),
        color: rgb(c),
        space_pt: round((y - w / 2.0 - (g.last_y + DESCENT * g.last_size)).clamp(0.0, 31.0)),
    })
}

fn round(v: f32) -> f32 {
    (v * 4.0).round() / 4.0
}

/// `Some(v)` when `v` is far enough from 0 to matter.
fn some(v: f32) -> Option<f32> {
    (v.abs() >= 0.75 && v.is_finite()).then_some(round(v))
}

impl Ctx<'_> {
    pub(super) fn run_look(&self, l: &Look) -> RunLook {
        let font = self.fonts.get(usize::from(l.font));
        RunLook {
            font: font.and_then(|f| f.family.clone()),
            family: font.map(|f| f.kind).unwrap_or_default(),
            size_pt: (l.size > 0).then(|| f32::from(l.size) / 10.0),
            color: Some(rgb(l.color)),
            shade: l.shade.map(rgb),
            spacing_pt: (l.track != 0).then(|| f32::from(l.track) / 10.0),
        }
    }

    /// A float's inline, or `None` for one with nothing in it.
    fn float(&self, f: FloatItem) -> Option<Inline> {
        let float = match f {
            FloatItem::Picture {
                x0,
                y0,
                x1,
                y1,
                media,
                behind,
                repeats,
            } => Float {
                x_pt: round(x0),
                y_pt: round(y0),
                width_pt: round(x1 - x0),
                height_pt: round(y1 - y0),
                turn_deg: 0.0,
                behind,
                repeats,
                content: FloatContent::Picture {
                    media,
                    alt: String::new(),
                },
            },
            FloatItem::Line {
                x0,
                y0,
                x1,
                y1,
                width,
                color,
            } => Float {
                x_pt: round(x0),
                y_pt: round(y0),
                width_pt: round(x1 - x0),
                height_pt: round(y1 - y0),
                turn_deg: 0.0,
                behind: false,
                repeats: false,
                content: FloatContent::Line {
                    color: rgb(color),
                    width_pt: round(width.max(0.25)),
                },
            },
            FloatItem::Text {
                x0,
                y0,
                width,
                height,
                turn,
                paras,
            } => {
                let mut blocks = Vec::with_capacity(paras.len());
                for p in paras {
                    let mut content: Vec<Inline> = Vec::new();
                    for line in p.lines {
                        let words = self.inlines(line, false);
                        if words.is_empty() {
                            continue;
                        }
                        if !content.is_empty() {
                            content.push(Inline::Break);
                        }
                        content.extend(words);
                    }
                    if content.is_empty() {
                        continue;
                    }
                    let mut look = p.look;
                    look.line_pt = look.line_pt.map(round);
                    look.space_before_pt = look.space_before_pt.map(round);
                    look.indent_left_pt = look.indent_left_pt.map(round);
                    look.first_line_pt = look.first_line_pt.map(round);
                    blocks.push(styled(
                        look,
                        Block::Paragraph {
                            content,
                            align: p.align,
                        },
                    ));
                }
                if blocks.is_empty() {
                    return None;
                }
                Float {
                    x_pt: round(x0),
                    y_pt: round(y0),
                    width_pt: round(width),
                    height_pt: round(height),
                    turn_deg: round(turn),
                    behind: false,
                    repeats: false,
                    content: FloatContent::Text(blocks),
                }
            }
        };
        let sane = [
            float.x_pt,
            float.y_pt,
            float.width_pt,
            float.height_pt,
            float.turn_deg,
        ]
        .iter()
        .all(|v| v.is_finite() && v.abs() < 100_000.0);
        (sane && float.width_pt >= 0.0 && float.height_pt >= 0.0)
            .then(|| Inline::Float(Box::new(float)))
    }

    /// The runs as inlines: each link holding its spans, each span (one
    /// font, size and colour) holding its text runs.
    fn inlines(&self, runs: Runs, drop_bold: bool) -> Vec<Inline> {
        let n = runs.len();
        let mut cleaned: Vec<(String, Look)> = Vec::with_capacity(n);
        for (i, (mut text, mut look)) in runs.into_iter().enumerate() {
            if i == 0 {
                text = text.trim_start().to_owned();
            }
            // A last tab stays: it is a line drawn on to the right.
            if i + 1 == n && text != "	" {
                text = text.trim_end().to_owned();
            }
            if text.is_empty() {
                continue;
            }
            look.style.remove(self.ignore);
            if drop_bold {
                look.style.remove(Style::BOLD);
            }
            cleaned.push((text, look));
        }
        let mut out: Vec<Inline> = Vec::new();
        let mut i = 0;
        while i < cleaned.len() {
            let link = cleaned[i].1.link;
            let mut j = i;
            while j < cleaned.len() && cleaned[j].1.link == link {
                j += 1;
            }
            let mut spans: Vec<Inline> = Vec::new();
            let mut k = i;
            while k < j {
                let key = |l: &Look| (l.font, l.size, l.color, l.shade, l.track);
                let first = key(&cleaned[k].1);
                let mut m = k;
                let mut texts: Vec<Inline> = Vec::new();
                while m < j && key(&cleaned[m].1) == first {
                    let (t, l) = &cleaned[m];
                    match texts.last_mut() {
                        Some(Inline::Text { text, style }) if *style == l.style => text.push_str(t),
                        _ => texts.push(Inline::Text {
                            text: t.clone(),
                            style: l.style,
                        }),
                    }
                    m += 1;
                }
                spans.push(Inline::Span {
                    look: Box::new(self.run_look(&cleaned[k].1)),
                    content: texts,
                });
                k = m;
            }
            match self.links.get(usize::from(link).wrapping_sub(1)) {
                Some(href) if link > 0 => out.push(Inline::Link {
                    href: href.clone(),
                    content: spans,
                }),
                _ => out.extend(spans),
            }
            i = j;
        }
        out
    }

    /// The distance between baselines a paragraph is set at.
    fn line_pt(&self, g: &Geo) -> f32 {
        let natural = self.ratio * g.size;
        // A line of body text alone is set as far from the next as body text
        // is, which may be closer than its size, as a typewriter's lines are.
        let body = (g.size - self.body_size).abs() < 0.5
            && self.body_pitch >= 0.85 * g.size
            && self.body_pitch <= 3.0 * g.size;
        match g.pitch {
            Some(p) if g.lines > 1 && p >= 0.8 * g.size && p <= 3.0 * g.size => p,
            _ if body => self.body_pitch.min(natural.max(1.15 * g.size)),
            _ => natural.max(1.15 * g.size),
        }
    }

    /// The alignment and look of a paragraph set between `left` and `right`.
    fn para_look(&self, g: &Geo, left: f32, right: f32, item: bool) -> (Align, BlockLook) {
        let width = (right - left).max(1.0);
        let mid = (left + right) / 2.0;
        let centre = (g.x0 + g.x1) / 2.0;
        let mut look = BlockLook {
            line_pt: Some(round(self.line_pt(g))),
            ..BlockLook::default()
        };
        if g.solo {
            look.line_pt = None;
            return (Align::Left, look);
        }
        let tol = (0.02 * width).max(2.0);
        let near_left = g.x0 - left < 0.08 * width;
        let flush_mids = g
            .mid_x1
            .is_some_and(|(a, b)| b - a <= 2.0 && (b - right).abs() <= 3.0);
        let align = if item {
            Align::Left
        } else if (g.lines == 1 && (centre - mid).abs() <= tol && !near_left)
            || (g.lines > 1
                && !g.off_centre
                && (centre - mid).abs() <= tol
                && g.x0 - left > 0.05 * width
                && !flush_mids)
        {
            Align::Center
        } else if g.lines == 1 && (g.x1 - right).abs() <= 2.5 && g.x0 - left > 0.3 * width {
            Align::Right
        } else if flush_mids && (g.lines >= 3 || self.justified) {
            Align::Justify
        } else {
            Align::Left
        };
        match align {
            Align::Center => {
                let off = centre - mid;
                if off > 0.0 {
                    look.indent_left_pt = some(2.0 * off);
                } else {
                    look.indent_right_pt = some(-2.0 * off);
                }
            }
            Align::Right => look.indent_right_pt = some(right - g.x1),
            _ if item => {
                look.indent_left_pt = some(g.text_x - left).or(Some(0.0));
                look.first_line_pt = Some(round(-(g.text_x - g.x0).max(0.0)));
            }
            _ => {
                let rest = g.rest_x0.unwrap_or(g.x0);
                look.indent_left_pt = some(rest - left);
                look.first_line_pt = some(g.x0 - rest);
                let far = g.mid_x1.map_or(g.x1, |(_, b)| b);
                if align == Align::Justify {
                    look.indent_right_pt = some(right - far).filter(|v| *v > 1.5);
                } else if g.lines > 1 && right - far > 0.08 * width {
                    look.indent_right_pt = some(right - far - 2.0 * g.size).filter(|v| *v > 0.0);
                }
            }
        }
        // Tab stops where the pieces of a line start, or end at the right.
        if g.pieces.len() >= 2 && !item {
            for p in &g.pieces[1..] {
                let (pos, align) = if (p.1 - right).abs() <= 3.0 {
                    (right - left, Align::Right)
                } else {
                    (p.0 - left, Align::Left)
                };
                look.tabs.push(TabStop {
                    pos_pt: round(pos.max(0.0)),
                    align,
                    leader: TabLeader::None,
                });
            }
        }
        if let Some((x0, x1)) = g.rule_beside {
            if let Some(x0) = x0 {
                look.tabs.push(TabStop {
                    pos_pt: round((x0 - left).max(0.0)),
                    align: Align::Left,
                    leader: TabLeader::None,
                });
            }
            look.tabs.push(TabStop {
                pos_pt: round((x1 - left).max(0.0)),
                align: Align::Right,
                leader: TabLeader::Middle,
            });
        }
        if g.dots {
            look.tabs.push(TabStop {
                pos_pt: round((g.x1 - left).max(0.0)),
                align: Align::Right,
                leader: TabLeader::Dots,
            });
        }
        (align, look)
    }
}

/// Where a text block's line box starts and its last one ends, top-down.
fn text_span(ctx: &Ctx<'_>, g: &Geo) -> (f32, f32) {
    let line = ctx.line_pt(g);
    (
        g.y - line + DESCENT * g.size,
        g.last_y + DESCENT * g.last_size,
    )
}

/// The top and bottom of an item on its first and last page.
fn span(ctx: &Ctx<'_>, item: &Item) -> (usize, f32, usize, f32) {
    match item {
        Item::Text(e) => {
            let g = e.geo();
            let (top, bottom) = text_span(ctx, g);
            let bottom = g
                .rule_below
                .map_or(bottom, |(y, w, _)| bottom.max(y + w / 2.0));
            (g.page, top, g.last_page, bottom)
        }
        Item::Table(t) => (t.page, t.top, t.last_page, t.bottom),
        Item::Floats { page, .. } => (*page, f32::MAX, *page, f32::MIN),
        Item::Picture { page, y0, y1, .. } => (*page, *y0, *page, *y1 + 3.0),
        Item::Rule { page, y, width, .. } => (*page, y - width / 2.0 - 1.0, *page, y + width / 2.0),
    }
}

struct OpenList {
    indent: f32,
    ordered: Option<Ordered>,
    items: Vec<Vec<Block>>,
    /// The number the next item of a numbered list should have.
    next: u32,
}

fn close_list(stack: &mut Vec<OpenList>, out: &mut Vec<Block>) {
    let Some(done) = stack.pop() else { return };
    let block = Block::List {
        ordered: done.ordered,
        items: done.items,
    };
    match stack.last_mut().and_then(|o| o.items.last_mut()) {
        Some(item) => item.push(block),
        None => out.push(block),
    }
}

/// The paragraph a point high that holds a page's floats.
fn anchor(content: Vec<Inline>, page_break: bool) -> Block {
    styled(
        BlockLook {
            line_pt: Some(1.0),
            space_before_pt: Some(0.0),
            space_after_pt: Some(0.0),
            page_break_before: page_break,
            ..BlockLook::default()
        },
        Block::Paragraph {
            content,
            align: Align::Left,
        },
    )
}

/// `content` with the floats waiting for a paragraph before it.
fn with_floats(waiting: &mut Vec<Inline>, content: Vec<Inline>) -> Vec<Inline> {
    if waiting.is_empty() {
        return content;
    }
    let mut out = std::mem::take(waiting);
    out.extend(content);
    out
}

fn styled(look: BlockLook, block: Block) -> Block {
    Block::Styled {
        look: Box::new(look),
        block: Box::new(block),
    }
}

/// The blocks of `items`, and the page setup they are measured against.
pub(super) fn build(
    items: Vec<Item>,
    ctx: &Ctx<'_>,
    page_size: (f32, f32),
) -> (Vec<Block>, PageSetup) {
    // The margins: the text's left and right, where most pages have them,
    // and the top and bottom of the highest and lowest things on any page.
    let mut lefts: Vec<f32> = ctx.bounds.values().map(|b| b.left).collect();
    let mut rights: Vec<f32> = ctx.bounds.values().map(|b| b.text_right).collect();
    lefts.sort_by(f32::total_cmp);
    rights.sort_by(f32::total_cmp);
    let (w, h) = page_size;
    let left = lefts
        .get(lefts.len() / 2)
        .copied()
        .unwrap_or(72.0)
        .clamp(0.0, w / 2.0);
    let right = rights
        .get(rights.len() / 2)
        .copied()
        .unwrap_or(w - 72.0)
        .clamp((left + 36.0).min(w), w);
    let spans: Vec<(usize, f32, usize, f32)> = items.iter().map(|i| span(ctx, i)).collect();
    let mut top = f32::MAX;
    let mut first_on: HashMap<usize, usize> = HashMap::new();
    for (i, s) in spans.iter().enumerate() {
        if matches!(items[i], Item::Floats { .. }) {
            continue;
        }
        first_on.entry(s.0).or_insert(i);
        if first_on.get(&s.0) == Some(&i) {
            top = top.min(s.1);
        }
    }
    let top = if top == f32::MAX {
        72.0
    } else {
        top.clamp(0.0, h / 2.0)
    };
    // The bottom: below the lowest text of a page the text fills, with some
    // room to spare, less than a line, so that what filled a page in the PDF
    // does not spill onto the next. With no such page, it is the top margin.
    let bottom = if ctx.content_bottom == f32::MIN {
        top
    } else {
        let lowest = ctx.content_bottom + 0.4 * ctx.ratio * ctx.body_size;
        (h - lowest - 2.0).clamp(0.0, h / 2.0)
    };
    let page = PageSetup {
        width_pt: w,
        height_pt: h,
        margins_pt: [round(top), round(w - right), round(bottom), round(left)],
    };

    // Word sets two columns as wide as each other between the margins. Where
    // the gap that starts the right column where the PDF has it is narrower
    // than the PDF's, the left column takes the room, and half a point more,
    // so its longest lines fit.
    let word_gap = |g: &Geo| {
        let f = g.frame.unwrap_or((left, right));
        let right_starts = if g.col == 2 { f.0 } else { f.1 + g.gap };
        let even = 2.0 * (right_starts - left) - (right - left);
        if even >= 7.0 && even < g.gap - 2.0 {
            even - 1.0
        } else {
            g.gap
        }
    };
    // The columns of each page set in them, and the gap between.
    let mut frames: HashMap<usize, (Vec<(f32, f32)>, f32)> = HashMap::new();
    for item in &items {
        if let Item::Text(e) = item {
            let g = e.geo();
            if let Some(f) = g.frame {
                let entry = frames
                    .entry(g.page)
                    .or_insert_with(|| (Vec::new(), word_gap(g)));
                if !entry.0.contains(&f) && entry.0.len() < 2 {
                    entry.0.push(f);
                }
            }
        }
    }
    let mut out: Vec<Block> = Vec::new();
    let mut stack: Vec<OpenList> = Vec::new();
    let mut prev: Option<(usize, f32)> = None;
    // The page and the left of the column of the last block set in columns.
    let mut last_frame: Option<(usize, f32)> = None;
    let mut columns: (u8, f32) = (1, 0.0);
    // The page and the bottom of what is above the part of the page in two
    // columns that is set now: where both its columns start.
    let mut columns_top: Option<(usize, f32)> = None;
    // The floats of a page that starts with no break, waiting for the page's
    // first paragraph, so that they are anchored on that page and not at the
    // end of the page before.
    let mut waiting: Vec<Inline> = Vec::new();
    let mut waiting_page = 0usize;
    for (n, item) in items.into_iter().enumerate() {
        let (page_no, item_top, last_page, item_bottom) = spans[n];
        // A page with no paragraph of its own gives its floats a line of
        // their own before the next page's first block.
        if !waiting.is_empty() && page_no > waiting_page {
            out.push(anchor(std::mem::take(&mut waiting), false));
        }
        // A block that starts a page the one before did not reach starts a
        // new page, as far below the margin as on the page, where the page
        // before ended short of where text ends: a page that was full flows
        // on, so a page that holds a line less does not leave one alone.
        let short = |b: f32| {
            ctx.content_bottom == f32::MIN
                || b < 0.6 * h
                || b < ctx.content_bottom - 3.0 * ctx.ratio * ctx.body_size
        };
        let (before, page_break) = match prev {
            Some((p, b)) if p == page_no => (item_top - b, false),
            Some((_, b)) => (item_top - top, short(b)),
            None => (item_top - top, false),
        };
        let before = some(before.max(0.0)).unwrap_or(0.0);
        // A block with nothing in it is left out, and leaves the page break
        // and the change of columns to the block after it.
        let (kept_prev, kept_columns) = (prev, columns);
        prev = Some((last_page, item_bottom));
        // A table, picture or line inside a column of its page is set in
        // that column.
        let in_column = match &item {
            Item::Text(_) | Item::Floats { .. } => None,
            other => {
                let (x0, x1) = match other {
                    Item::Table(t) => (
                        t.xs.first().copied().unwrap_or(0.0),
                        t.xs.last().copied().unwrap_or(0.0),
                    ),
                    Item::Picture { x0, x1, .. } | Item::Rule { x0, x1, .. } => (*x0, *x1),
                    Item::Text(_) | Item::Floats { .. } => (0.0, 0.0),
                };
                frames.get(&page_no).and_then(|(fs, gap)| {
                    fs.iter()
                        .find(|f| x0 >= f.0 - 3.0 && x1 <= f.1 + 3.0)
                        .map(|f| ((2, *gap), *f))
                })
            }
        };
        let (cols, frame) = match &item {
            // Floats are set in the columns the page is in when they come.
            Item::Floats { .. } => (columns, (left, right)),
            Item::Text(e) if e.geo().frame.is_some() => {
                let g = e.geo();
                ((2, word_gap(g)), g.frame.unwrap_or((left, right)))
            }
            _ if in_column.is_some() => in_column.unwrap_or(((1, 0.0), (left, right))),
            _ => (
                (1, 0.0),
                ctx.bounds
                    .get(&page_no)
                    .map_or((left, right), |b| (b.left, b.text_right)),
            ),
        };
        // A block in the right column after one in the left, on one page,
        // starts that column.
        // Only where the left column ended short of where text ends, so a
        // full column that Word sets a line longer flows on.
        let column_break = cols.0 == 2
            && cols == columns
            && last_frame.is_some_and(|(p, l)| p == page_no && frame.0 > l + 1.0)
            && kept_prev.is_some_and(|(p, b)| {
                p == page_no
                    && (ctx.content_bottom == f32::MIN
                        || b < ctx.content_bottom - 1.5 * ctx.ratio * ctx.body_size)
            });
        let kept_frame = last_frame;
        last_frame = (cols.0 == 2).then_some((page_no, frame.0));
        // The look that starts a part of the page in other columns.
        let switch = (cols != columns).then(|| {
            columns = cols;
            (cols.0, round(cols.1))
        });
        if switch.is_some() {
            columns_top = Some(match kept_prev {
                Some((p, b)) if p == page_no && !page_break => (page_no, b),
                _ => (page_no, top),
            });
        } else if cols.0 == 2 && columns_top.is_some_and(|(p, _)| p != page_no) {
            // The part goes on to a new page: its columns start at its top.
            columns_top = Some((page_no, top));
        }
        // The right column starts at the columns' top, as far below it as
        // its first line is in the PDF.
        let before = match columns_top {
            Some((p, y)) if column_break && p == page_no => {
                some((item_top - y).max(0.0)).unwrap_or(0.0)
            }
            _ => before,
        };
        match item {
            Item::Text(Elem::Item {
                ordered,
                bullet,
                indent,
                runs,
                geo,
            }) => {
                let content = ctx.inlines(runs, false);
                if content.is_empty() {
                    prev = kept_prev;
                    columns = kept_columns;
                    last_frame = kept_frame;
                    continue;
                }
                let content = with_floats(&mut waiting, content);
                let (align, mut look) = ctx.para_look(&geo, frame.0, frame.1, true);
                look.bullet = bullet.filter(|_| ordered.is_none());
                look.space_before_pt = Some(before);
                look.space_after_pt = Some(0.0);
                look.page_break_before = page_break;
                look.columns = switch;
                let para = styled(look, Block::Paragraph { content, align });
                if column_break {
                    while !stack.is_empty() {
                        close_list(&mut stack, &mut out);
                    }
                    out.push(styled(
                        BlockLook {
                            line_pt: Some(1.0),
                            space_before_pt: Some(0.0),
                            space_after_pt: Some(0.0),
                            column_break_before: true,
                            ..BlockLook::default()
                        },
                        Block::Paragraph {
                            content: Vec::new(),
                            align: Align::Left,
                        },
                    ));
                }
                while stack
                    .last()
                    .is_some_and(|t| indent < t.indent - SAME_INDENT)
                {
                    close_list(&mut stack, &mut out);
                }
                let level = stack
                    .last()
                    .filter(|t| (indent - t.indent).abs() <= SAME_INDENT);
                let continues = level.is_some_and(|t| match (t.ordered, ordered) {
                    (None, None) => true,
                    (Some(_), Some((n, _))) => n == t.next,
                    _ => false,
                });
                if continues {
                    if let Some(t) = stack.last_mut() {
                        t.items.push(vec![para]);
                        t.next = t.next.saturating_add(1);
                    }
                    continue;
                }
                if level.is_some() {
                    close_list(&mut stack, &mut out);
                } else if stack.len() >= MAX_DEPTH {
                    // Nested as deep as the document may go: the item joins the
                    // list it would have gone inside.
                    if let Some(t) = stack.last_mut() {
                        t.items.push(vec![para]);
                    }
                    continue;
                }
                stack.push(OpenList {
                    indent,
                    ordered: ordered.map(|(start, style)| Ordered { start, style }),
                    items: vec![vec![para]],
                    next: ordered.map_or(0, |(n, _)| n.saturating_add(1)),
                });
            }
            other => {
                while !stack.is_empty() {
                    close_list(&mut stack, &mut out);
                }
                match other {
                    Item::Floats { fixed, floats, .. } => {
                        let content: Vec<Inline> =
                            floats.into_iter().filter_map(|f| ctx.float(f)).collect();
                        if content.is_empty() {
                            prev = kept_prev;
                            columns = kept_columns;
                            last_frame = kept_frame;
                            continue;
                        }
                        if !waiting.is_empty() {
                            out.push(anchor(std::mem::take(&mut waiting), false));
                        }
                        let page_break = page_break || (fixed && !out.is_empty());
                        if !page_break && !fixed && !out.is_empty() {
                            // The page flows on from the one before: they go
                            // in the page's first paragraph.
                            waiting = content;
                            waiting_page = page_no;
                            prev = kept_prev;
                            columns = kept_columns;
                            last_frame = kept_frame;
                            continue;
                        }
                        // One line a point high at the page's top holds them:
                        // the page's first block is set as it would be without.
                        out.push(anchor(content, page_break));
                        prev = Some((page_no, top + 1.0));
                        last_frame = kept_frame;
                    }
                    Item::Text(Elem::Heading(size, runs, geo)) => {
                        let content = ctx.inlines(runs, false);
                        if content.is_empty() {
                            prev = kept_prev;
                            columns = kept_columns;
                            last_frame = kept_frame;
                            continue;
                        }
                        let content = with_floats(&mut waiting, content);
                        let (align, mut look) = ctx.para_look(&geo, frame.0, frame.1, false);
                        look.space_before_pt = Some(before);
                        look.space_after_pt = Some(0.0);
                        look.page_break_before = page_break;
                        look.column_break_before = column_break;
                        look.columns = switch;
                        look.align = Some(align);
                        look.title = ctx.title == Some(n);
                        look.border_bottom = rule_below(&geo);
                        let rank = if look.title {
                            0
                        } else if size == 0 {
                            ctx.levels.len()
                        } else {
                            ctx.levels
                                .iter()
                                .position(|&s| (s - size).abs() <= 5)
                                .unwrap_or(ctx.levels.len())
                        };
                        out.push(styled(
                            look,
                            Block::Heading {
                                level: (rank + 1).min(6) as u8,
                                content,
                                id: None,
                            },
                        ));
                    }
                    Item::Text(Elem::Para(runs, geo)) => {
                        let content = ctx.inlines(runs, false);
                        if content.is_empty() {
                            prev = kept_prev;
                            columns = kept_columns;
                            last_frame = kept_frame;
                            continue;
                        }
                        let content = with_floats(&mut waiting, content);
                        let (align, mut look) = ctx.para_look(&geo, frame.0, frame.1, false);
                        look.space_before_pt = Some(before);
                        look.space_after_pt = Some(0.0);
                        look.page_break_before = page_break;
                        look.column_break_before = column_break;
                        look.columns = switch;
                        look.border_bottom = rule_below(&geo);
                        out.push(styled(look, Block::Paragraph { content, align }));
                    }
                    Item::Text(Elem::Item { .. }) => {}
                    Item::Picture {
                        x0,
                        y0,
                        x1,
                        y1,
                        media,
                        ..
                    } => {
                        let (pw, ph) = (x1 - x0, y1 - y0);
                        let (fl, fr) = frame;
                        let fw = (fr - fl).max(1.0);
                        let centre = (x0 + x1) / 2.0;
                        let mut look = BlockLook {
                            space_before_pt: Some(before),
                            space_after_pt: Some(0.0),
                            line_times: Some(1.0),
                            page_break_before: page_break,
                            column_break_before: column_break,
                            columns: switch,
                            ..BlockLook::default()
                        };
                        let align = if (centre - (fl + fr) / 2.0).abs() <= (0.03 * fw).max(3.0)
                            && x0 - fl > 6.0
                        {
                            Align::Center
                        } else if (x1 - fr).abs() <= 3.0 && x0 - fl > 0.2 * fw {
                            Align::Right
                        } else {
                            look.indent_left_pt = some(x0 - fl);
                            Align::Left
                        };
                        out.push(styled(
                            look,
                            Block::Paragraph {
                                content: with_floats(
                                    &mut waiting,
                                    vec![Inline::Image {
                                        media,
                                        alt: String::new(),
                                        width_pt: Some(round(pw)),
                                        height_pt: Some(round(ph)),
                                    }],
                                ),
                                align,
                            },
                        ));
                    }
                    Item::Rule {
                        x0,
                        x1,
                        width,
                        stripes,
                        ..
                    } if stripes.len() >= 2 => {
                        // A line of colours side by side: a table of one row
                        // whose cells are each one colour's line.
                        let total = (x1 - x0).max(1.0);
                        let frame_left = frame.0;
                        let cell = || Cell {
                            blocks: vec![styled(
                                BlockLook {
                                    line_pt: Some(1.0),
                                    space_before_pt: Some(0.0),
                                    space_after_pt: Some(0.0),
                                    ..BlockLook::default()
                                },
                                Block::Paragraph {
                                    content: Vec::new(),
                                    align: Align::Left,
                                },
                            )],
                            col_span: 1,
                            row_span: 1,
                            align: Align::Left,
                        };
                        let block = Block::Table(Table {
                            caption: Vec::new(),
                            head_rows: 0,
                            rows: vec![stripes.iter().map(|_| cell()).collect()],
                            widths: stripes
                                .iter()
                                .map(|(a, b, _)| ((b - a) / total).max(0.001))
                                .collect(),
                            look: Some(Box::new(TableLook {
                                width_pt: Some(round(total)),
                                indent_pt: Some(round(x0 - frame_left)),
                                cell_pad_pt: Some(0.0),
                                cells: vec![stripes
                                    .iter()
                                    .map(|(_, _, c)| CellLook {
                                        bottom: border(Some((width, *c))),
                                        ..CellLook::default()
                                    })
                                    .collect()],
                                row_heights_pt: Vec::new(),
                            })),
                        });
                        if page_break
                            || column_break
                            || switch.is_some()
                            || !matches!(out.last(), Some(Block::Styled { .. }))
                        {
                            out.push(styled(
                                BlockLook {
                                    line_pt: Some(before.max(1.0)),
                                    space_before_pt: Some(0.0),
                                    space_after_pt: Some(0.0),
                                    page_break_before: page_break,
                                    column_break_before: column_break,
                                    columns: switch,
                                    ..BlockLook::default()
                                },
                                Block::Paragraph {
                                    content: Vec::new(),
                                    align: Align::Left,
                                },
                            ));
                        } else if let Some(Block::Styled { look, .. }) = out.last_mut() {
                            look.space_after_pt = Some(before);
                        }
                        out.push(block);
                    }
                    Item::Rule {
                        x0,
                        x1,
                        width,
                        color,
                        ..
                    } => {
                        let (fl, fr) = frame;
                        let look = BlockLook {
                            space_before_pt: Some(before),
                            space_after_pt: Some(0.0),
                            line_pt: Some(1.0),
                            page_break_before: page_break,
                            column_break_before: column_break,
                            columns: switch,
                            indent_left_pt: some(x0 - fl),
                            indent_right_pt: some(fr - x1),
                            border_bottom: border(Some((width, color))),
                            ..BlockLook::default()
                        };
                        out.push(styled(
                            look,
                            Block::Paragraph {
                                content: Vec::new(),
                                align: Align::Left,
                            },
                        ));
                    }
                    Item::Table(t) => {
                        // A table takes no space above it: the block before it
                        // keeps the gap below itself.
                        let gap = before;
                        let block = table(ctx, t, frame.0);
                        if page_break
                            || column_break
                            || switch.is_some()
                            || !matches!(out.last(), Some(Block::Styled { .. }))
                        {
                            out.push(styled(
                                BlockLook {
                                    line_pt: Some(gap.max(1.0)),
                                    space_before_pt: Some(0.0),
                                    space_after_pt: Some(0.0),
                                    page_break_before: page_break,
                                    column_break_before: column_break,
                                    columns: switch,
                                    ..BlockLook::default()
                                },
                                Block::Paragraph {
                                    content: Vec::new(),
                                    align: Align::Left,
                                },
                            ));
                        } else if let Some(Block::Styled { look, .. }) = out.last_mut() {
                            look.space_after_pt = Some(gap);
                        }
                        out.push(block);
                    }
                }
            }
        }
    }
    while !stack.is_empty() {
        close_list(&mut stack, &mut out);
    }
    if !waiting.is_empty() {
        out.push(anchor(waiting, false));
    }
    (out, page)
}

/// A table's block, its cells' paragraphs set as on the page.
/// `frame_left` is the left of the page or column it is set in.
fn table(ctx: &Ctx<'_>, t: TableItem, frame_left: f32) -> Block {
    let ncols = t.xs.len().saturating_sub(1).max(1);
    let total = t.xs.last().copied().unwrap_or(0.0) - t.xs.first().copied().unwrap_or(0.0);
    let widths: Vec<f32> =
        t.xs.windows(2)
            .map(|w| ((w[1] - w[0]) / total.max(1.0)).max(0.001))
            .collect();
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    let mut looks: Vec<Vec<CellLook>> = Vec::new();
    for (r, row) in t.rows.into_iter().enumerate() {
        let mut cells = Vec::new();
        let mut row_looks = Vec::new();
        for cell in row {
            let x0 = t.xs.get(cell.col).copied().unwrap_or(0.0) + t.pad;
            let x1 =
                t.xs.get((cell.col + cell.cols).min(ncols))
                    .copied()
                    .unwrap_or(x0)
                    - t.pad;
            let y_top = t.row_tops.get(r).copied().unwrap_or(0.0);
            let mut blocks = Vec::new();
            let mut prev: Option<f32> = None;
            let mut align = Align::Left;
            for e in cell.elems {
                let mut geo = e.geo().clone();
                if let Some(p) = cell.pitch {
                    geo.pitch = Some(p);
                    if geo.lines == 1 {
                        geo.lines = 2;
                    }
                }
                let (mut a, mut look) = ctx.para_look(&geo, x0, x1, false);
                if cell.flush_right {
                    a = Align::Right;
                    look.indent_left_pt = None;
                    look.first_line_pt = None;
                    look.indent_right_pt = some(x1 - geo.last_x1.max(geo.x1));
                }
                let mut line = look.line_pt.unwrap_or(geo.size * 1.2);
                // A cell's first line is no taller than the room above its
                // baseline, so the row is as high as on the page.
                if prev.is_none() && geo.lines == 1 {
                    let room = geo.y - y_top + DESCENT * geo.size;
                    if room >= 0.9 * geo.size && room < line {
                        line = room;
                        look.line_pt = Some(round(line));
                    }
                }
                let top = geo.y - line + DESCENT * geo.size;
                let before = match prev {
                    Some(b) => top - b,
                    None => top - y_top,
                };
                look.space_before_pt = some(before.max(0.0)).or(Some(0.0));
                look.space_after_pt = Some(0.0);
                look.tabs.clear();
                prev = Some(geo.last_y + DESCENT * geo.last_size);
                align = a;
                let content = match e {
                    Elem::Para(runs, _) | Elem::Heading(_, runs, _) | Elem::Item { runs, .. } => {
                        ctx.inlines(runs, false)
                    }
                };
                if content.is_empty() {
                    continue;
                }
                blocks.push(styled(look, Block::Paragraph { content, align: a }));
            }
            cells.push(Cell {
                blocks,
                col_span: cell.cols.max(1) as u32,
                row_span: cell.rows.max(1) as u32,
                align,
            });
            row_looks.push(CellLook {
                top: border(cell.top),
                bottom: border(cell.bottom),
                left: border(cell.left),
                right: border(cell.right),
                shade: cell.shade.map(rgb),
            });
        }
        rows.push(cells);
        looks.push(row_looks);
    }
    Block::Table(Table {
        caption: Vec::new(),
        head_rows: t.head_rows,
        rows,
        widths,
        look: Some(Box::new(TableLook {
            width_pt: Some(round(total)),
            indent_pt: Some(round(t.xs[0] - frame_left)),
            cell_pad_pt: Some(round(t.pad)),
            cells: looks,
            row_heights_pt: t.heights.iter().map(|h| round(*h)).collect(),
        })),
    })
}
