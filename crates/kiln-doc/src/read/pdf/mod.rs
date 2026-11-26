//! A PDF's structure and look from its layout: headings, paragraphs joined
//! from their lines, lists, tables, pictures and links, with the fonts, sizes,
//! colours, spacing and indents they are drawn with.
//!
//! The reader looks at where each character is drawn, how big it is, which
//! font and colour it is set in, and at the lines, boxes and pictures drawn
//! around it. It reads what it is sure of and leaves the rest as the plain
//! text reading would give it: one paragraph per line. A PDF it cannot read
//! this way at all is an `Unsupported` error, and the caller falls back to
//! plain text.
//!
//! The caller runs [`forms_are_safe`] first: pdf-extract draws a form by
//! calling itself for it, with no limit.

mod build;
mod collect;
mod columns;
mod fixed;
mod fonts;
mod guard;
mod image;
mod layout;
mod region;

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};

use crate::error::{Error, Result};
use crate::limits::{MAX_BLOCKS, MAX_IMAGE_REFERENCE_BYTES, MAX_MEDIA_BYTES, MAX_TABLE_CELLS};
use crate::model::{Align, Document, Media, MediaId, Running, RunningBit, RunningLine, Style};

pub use guard::{forms_are_safe, forms_are_safe_on, MAX_FORM_DEPTH};

use build::{CellItem, FloatItem, Item, TableItem};
use collect::{Collector, Page, Stop};
use layout::{Body, Bounds, Elem, Geo, Kind, Line, Look, Tagged};

/// Most parts of one link that are read.
const MAX_LINK_QUADS: usize = 64;
/// Most pictures made faded copies of, for being drawn see-through.
const MAX_FADED: usize = 64;
/// Most things set where they are on one page.
const MAX_PAGE_FLOATS: usize = 400;
/// Most things set where they are in a document; past it, pages are read as
/// the run of their text.
const MAX_FLOATS: usize = 20_000;

/// Most links a document's characters are told apart by.
const MAX_LINKS: usize = 60_000;

/// The bullet that a private-use character at the start of a line stands for.
/// A PDF set in the Symbol or Wingdings font gives its glyphs as characters in
/// the private-use area, at 0xF000 plus the font's own code, which Word and
/// every other font show as a box. Only the characters that are bullets in
/// those fonts are taken, and the Wingdings ones only at the start of a line,
/// since their codes are letters in Symbol.
pub fn real_bullet_char(c: char) -> Option<char> {
    Some(match c {
        '\u{F0B7}' => '\u{2022}',
        '\u{F0A7}' => '\u{25AA}',
        '\u{F076}' => '\u{2756}',
        '\u{F0D8}' => '\u{27A2}',
        '\u{F0FC}' => '\u{2713}',
        '\u{F06C}' => '\u{25CF}',
        '\u{F06E}' => '\u{25A0}',
        '\u{F06F}' => '\u{25A1}',
        '\u{F071}' => '\u{2751}',
        _ => return None,
    })
}

/// `line` with Symbol and Wingdings bullets made real characters: the Symbol
/// bullet anywhere, and the others at the start of the line when a space
/// follows.
pub fn real_bullets(line: &str) -> String {
    let indent = line.len() - line.trim_start().len();
    let (lead, rest) = line.split_at(indent);
    let mut chars = rest.chars();
    let mut out = String::from(lead);
    if let Some(c) = chars.next() {
        let bullet = chars
            .as_str()
            .starts_with([' ', '\t'])
            .then(|| real_bullet_char(c))
            .flatten();
        out.push(bullet.unwrap_or(c));
    }
    out.extend(chars.map(|c| if c == '\u{F0B7}' { '\u{2022}' } else { c }));
    out
}

/// The number of a document's non-blank characters, for comparing what a
/// reading kept with another.
pub fn visible_chars(doc: &Document) -> usize {
    use crate::model::{Block, Inline};
    let mut n = 0;
    let mut blocks: Vec<&Block> = doc.blocks.iter().collect();
    let mut inlines: Vec<&Inline> = Vec::new();
    while let Some(b) = blocks.pop() {
        match b {
            Block::Heading { content, .. } | Block::Paragraph { content, .. } => {
                inlines.extend(content)
            }
            Block::List { items, .. } => {
                // Each item's marker was text of the plain reading.
                n += 3 * items.len();
                blocks.extend(items.iter().flatten());
            }
            Block::Quote(inner) => blocks.extend(inner),
            Block::Styled { block, .. } => blocks.push(block),
            Block::Table(t) => blocks.extend(t.rows.iter().flatten().flat_map(|c| &c.blocks)),
            Block::Code { text, .. } => n += text.chars().filter(|c| !c.is_whitespace()).count(),
            Block::Rule | Block::PageBreak => {}
        }
        while let Some(i) = inlines.pop() {
            match i {
                Inline::Text { text, .. } => {
                    n += text.chars().filter(|c| !c.is_whitespace()).count()
                }
                Inline::Link { content, .. } | Inline::Span { content, .. } => {
                    inlines.extend(content)
                }
                Inline::Note(inner) => blocks.extend(inner),
                Inline::Float(f) => {
                    if let crate::model::FloatContent::Text(inner) = &f.content {
                        blocks.extend(inner);
                    }
                }
                Inline::Image { .. } | Inline::Break | Inline::Anchor(_) => {}
            }
        }
    }
    n
}

/// Reads the structure of `doc`. `Unsupported` means that no structure could
/// be made from it, and plain text is what to use; any other error is the
/// file's.
pub fn read_pdf(doc: &lopdf::Document, cancel: &dyn Fn() -> bool) -> Result<Document> {
    // pdf-extract panics on some damaged files.
    match catch_unwind(AssertUnwindSafe(|| read_inner(doc, cancel))) {
        Ok(result) => result,
        Err(_) => Err(Error::Unsupported(
            "a PDF whose layout can't be read".into(),
        )),
    }
}

/// Whether many of the lines are two or more long pieces side by side, which is
/// what columns drawn row by row look like. A few such lines are a resume's
/// entries with their dates, or a table.
fn columns_by_rows(lines: &[Line]) -> bool {
    let rows = lines.iter().filter(|l| l.prose_row).count();
    // Lines one after another on the same baseline: columns drawn row by row,
    // or words drawn from right to left, which the layout reads as a line each.
    let level = lines
        .windows(2)
        .filter(|w| (w[1].y - w[0].y).abs() < 0.2 * w[0].size.max(w[1].size))
        .count();
    (rows >= 3 && rows * 5 >= lines.len()) || (level >= 3 && level * 5 >= lines.len())
}

/// The links of each page's annotations: the address, and the rectangle on
/// the page, top-down. The characters inside a link's rectangle are marked
/// with it.
fn links_of(pdf: &lopdf::Document, pages: &mut [Page]) -> Vec<String> {
    use lopdf::Object;
    let deref = |o: &Object| -> Option<Object> {
        match o {
            Object::Reference(id) => pdf.get_object(*id).ok().cloned(),
            other => Some(other.clone()),
        }
    };
    let mut hrefs: Vec<String> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for ((_, id), page) in pdf.get_pages().into_iter().zip(pages.iter_mut()) {
        // Links are matched with a page's characters only as far as is done
        // in good time.
        let mut work = 0usize;
        let Ok(dict) = pdf.get_dictionary(id) else {
            continue;
        };
        let Some(Object::Array(annots)) = dict.get(b"Annots").ok().and_then(deref) else {
            continue;
        };
        for a in annots.iter().take(10_000) {
            let Some(Object::Dictionary(a)) = deref(a) else {
                continue;
            };
            if !matches!(a.get(b"Subtype"), Ok(Object::Name(n)) if n == b"Link") {
                continue;
            }
            let Some(Object::Dictionary(action)) = a.get(b"A").ok().and_then(deref) else {
                continue;
            };
            let Some(Object::String(uri, _)) = action.get(b"URI").ok().and_then(deref) else {
                continue;
            };
            let Ok(href) = String::from_utf8(uri.clone()) else {
                continue;
            };
            let href = href.trim().to_owned();
            let lower = href.to_ascii_lowercase();
            if !(lower.starts_with("http://")
                || lower.starts_with("https://")
                || lower.starts_with("mailto:"))
                || href.len() > 2048
            {
                continue;
            }
            let Some(Object::Array(rect)) = a.get(b"Rect").ok().and_then(deref) else {
                continue;
            };
            let numbers = |list: &[Object]| -> Vec<f32> {
                list.iter()
                    .take(8 * MAX_LINK_QUADS)
                    .filter_map(|o| match deref(o) {
                        Some(Object::Integer(i)) => Some(i as f32),
                        Some(Object::Real(r)) => Some(r),
                        _ => None,
                    })
                    .collect()
            };
            let nums = numbers(&rect);
            if nums.len() != 4 || nums.iter().any(|v| !v.is_finite()) {
                continue;
            }
            // A link that runs from the end of one line to the start of the
            // next has a rectangle over both lines whole; its quadrilaterals,
            // when it has them, are the parts that are the link.
            let quads = match a.get(b"QuadPoints").ok().and_then(deref) {
                Some(Object::Array(q)) => numbers(&q),
                _ => Vec::new(),
            };
            let corners: Vec<&[f32]> = if quads.len() >= 8
                && quads.len() % 8 == 0
                && quads.iter().all(|v| v.is_finite())
            {
                quads.chunks(8).collect()
            } else {
                vec![&nums[..]]
            };
            let boxes: Vec<(f32, f32, f32, f32)> = corners
                .iter()
                .map(|c| {
                    let xs = c.iter().step_by(2);
                    let ys = c.iter().skip(1).step_by(2);
                    let (lo_x, hi_x) =
                        xs.fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
                    let (lo_y, hi_y) =
                        ys.fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
                    (
                        lo_x - page.llx,
                        hi_x - page.llx,
                        page.ury - hi_y,
                        page.ury - lo_y,
                    )
                })
                .collect();
            if hrefs.len() >= MAX_LINKS {
                return hrefs;
            }
            work = work.saturating_add(page.glyphs.len().saturating_mul(boxes.len()));
            if work > MAX_SHAPE_WORK {
                break;
            }
            let id = match index.get(&href) {
                Some(&i) => i,
                None => {
                    hrefs.push(href.clone());
                    index.insert(href, hrefs.len() - 1);
                    hrefs.len() - 1
                }
            };
            for g in &mut page.glyphs {
                let cx = g.x + g.advance / 2.0;
                let cy = g.y - 0.3 * g.size;
                if boxes.iter().any(|&(x0, x1, y0, y1)| {
                    cx >= x0 && cx <= x1 && cy >= y0 - 1.0 && cy <= y1 + 1.0
                }) {
                    g.link = (id + 1) as u16;
                }
            }
        }
    }
    hrefs
}

/// Marks the characters on a small box of colour, such as a tag drawn behind
/// a word, with the box's colour.
fn shade_runs(page: &mut Page) {
    for (n, f) in page.fills.iter().take(collect::MAX_PAGE_SHAPES).enumerate() {
        if region::whiteish(f.color) || f.y1 - f.y0 > 40.0 || f.x1 - f.x0 > 0.6 * page.width {
            continue;
        }
        let inside: Vec<usize> = page
            .glyphs
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                let (cx, cy) = (g.x + g.advance / 2.0, g.y - 0.3 * g.size);
                cx >= f.x0 && cx <= f.x1 && cy >= f.y0 && cy <= f.y1
            })
            .map(|(i, _)| i)
            .collect();
        let Some(&first) = inside.first() else {
            continue;
        };
        let size = page.glyphs[first].size;
        let ink0 = inside
            .iter()
            .map(|&i| page.glyphs[i].x)
            .fold(f32::MAX, f32::min);
        let ink1 = inside
            .iter()
            .map(|&i| page.glyphs[i].x + page.glyphs[i].advance)
            .fold(f32::MIN, f32::max);
        // A box about the size of its words, not a table cell or a panel.
        if f.y1 - f.y0 <= 2.5 * size && f.x1 - f.x0 <= (ink1 - ink0) + 3.0 * size {
            for i in inside {
                // The top byte tells one box from the next of its colour.
                page.glyphs[i].shade = Some((f.color & 0xFF_FFFF) | ((n as u32 % 255 + 1) << 24));
            }
        }
    }
}

/// A small round or square shape drawn just before a line is that line's
/// bullet: the line becomes a list item that starts with one.
fn shape_bullets(page: &Page, lines: &mut [Line]) {
    for line in lines.iter_mut() {
        let s = line.size;
        let found = page.fills.iter().find(|f| {
            let (w, h) = (f.x1 - f.x0, f.y1 - f.y0);
            let cy = (f.y0 + f.y1) / 2.0;
            w <= 0.6 * s
                && h <= 0.6 * s
                && (w - h).abs() <= 0.25 * s
                && !region::whiteish(f.color)
                && cy >= line.y - 0.7 * s
                && cy <= line.y - 0.05 * s
                && f.x1 <= line.x0 + 0.5
                && line.x0 - f.x1 <= 2.5 * s
        });
        let Some(f) = found else { continue };
        let look = line.runs.first().map(|r| r.1).unwrap_or_default();
        line.runs.insert(0, ("\u{2022} ".to_owned(), look));
        let shift = "\u{2022} ".len();
        line.second_x = line.x0;
        line.x0 = f.x0;
        if let Some(p) = line.pieces.first_mut() {
            p.0 = f.x0;
        }
        for st in line.starts.iter_mut().skip(1) {
            *st += shift;
        }
        for (k, c) in line.cells.iter_mut().enumerate() {
            if k == 0 {
                c.0 = f.x0;
            } else {
                c.3 += shift;
            }
        }
    }
}

/// Joins lines drawn end to end along one edge, as a table's borders are drawn
/// a cell at a time, into one line each.
fn join_rules(rules: &mut Vec<collect::Rule>) {
    let (mut h, mut v): (Vec<collect::Rule>, Vec<collect::Rule>) =
        rules.drain(..).partition(|r| r.horizontal());
    let key = |r: &collect::Rule, across: bool| {
        if across {
            (r.y0 + r.y1) / 2.0
        } else {
            (r.x0 + r.x1) / 2.0
        }
    };
    for (list, across) in [(&mut h, true), (&mut v, false)] {
        list.sort_by(|a, b| {
            key(a, across).total_cmp(&key(b, across)).then(if across {
                a.x0.total_cmp(&b.x0)
            } else {
                a.y0.total_cmp(&b.y0)
            })
        });
        let mut out: Vec<collect::Rule> = Vec::with_capacity(list.len());
        for r in list.drain(..) {
            if let Some(last) = out.last_mut() {
                let same_line = (key(last, across) - key(&r, across)).abs() <= 0.8
                    && (last.width() - r.width()).abs() <= 0.5
                    && last.color == r.color;
                let touches = if across {
                    r.x0 <= last.x1 + 2.5
                } else {
                    r.y0 <= last.y1 + 2.5
                };
                if same_line && touches {
                    last.x0 = last.x0.min(r.x0);
                    last.x1 = last.x1.max(r.x1);
                    last.y0 = last.y0.min(r.y0);
                    last.y1 = last.y1.max(r.y1);
                    continue;
                }
            }
            out.push(r);
        }
        *list = out;
    }
    rules.extend(h);
    rules.extend(v);
}

/// Marks the characters that a line is drawn under as underlined, and the
/// ones a line is drawn through as struck; those lines are `used`.
fn underlines(page: &mut Page, used: &mut [bool]) {
    let mut by_row: HashMap<i32, Vec<usize>> = HashMap::new();
    for (i, g) in page.glyphs.iter().enumerate() {
        by_row
            .entry((g.y / 4.0).floor() as i32)
            .or_default()
            .push(i);
    }
    for (r, rule) in page.rules.iter().enumerate().take(collect::MAX_PAGE_SHAPES) {
        if !rule.horizontal() || rule.width() > 2.0 || used[r] {
            continue;
        }
        let y = (rule.y0 + rule.y1) / 2.0;
        let key = (y / 4.0).floor() as i32;
        let mut under: Vec<usize> = Vec::new();
        let mut through: Vec<usize> = Vec::new();
        for k in key - 6..=key + 6 {
            for &i in by_row.get(&k).map_or(&[][..], |v| &v[..]) {
                let g = &page.glyphs[i];
                let (gx0, gx1) = (g.x, g.x + g.advance.max(0.1));
                let overlap = gx1.min(rule.x1) - gx0.max(rule.x0);
                if overlap < 0.5 * (gx1 - gx0) {
                    continue;
                }
                let below = y - g.y;
                if below >= -0.02 * g.size
                    && below <= 0.3 * g.size
                    && rule.width() <= 0.15 * g.size + 0.5
                {
                    under.push(i);
                } else if below <= -0.15 * g.size && below >= -0.45 * g.size {
                    through.push(i);
                }
            }
        }
        for (set, style) in [(under, Style::UNDERLINE), (through, Style::STRIKE)] {
            if set.is_empty() {
                continue;
            }
            let x0 = set
                .iter()
                .map(|&i| page.glyphs[i].x)
                .fold(f32::MAX, f32::min);
            let x1 = set
                .iter()
                .map(|&i| page.glyphs[i].x + page.glyphs[i].advance)
                .fold(f32::MIN, f32::max);
            // The line goes along the text it marks, not past it, as a table's does.
            if rule.x1 - rule.x0 <= (x1 - x0) + 3.0 * page.glyphs[set[0]].size {
                for &i in &set {
                    page.glyphs[i].style.insert(style);
                }
                used[r] = true;
                break;
            }
        }
    }
}

/// The paragraphs of the lines of a table's cell, set between `left` and `right`.
fn cell_elems(lines: Vec<Line>, page: usize, body: &Body, left: f32, right: f32) -> Vec<Elem> {
    let tagged: Vec<Tagged> = layout::tag_page(lines, body, false, false)
        .into_iter()
        .map(|mut t| {
            if matches!(t.kind, Kind::Heading(_)) {
                t.kind = Kind::Body;
            }
            t
        })
        .collect();
    let mut bounds = HashMap::new();
    bounds.insert(
        page,
        Bounds {
            left,
            right,
            reliable: false,
            text_right: right,
        },
    );
    layout::elems(tagged, body, &bounds)
}

/// Lines across the page drawn apart that stand on one baseline, as labels
/// drawn before their values, made one line: its pieces left to right with a
/// tab between each.
fn same_baseline(lines: Vec<Line>) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::with_capacity(lines.len());
    for line in lines {
        let joins = |o: &Line| {
            // Pieces about a space apart may stand a little higher or lower,
            // as the characters of one line may.
            let near = |gap: f32| gap >= -0.1 * line.size && gap < 0.4 * line.size;
            let rise = if near(line.x0 - o.x1) || near(o.x0 - line.x1) {
                0.45
            } else {
                0.25
            };
            o.col == 0
                && line.col == 0
                && o.page == line.page
                && (o.y - line.y).abs() <= rise * o.size.min(line.size)
                && (o.size - line.size).abs() <= 0.1 * o.size.max(line.size)
                && (line.x0 >= o.x1 - 0.1 * line.size || line.x1 <= o.x0 + 0.1 * line.size)
                && o.pieces.len() + line.pieces.len() <= 8
        };
        // Only the last lines kept are looked at, so a page of very many
        // lines is read in good time.
        let from = out.len().saturating_sub(SAME_BASELINE_WINDOW);
        // A line drawn in between, above this one and over it, is read before
        // it: this one goes on below that, as the next line of a block set to
        // one side, and is not joined across it.
        let found = out[from..]
            .iter()
            .rposition(joins)
            .map(|k| k + from)
            .filter(|&k| {
                !out[k + 1..].iter().any(|m| {
                    m.x0 < line.x1
                        && m.x1 > line.x0
                        && m.y < line.y - 0.5 * line.size
                        && m.y > line.y - 3.0 * line.size.max(m.size)
                })
            });
        match found {
            Some(k) => {
                let other = out.remove(k);
                let (a, b) = if other.x0 < line.x0 {
                    (other, line)
                } else {
                    (line, other)
                };
                // Pieces about a space apart, as a label and its value drawn
                // apart, are one piece.
                let joined = if b.x0 - a.x1 < 0.4 * b.size {
                    close_join(a, b)
                } else {
                    beside_join(a, b)
                };
                out.insert(k, joined);
            }
            None => out.push(line),
        }
    }
    out
}

/// Two lines on one baseline as one, `a` on the left.
fn beside_join(a: Line, b: Line) -> Line {
    let mut runs = a.runs.clone();
    let shift = runs.iter().map(|(t, _)| t.len()).sum::<usize>() + 1;
    let look = runs.last().map(|r| r.1).unwrap_or_default();
    layout::push_text(&mut runs, "	", look);
    for (t, l) in &b.runs {
        layout::push_text(&mut runs, t, *l);
    }
    let mut pieces = a.pieces.clone();
    pieces.extend(b.pieces.iter().copied());
    let mut starts = a.starts.clone();
    starts.extend(b.starts.iter().map(|s| s + shift));
    let mut cells = a.cells.clone();
    cells.extend(b.cells.iter().map(|c| (c.0, c.1, c.2, c.3 + shift)));
    Line {
        x1: b.x1,
        runs,
        chars: a.chars + b.chars,
        bold_all: a.bold_all && b.bold_all,
        row: true,
        prose_row: a.prose_row || b.prose_row,
        pieces,
        starts,
        cells,
        hidden: a.hidden && b.hidden,
        ..a
    }
}

/// Two lines on one baseline about a space apart as one, `a` on the left,
/// its last piece and `b`'s first one piece.
fn close_join(a: Line, b: Line) -> Line {
    let mut runs = a.runs.clone();
    let mut shift = runs.iter().map(|(t, _)| t.len()).sum::<usize>();
    if b.x0 - a.x1 > 0.1 * b.size {
        let look = runs.last().map(|r| r.1).unwrap_or_default();
        layout::push_text(&mut runs, " ", look);
        shift += 1;
    }
    for (t, l) in &b.runs {
        layout::push_text(&mut runs, t, *l);
    }
    let mut pieces = a.pieces.clone();
    let mut rest = b.pieces.iter().copied();
    match (pieces.last_mut(), rest.next()) {
        (Some(last), Some(first)) => {
            last.1 = first.1;
            last.2 += first.2;
        }
        (None, Some(first)) => pieces.push(first),
        _ => {}
    }
    pieces.extend(rest);
    let mut starts = a.starts.clone();
    starts.extend(b.starts.iter().skip(1).map(|s| s + shift));
    let mut cells = a.cells.clone();
    cells.extend(b.cells.iter().map(|c| (c.0, c.1, c.2, c.3 + shift)));
    Line {
        x1: b.x1,
        runs,
        chars: a.chars + b.chars,
        bold_all: a.bold_all && b.bold_all,
        row: a.row || b.row || pieces.len() > 1,
        prose_row: a.prose_row || b.prose_row,
        pieces,
        starts,
        cells,
        hidden: a.hidden && b.hidden,
        ..a
    }
}

/// Most rows of a heading drawn after the text below it.
const MAX_LATE_HEADING_ROWS: usize = 8;

/// A few rows above the first line a page draws, drawn after it, as a
/// heading of labels and values drawn last is: read first, top to bottom.
fn heading_first(lines: &mut Vec<Line>) {
    let Some(first) = lines.first() else {
        return;
    };
    let top = first.y - 0.5 * first.size;
    let above = |l: &Line| l.y < top;
    let n = lines.iter().filter(|l| above(l)).count();
    if n == 0 || n == lines.len() {
        return;
    }
    let mut ys: Vec<(f32, f32)> = lines
        .iter()
        .filter(|l| above(l))
        .map(|l| (l.y, l.size))
        .collect();
    ys.sort_by(|a, b| a.0.total_cmp(&b.0));
    let rows = 1 + ys
        .windows(2)
        .filter(|w| w[1].0 - w[0].0 > 0.3 * w[1].1.max(1.0))
        .count();
    if rows > MAX_LATE_HEADING_ROWS {
        return;
    }
    let (mut head, rest): (Vec<Line>, Vec<Line>) =
        std::mem::take(lines).into_iter().partition(above);
    columns::sort_rows(&mut head);
    head.extend(rest);
    *lines = head;
}

/// Turned characters, such as a watermark drawn across a page, as one line
/// of their text, below the rest of the page.
fn join_turned(lines: Vec<Line>) -> Option<Line> {
    let mut iter = lines.into_iter();
    let mut out = iter.next()?;
    let rest: Vec<Line> = iter.collect();
    // A step between characters much longer than most is a space.
    let mut steps: Vec<f32> = Vec::new();
    let mut prev = (out.x0, out.y);
    for l in &rest {
        steps.push((l.x0 - prev.0).hypot(l.y - prev.1));
        prev = (l.x0, l.y);
    }
    let mut sorted = steps.clone();
    sorted.sort_by(f32::total_cmp);
    let usual = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
    for (l, step) in rest.iter().zip(steps) {
        let look = out.runs.last().map(|r| r.1).unwrap_or_default();
        if step > 1.5 * usual {
            layout::push_text(&mut out.runs, " ", look);
        }
        for (t, lk) in &l.runs {
            layout::push_text(&mut out.runs, t, *lk);
        }
        out.chars += l.chars;
        out.x0 = out.x0.min(l.x0);
        out.x1 = out.x1.max(l.x1);
        out.y = out.y.max(l.y);
    }
    out.row = false;
    out.pieces = vec![(out.x0, out.x1, out.chars)];
    out.starts = vec![0];
    out.cells = vec![(out.x0, out.x1, out.chars, 0)];
    out.second_x = out.x0;
    out.first_word = out.x1 - out.x0;
    Some(out)
}

/// `runs` with the text in the byte range `range` made one tab.
fn tab_for(runs: &layout::Runs, range: std::ops::Range<usize>) -> layout::Runs {
    let mut out: layout::Runs = Vec::with_capacity(runs.len() + 1);
    let mut at = 0usize;
    let mut tabbed = false;
    for (t, l) in runs {
        for (k, ch) in t.char_indices() {
            let byte = at + k;
            if range.contains(&byte) {
                if !tabbed {
                    layout::push_text(&mut out, "	", *l);
                    tabbed = true;
                }
            } else {
                let mut buf = [0u8; 4];
                layout::push_text(&mut out, ch.encode_utf8(&mut buf), *l);
            }
        }
        at += t.len();
    }
    out
}

/// The most characters times shapes a page may have for its shapes to be
/// matched with its characters.
const MAX_SHAPE_WORK: usize = 50_000_000;

/// How many of the lines before it a line drawn apart is looked for among.
const SAME_BASELINE_WINDOW: usize = 64;

/// Most lines in each of two blocks of text set side by side.
const MAX_BESIDE: usize = 12;

/// Blocks of text set side by side, as a name with an address beside it: a
/// run of lines and, after it, a run that goes back up beside it, clear of it
/// to its right. Each is the first line of the left block, of the right one,
/// and one past the last.
fn side_by_side(lines: &[Line]) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    let mut k = 1;
    while k < lines.len() {
        let (prev, here) = (&lines[k - 1], &lines[k]);
        let up = here.y < prev.y - 0.6 * here.size.max(prev.size);
        if !up || here.frame.is_some() || prev.frame.is_some() || here.row || prev.row {
            k += 1;
            continue;
        }
        // The left block: lines going up from `k - 1` that the right one
        // stands beside.
        let mut start = k - 1;
        while start > 0
            && k - start < MAX_BESIDE
            && lines[start - 1].y < lines[start].y
            && lines[start - 1].y >= here.y - 1.5 * lines[start - 1].size
            && !lines[start - 1].row
            && lines[start - 1].frame.is_none()
        {
            start -= 1;
        }
        let left = &lines[start..k];
        let left_x1 = left.iter().map(|l| l.x1).fold(f32::MIN, f32::max);
        // The right block: lines going down from `k`, clear of the left one.
        let mut end = k + 1;
        while end < lines.len()
            && end - k < MAX_BESIDE
            && lines[end].y > lines[end - 1].y
            && lines[end].y <= lines[end - 1].y + 2.5 * lines[end].size
            && !lines[end].row
            && lines[end].frame.is_none()
            && lines[end].x0 >= left_x1 + 0.5 * here.size
        {
            end += 1;
        }
        let right_x0 = lines[k..end].iter().map(|l| l.x0).fold(f32::MAX, f32::min);
        let right_y1 = lines[k..end].iter().map(|l| l.y).fold(f32::MIN, f32::max);
        let gap = right_x0 - left_x1;
        let fits = gap >= 1.0 * here.size
            && left
                .first()
                .is_some_and(|l| here.y >= l.y - 1.5 * here.size.max(l.size))
            && right_y1 <= prev.y + 2.0 * prev.size
            && end - start >= 3;
        if fits {
            out.push((start, k, end));
            k = end + 1;
        } else {
            k += 1;
        }
    }
    out
}

/// Two blocks of text set side by side as a table of one row and two cells,
/// with no lines.
fn beside(left: &[Line], right: &[Line], page: usize, body: &Body) -> TableItem {
    let x0 = left
        .iter()
        .chain(right)
        .map(|l| l.x0)
        .fold(f32::MAX, f32::min);
    let x1 = left
        .iter()
        .chain(right)
        .map(|l| l.x1)
        .fold(f32::MIN, f32::max);
    let left_x1 = left.iter().map(|l| l.x1).fold(f32::MIN, f32::max);
    let right_x0 = right.iter().map(|l| l.x0).fold(f32::MAX, f32::min);
    let mid = (left_x1 + right_x0) / 2.0;
    let top = left
        .iter()
        .chain(right)
        .map(|l| l.y - 1.05 * l.size)
        .fold(f32::MAX, f32::min);
    let bottom = left
        .iter()
        .chain(right)
        .map(|l| l.y + 0.3 * l.size)
        .fold(f32::MIN, f32::max);
    // The right block's lines set flush right: two or more that end together
    // and start apart.
    let right_x1 = right.iter().map(|l| l.x1).fold(f32::MIN, f32::max);
    let flush = right.len() >= 2
        && right.iter().all(|l| right_x1 - l.x1 <= 1.5)
        && right.iter().any(|l| l.x0 - right_x0 > 3.0);
    let cell = |col: usize, lines: &[Line], a: f32, b: f32| CellItem {
        col,
        cols: 1,
        rows: 1,
        elems: cell_elems(lines.to_vec(), page, body, a, b),
        pitch: None,
        top: None,
        bottom: None,
        left: None,
        right: None,
        shade: None,
        flush_right: col == 1 && flush,
    };
    TableItem {
        page,
        last_page: page,
        top,
        bottom,
        xs: vec![x0, mid, x1],
        row_tops: vec![top],
        heights: vec![(bottom - top).max(1.0)],
        rows: vec![vec![cell(0, left, x0, mid), cell(1, right, mid, x1)]],
        head_rows: 0,
        pad: 0.0,
    }
}

/// A paragraph of one line of a table of text.
fn cell_para(
    runs: layout::Runs,
    page: usize,
    y: f32,
    size: f32,
    x0: f32,
    x1: f32,
    lines: usize,
) -> Elem {
    Elem::Para(
        runs,
        Geo {
            page,
            y,
            size,
            last_page: page,
            last_y: y,
            last_size: size,
            lines: lines.max(1),
            x0,
            x1,
            rest_x0: (lines > 1).then_some(x0),
            mid_x1: None,
            last_x1: x1,
            pitch: None,
            pieces: Vec::new(),
            text_x: x0,
            off_centre: true,
            hidden: false,
            solo: false,
            rule_below: None,
            rule_beside: None,
            dots: false,
            frame: None,
            col: 0,
            gap: 0.0,
        },
    )
}

fn read_inner(pdf: &lopdf::Document, cancel: &dyn Fn() -> bool) -> Result<Document> {
    let mut collector = Collector::new(pdf, cancel);
    let drawn = pdf_extract::output_doc(pdf, &mut collector);
    match collector.stop {
        Some(Stop::Cancelled) => return Err(Error::Cancelled),
        Some(Stop::TooBig) => return Err(Error::TooLarge("the PDF's pages")),
        None => {}
    }
    if drawn.is_err() || collector.pages.is_empty() {
        return Err(Error::Unsupported(
            "a PDF whose layout can't be read".into(),
        ));
    }
    let fonts = std::mem::take(&mut collector.fonts);
    let pictures = std::mem::take(&mut collector.pictures);
    let mut pages = std::mem::take(&mut collector.pages);
    let links = links_of(pdf, &mut pages);

    // Each page: its lines drawn under or through text, its grids, and the
    // lines of the text outside them and inside each cell.
    let mut used: Vec<Vec<bool>> = Vec::with_capacity(pages.len());
    let mut certain: Vec<bool> = Vec::with_capacity(pages.len());
    let mut by_page: Vec<Vec<Line>> = Vec::with_capacity(pages.len());
    let mut grids: Vec<Vec<(region::Grid, Vec<Vec<Line>>)>> = Vec::with_capacity(pages.len());
    // The left column of the last page set in columns, and their gap.
    let mut last_columns: Option<((f32, f32), f32)> = None;
    // What each page sets where it is, and whether that is all it holds.
    let mut floats: Vec<Vec<FloatItem>> = Vec::with_capacity(pages.len());
    let mut fixed_page: Vec<bool> = Vec::with_capacity(pages.len());
    let mut float_count = 0usize;
    for (i, page) in pages.iter_mut().enumerate() {
        if cancel() {
            return Err(Error::Cancelled);
        }
        join_rules(&mut page.rules);
        let all: Vec<usize> = (0..page.glyphs.len()).collect();
        let whole = layout::lines_of(page, i, &all);
        let rowish = columns_by_rows(&whole);
        let mut sure = !(page.glyphs.is_empty() || page.turned * 20 > page.glyphs.len());
        let mut page_used = vec![false; page.rules.len()];
        let mut page_grids = Vec::new();
        let mut flow = whole.clone();
        // A page with more shapes against its characters than can be read in
        // good time is read for its text and columns only.
        let shapes = page.rules.len() + page.fills.len();
        let heavy = page.busy || page.glyphs.len().saturating_mul(shapes) > MAX_SHAPE_WORK;
        let mut page_floats: Vec<FloatItem> = Vec::new();
        // A page of three columns or more, which the run of the text can't
        // follow, is set as a box of text for each column, with its lines and
        // pictures where they are.
        // Not a table drawn with lines: that is read as a table.
        let cols = if sure && !heavy && float_count < MAX_FLOATS {
            fixed::columns(page).filter(|_| {
                let mut scratch = vec![false; page.rules.len()];
                region::grids(page, &mut scratch)
                    .iter()
                    .all(|g| g.cells.len() < 4)
            })
        } else {
            None
        };
        if let Some(cols) = cols {
            underlines(page, &mut page_used);
            shade_runs(page);
            page_floats.extend(fixed::frames(page, i, &cols));
            let turned: Vec<usize> = (0..page.glyphs.len())
                .filter(|&g| page.glyphs[g].turned)
                .collect();
            match fixed::stamp(page, i, &turned) {
                Some(f) => page_floats.push(f),
                None => {
                    if let Some(l) = join_turned(layout::lines_of(page, i, &turned)) {
                        page_floats.push(FloatItem::Text {
                            x0: l.x0,
                            y0: l.y - 1.2 * l.size,
                            width: (l.x1 - l.x0) * 1.1 + l.size,
                            height: 1.4 * l.size,
                            turn: 0.0,
                            paras: vec![build::FramePara {
                                lines: vec![l.runs],
                                look: crate::model::BlockLook {
                                    space_before_pt: Some(0.0),
                                    space_after_pt: Some(0.0),
                                    line_pt: Some(1.2 * l.size),
                                    ..crate::model::BlockLook::default()
                                },
                                align: Align::Left,
                            }],
                        });
                    }
                }
            }
            for (r, rule) in page.rules.iter().enumerate() {
                if page_used[r] || page_floats.len() >= MAX_PAGE_FLOATS {
                    continue;
                }
                let (mx, my) = ((rule.x0 + rule.x1) / 2.0, (rule.y0 + rule.y1) / 2.0);
                let (x0, y0, x1, y1) = if rule.horizontal() {
                    (rule.x0, my, rule.x1, my)
                } else {
                    (mx, rule.y0, mx, rule.y1)
                };
                page_floats.push(FloatItem::Line {
                    x0,
                    y0,
                    x1,
                    y1,
                    width: rule.width(),
                    color: rule.color,
                });
            }
            float_count += page_floats.len();
            floats.push(page_floats);
            fixed_page.push(true);
            used.push(page_used);
            certain.push(true);
            by_page.push(Vec::new());
            grids.push(Vec::new());
            last_columns = None;
            continue;
        }
        if sure {
            if !heavy {
                underlines(page, &mut page_used);
                shade_runs(page);
            }
            let found = if heavy {
                Vec::new()
            } else {
                region::grids(page, &mut page_used)
            };
            let mut in_cell: Vec<Vec<Vec<usize>>> = found
                .iter()
                .map(|g| vec![Vec::new(); g.cells.len()])
                .collect();
            let mut outside: Vec<usize> = Vec::new();
            // A few turned characters on an upright page, such as a
            // watermark drawn across it, are read after the rest.
            let mut turned: Vec<usize> = Vec::new();
            for (gi, g) in page.glyphs.iter().enumerate() {
                if g.turned {
                    turned.push(gi);
                    continue;
                }
                let (cx, cy) = (g.x + g.advance / 2.0, g.y - 0.3 * g.size);
                match found
                    .iter()
                    .enumerate()
                    .find_map(|(k, grid)| grid.cell_at(cx, cy).map(|c| (k, c)))
                {
                    Some((k, c)) => in_cell[k][c].push(gi),
                    None => outside.push(gi),
                }
            }
            flow = layout::lines_of(page, i, &outside);
            for (grid, cells) in found.into_iter().zip(in_cell) {
                let lines = cells.iter().map(|c| layout::lines_of(page, i, c)).collect();
                page_grids.push((grid, lines));
            }
            // Two columns, drawn one after the other or a row of both at a
            // time, are read in column order. Lines side by side that are
            // not columns leave the page as its plain text.
            let pictures: Vec<(f32, f32, f32, f32)> = page
                .pictures
                .iter()
                .map(|p| (p.x0, p.y0, p.x1, p.y1))
                .collect();
            match columns::split(&flow, page.width, &pictures) {
                Some(lines) => {
                    flow = lines;
                    last_columns = flow
                        .iter()
                        .find(|l| l.col == 1)
                        .and_then(|l| l.frame.map(|f| (f, l.gap)));
                }
                None if rowish => sure = false,
                None => {
                    if !last_columns.is_some_and(|(f, gap)| columns::carry(&mut flow, f, gap)) {
                        last_columns = None;
                        heading_first(&mut flow);
                    }
                }
            }
            if !heavy {
                shape_bullets(page, &mut flow);
            }
            flow = same_baseline(flow);
            // A line of characters slanted across the page, as a stamp, is
            // set where it is, turned as it is drawn.
            match fixed::stamp(page, i, &turned).filter(|_| float_count < MAX_FLOATS) {
                Some(f) => {
                    float_count += 1;
                    page_floats.push(f);
                }
                None => flow.extend(join_turned(layout::lines_of(page, i, &turned))),
            }
        }
        if !sure {
            flow = whole;
            page_grids.clear();
            // The plain reading has the stamp's text.
            float_count -= page_floats.len();
            page_floats.clear();
        }
        used.push(page_used);
        certain.push(sure);
        by_page.push(flow);
        grids.push(page_grids);
        floats.push(page_floats);
        fixed_page.push(false);
    }
    let running_lines = drop_running(&pages, &mut by_page);
    // The lowest that the text, the tables and the pictures reach on a page.
    // The last page is filled only as far as the text goes, so it does not count.
    let mut content_bottom = f32::MIN;
    for (i, lines) in by_page
        .iter()
        .enumerate()
        .take(by_page.len().saturating_sub(1))
    {
        for l in lines {
            content_bottom = content_bottom.max(l.y + 0.22 * l.size);
        }
        for (g, _) in &grids[i] {
            content_bottom = content_bottom.max(g.ys.last().copied().unwrap_or(f32::MIN));
        }
        for p in &pages[i].pictures {
            if p.y1 < 0.98 * pages[i].height {
                content_bottom = content_bottom.max(p.y1 + 3.0);
            }
        }
    }
    let structured: Vec<Line> = by_page
        .iter()
        .zip(&certain)
        .filter(|(_, c)| **c)
        .flat_map(|(l, _)| l.iter().cloned())
        .collect();
    // With no page read by its layout there is no body text to measure, and
    // none of the numbers are used.
    let body = Body::of(&structured).unwrap_or(Body {
        size: 10.0,
        pitch: 12.0,
    });
    let ignore = body.everywhere(&structured);
    // A document of mostly headings is a slide deck or a poster, not text.
    let headings = {
        let big = structured
            .iter()
            .filter(|l| l.size >= body.size * 1.12 && l.size - body.size >= 1.0)
            .count();
        structured.len() < 20 || big * 10 <= structured.len() * 4
    };
    drop(structured);

    // Media: the pictures that are placed, once each.
    let mut media = Media::default();
    let mut media_ids: HashMap<u32, MediaId> = HashMap::new();
    // Pictures drawn see-through, faded: by picture and opacity in hundredths.
    let mut faded_ids: HashMap<(u32, u8), Option<MediaId>> = HashMap::new();
    let mut faded_bytes = 0u64;
    // The bytes of the pictures set where they are, once for each time.
    let mut float_bytes = 0u64;

    let numbers: Vec<u32> = pdf.get_pages().keys().copied().collect();
    let mut tagged = Vec::new();
    let mut bounds: HashMap<usize, Bounds> = HashMap::new();
    // Tables, pictures and lines, by page, with the top each starts at.
    let mut others: Vec<(usize, f32, Item)> = Vec::new();
    let repeated = repeated_pictures(&pages);
    let furniture = same_place_pictures(&pages);
    let repeated_lines = repeated_rules(&pages);
    let columns: Vec<Option<Columns>> = by_page.iter().map(|lines| columns_of(lines)).collect();
    for (i, lines) in by_page.into_iter().enumerate() {
        if cancel() {
            return Err(Error::Cancelled);
        }
        let page = &pages[i];
        // Pictures: not the ones that repeat in the page's top or bottom, not
        // a scan under recognised text, and not one drawn behind lines of text,
        // as a watermark is.
        let hidden_text = page.glyphs.iter().any(|g| g.hidden);
        for p in &page.pictures {
            let area = (p.x1 - p.x0) * (p.y1 - p.y0);
            if hidden_text && area > 0.5 * page.width * page.height {
                continue;
            }
            // A picture drawn at one place on page after page, as a letterhead
            // or a seal is, is set there on each.
            let dropped_before = repeated.contains(&(i, p.picture));
            let mut repeats = dropped_before || furniture.contains(&(i, p.picture));
            // A picture behind lines of text, as a seal or a watermark is, is
            // set where it is, behind them.
            let behind = if fixed_page[i] {
                page.glyphs
                    .iter()
                    .filter(|g| g.x < p.x1 && g.x + g.advance > p.x0 && g.y > p.y0 && g.y < p.y1)
                    .take(20)
                    .count()
                    >= 20
            } else {
                // Lines of text over it, or a few of a stamp's characters.
                let over = lines
                    .iter()
                    .filter(|l| l.x0 < p.x1 && l.x1 > p.x0 && l.y > p.y0 && l.y - l.size < p.y1)
                    .take(3)
                    .count()
                    >= 3;
                // One drawn on page after page goes behind any text over it,
                // so as not to hide it.
                let under = repeats
                    && lines
                        .iter()
                        .any(|l| l.x0 < p.x1 && l.x1 > p.x0 && l.y > p.y0 && l.y - l.size < p.y1);
                let stamped = page
                    .glyphs
                    .iter()
                    .filter(|g| g.turned && g.x > p.x0 && g.x < p.x1 && g.y > p.y0 && g.y < p.y1)
                    .take(3)
                    .count()
                    >= 3;
                over || under || stamped
            };
            let Some(pic) = pictures.get(p.picture as usize) else {
                continue;
            };
            let mut floating = behind || repeats || fixed_page[i];
            if floating {
                let size = pic.bytes.len() as u64;
                if float_count >= MAX_FLOATS
                    || floats[i].len() >= MAX_PAGE_FLOATS
                    || float_bytes.saturating_add(size) > MAX_IMAGE_REFERENCE_BYTES / 2
                {
                    // Past the caps, what was left out before is left out, and
                    // a picture that flowed before flows.
                    if behind || dropped_before || fixed_page[i] {
                        continue;
                    }
                    floating = false;
                    repeats = false;
                } else {
                    float_bytes += size;
                }
            }
            let id = if p.alpha < 0.98
                && faded_ids.len() < MAX_FADED
                && faded_bytes < MAX_MEDIA_BYTES / 4
            {
                if cancel() {
                    return Err(Error::Cancelled);
                }
                let key = (p.picture, (p.alpha * 100.0).round() as u8);
                *faded_ids.entry(key).or_insert_with(|| {
                    image::faded(pic, p.alpha).map(|f| {
                        faded_bytes += f.bytes.len() as u64;
                        media.add(
                            f.mime,
                            f.bytes,
                            &format!("picture{}-{}", p.picture + 1, key.1),
                        )
                    })
                })
            } else {
                None
            };
            let id = id.unwrap_or_else(|| {
                *media_ids.entry(p.picture).or_insert_with(|| {
                    media.add(
                        pic.mime,
                        pic.bytes.clone(),
                        &format!("picture{}", p.picture + 1),
                    )
                })
            });
            // A picture that runs off the page is cut to it.
            let (x0, x1) = (p.x0.max(0.0), p.x1.min(page.width));
            let (y0, y1) = (p.y0.max(0.0), p.y1.min(page.height));
            if x1 - x0 < 2.0 || y1 - y0 < 2.0 {
                continue;
            }
            if floating {
                float_count += 1;
                floats[i].push(FloatItem::Picture {
                    x0,
                    y0,
                    x1,
                    y1,
                    media: id,
                    behind,
                    repeats,
                });
                continue;
            }
            others.push((
                i,
                y0,
                Item::Picture {
                    page: i,
                    x0,
                    y0,
                    x1,
                    y1,
                    media: id,
                },
            ));
        }
        let page_floats = std::mem::take(&mut floats[i]);
        if !page_floats.is_empty() {
            others.push((
                i,
                f32::MIN,
                Item::Floats {
                    page: i,
                    fixed: fixed_page[i],
                    floats: page_floats,
                },
            ));
        }
        if fixed_page[i] {
            continue;
        }
        if certain[i] {
            let mut lines = lines;
            let right_guess = lines.iter().map(|l| l.x1).fold(0.0f32, f32::max);
            let tables = region::text_tables(&lines, &page.rules, &mut used[i], right_guess);
            let mut taken = vec![false; lines.len()];
            for (start, split, end) in side_by_side(&lines) {
                if taken[start..end].iter().any(|t| *t) {
                    continue;
                }
                taken[start..end].iter_mut().for_each(|x| *x = true);
                let t = beside(&lines[start..split], &lines[split..end], i, &body);
                others.push((i, t.top, Item::Table(t)));
            }
            for t in tables {
                if taken[t.start..t.end].iter().any(|x| *x) {
                    continue;
                }
                taken[t.start..t.end].iter_mut().for_each(|x| *x = true);
                others.push((
                    i,
                    t.rows.first().map_or(0.0, |r| r.y - 1.6 * r.size),
                    Item::Table(text_table(t, i, &body)),
                ));
            }
            let mut k = 0;
            lines.retain(|_| {
                k += 1;
                !taken[k - 1]
            });
            for (grid, cells) in std::mem::take(&mut grids[i]) {
                if let Some(t) = grid_table(grid, cells, i, &body) {
                    others.push((i, t.top, Item::Table(t)));
                }
            }
            // Lines across the text that are not part of a table; of lines
            // drawn over each other, the longest.
            let mut across: Vec<(collect::Rule, Stripes)> = stripe_rules(
                page.rules
                    .iter()
                    .enumerate()
                    .filter(|(r, rule)| {
                        !used[i][*r]
                            && !repeated_lines.contains(&(i, *r))
                            && rule.horizontal()
                            && rule.y0 >= 0.04 * page.height
                            && rule.y1 <= 0.96 * page.height
                    })
                    .map(|(_, rule)| *rule)
                    .collect(),
            );
            across.retain(|(rule, _)| rule.x1 - rule.x0 >= 0.2 * page.width);
            across.sort_by(|(a, _), (b, _)| (b.x1 - b.x0).total_cmp(&(a.x1 - a.x0)));
            let mut kept: Vec<(collect::Rule, Stripes)> = Vec::new();
            for (rule, stripes) in across {
                let over = kept.iter().any(|(k, _)| {
                    ((k.y0 + k.y1) - (rule.y0 + rule.y1)).abs() / 2.0 <= 2.5
                        && k.x0 <= rule.x1
                        && rule.x0 <= k.x1
                });
                if !over {
                    kept.push((rule, stripes));
                }
            }
            for (rule, stripes) in kept {
                others.push((
                    i,
                    rule.y0,
                    Item::Rule {
                        page: i,
                        x0: rule.x0,
                        x1: rule.x1,
                        y: (rule.y0 + rule.y1) / 2.0,
                        width: rule.width(),
                        color: rule.color,
                        stripes,
                    },
                ));
            }
            let t = layout::tag_page(
                lines,
                &body,
                headings,
                headings && !ignore.contains(Style::BOLD),
            );
            bounds.insert(i, layout::margins(&t, &body, page.width));
            tagged.extend(t);
        } else {
            // What the plain reading has for the page, as it is.
            let mut text = String::new();
            let read = match numbers.get(i) {
                Some(&n) => {
                    let mut out = pdf_extract::PlainTextOutput::new(&mut text);
                    pdf_extract::output_doc_page(pdf, &mut out, n)
                }
                None => Ok(()),
            };
            if read.is_err() {
                return Err(Error::Unsupported(
                    "a PDF whose layout can't be read".into(),
                ));
            }
            tagged.extend(layout::tag_text(i, &text));
        }
    }
    let mut elems = layout::elems(tagged, &body, &bounds);
    // The dots of a table of contents' line are a tab drawn as dots.
    for e in &mut elems {
        let (Elem::Para(runs, g) | Elem::Heading(_, runs, g) | Elem::Item { runs, geo: g, .. }) = e;
        if g.lines == 1 {
            let text: String = runs.iter().map(|(t, _)| t.as_str()).collect();
            if let Some(range) = layout::leader_dots(&text) {
                *runs = tab_for(runs, range);
                g.dots = true;
            }
        }
    }
    let mut others: Vec<(usize, u8, f32, Item)> = others
        .into_iter()
        .map(|(page, y, item)| {
            let (x0, x1) = item_x(&item);
            let band = band_of(columns.get(page).copied().flatten(), x0, x1, y);
            (page, band, y, item)
        })
        .collect();
    others.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.total_cmp(&b.2)));
    let items = merge(elems, others, &columns);
    let items = attach_rules(items);
    let items = join_tables(items, &pages);

    // The title: the first heading, on the first page, bigger than any other.
    let mut levels = layout::heading_sizes_of(items.iter().filter_map(|i| match i {
        Item::Text(e) => Some(e),
        _ => None,
    }));
    let title =
        items
            .iter()
            .position(|i| matches!(i, Item::Text(Elem::Heading(..))))
            .filter(|&n| {
                let Item::Text(Elem::Heading(size, _, g)) = &items[n] else {
                    return false;
                };
                let alone = items
            .iter()
            .filter(|i| matches!(i, Item::Text(Elem::Heading(s, ..)) if (*s - *size).abs() <= 5))
            .count()
            == 1;
                g.page == 0
                    && g.lines <= 2
                    && *size > 0
                    && levels.first() == Some(size)
                    && alone
                    && levels.len() >= 2
            });
    if title.is_some() && !levels.is_empty() {
        levels.remove(0);
    }
    let mut ratios: Vec<f32> = items
        .iter()
        .filter_map(|i| match i {
            Item::Text(e) => e
                .geo()
                .pitch
                .filter(|_| e.geo().lines > 1)
                .map(|p| p / e.geo().size),
            _ => None,
        })
        .filter(|r| r.is_finite())
        .collect();
    ratios.sort_by(f32::total_cmp);
    let ratio = ratios
        .get(ratios.len() / 2)
        .copied()
        .unwrap_or(1.2)
        .clamp(1.1, 1.6);
    let (mut flush, mut ragged) = (0, 0);
    for i in &items {
        if let Item::Text(Elem::Para(_, g)) = i {
            if let (Some((a, b)), Some(bd)) = (g.mid_x1, bounds.get(&g.page)) {
                if b - a <= 2.0 && (b - bd.right).abs() <= 3.0 {
                    flush += 1;
                } else {
                    ragged += 1;
                }
            }
        }
    }
    let ctx = build::Ctx {
        fonts: &fonts,
        links: &links,
        bounds: &bounds,
        content_bottom,
        body_size: body.size,
        body_pitch: body.pitch,
        ignore,
        levels,
        ratio,
        justified: flush >= 2 && flush * 2 > ragged * 3,
        title,
    };
    let size = pages
        .first()
        .map_or((612.0, 792.0), |p| (p.width, p.height));
    let (blocks, page) = build::build(items, &ctx, size);
    let running = running_of(
        &pages,
        &running_lines,
        page.margins_pt[3],
        page.width_pt - page.margins_pt[1],
        &ctx,
    );
    let mut doc = Document {
        blocks,
        media,
        page: Some(page),
        running: running.map(Box::new),
        ..Document::default()
    };
    if cancel() {
        return Err(Error::Cancelled);
    }
    super::check_limits_full(
        &doc,
        MAX_BLOCKS,
        MAX_TABLE_CELLS,
        MAX_MEDIA_BYTES,
        MAX_IMAGE_REFERENCE_BYTES,
        cancel,
    )?;
    crate::normalise::normalise(&mut doc);
    if doc.blocks.is_empty() {
        return Err(Error::Unsupported("a PDF with no text".into()));
    }
    Ok(doc)
}

/// The parts of a line drawn in colours side by side: left, right and colour.
type Stripes = Vec<(f32, f32, u32)>;

/// The most parts of other colours one line is made of.
const MAX_STRIPES: usize = 8;

/// `rules`, with lines of other colours that meet end to end on one height
/// made one line of their parts.
fn stripe_rules(mut rules: Vec<collect::Rule>) -> Vec<(collect::Rule, Stripes)> {
    let mid = |r: &collect::Rule| (r.y0 + r.y1) / 2.0;
    rules.sort_by(|a, b| mid(a).total_cmp(&mid(b)).then(a.x0.total_cmp(&b.x0)));
    let mut out: Vec<(collect::Rule, Stripes)> = Vec::with_capacity(rules.len());
    for r in rules {
        if let Some((last, stripes)) = out.last_mut() {
            let last_color = stripes.last().map_or(last.color, |s| s.2);
            if (mid(last) - mid(&r)).abs() <= 0.5
                && (last.width() - r.width()).abs() <= 0.5
                && (r.x0 - last.x1).abs() <= 1.0
                && r.color != last_color
                && stripes.len() < MAX_STRIPES
            {
                if stripes.is_empty() {
                    stripes.push((last.x0, last.x1, last.color));
                }
                stripes.push((r.x0, r.x1, r.color));
                last.x1 = r.x1;
                last.y0 = last.y0.min(r.y0);
                last.y1 = last.y1.max(r.y1);
                continue;
            }
        }
        out.push((r, Vec::new()));
    }
    out
}

/// The lines drawn in the same place in the top or bottom of three or more
/// pages (both, in a document of two): a running header's or footer's rule.
fn repeated_rules(pages: &[Page]) -> std::collections::HashSet<(usize, usize)> {
    let need = match pages.len() {
        0 | 1 => usize::MAX,
        2 => 2,
        _ => 3,
    };
    let mut seen: HashMap<(i32, i32, i32), Vec<(usize, usize)>> = HashMap::new();
    for (i, p) in pages.iter().enumerate() {
        for (r, rule) in p.rules.iter().enumerate().take(collect::MAX_PAGE_SHAPES) {
            let y = (rule.y0 + rule.y1) / 2.0;
            if rule.horizontal() && (y < 0.15 * p.height || y > 0.85 * p.height) {
                let key = (
                    (y / 3.0).round() as i32,
                    (rule.x0 / 6.0).round() as i32,
                    (rule.x1 / 6.0).round() as i32,
                );
                seen.entry(key).or_default().push((i, r));
            }
        }
    }
    seen.into_values()
        .filter(|on| {
            let mut pages: Vec<usize> = on.iter().map(|(i, _)| *i).collect();
            pages.dedup();
            pages.len() >= need
        })
        .flatten()
        .collect()
}

/// The pictures drawn in the top or bottom of three or more pages (both,
/// in a document of two): a letterhead or a logo in a running header.
fn repeated_pictures(pages: &[Page]) -> std::collections::HashSet<(usize, u32)> {
    let need = match pages.len() {
        0 | 1 => usize::MAX,
        2 => 2,
        _ => 3,
    };
    let mut seen: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, p) in pages.iter().enumerate() {
        for pic in &p.pictures {
            if pic.y1 < 0.15 * p.height || pic.y0 > 0.85 * p.height {
                seen.entry(pic.picture).or_default().push(i);
            }
        }
    }
    seen.into_iter()
        .filter(|(_, on)| on.len() >= need)
        .flat_map(|(pic, on)| on.into_iter().map(move |i| (i, pic)))
        .collect()
}

/// The pictures drawn at one place on three or more pages (both, in a
/// document of two), wherever on the page.
fn same_place_pictures(pages: &[Page]) -> std::collections::HashSet<(usize, u32)> {
    let need = match pages.len() {
        0 | 1 => usize::MAX,
        2 => 2,
        _ => 3,
    };
    let mut seen: HashMap<(u32, [i32; 4]), Vec<usize>> = HashMap::new();
    for (i, p) in pages.iter().enumerate() {
        for pic in &p.pictures {
            let at = [pic.x0, pic.y0, pic.x1, pic.y1].map(|v| (v / 2.0).round() as i32);
            let on = seen.entry((pic.picture, at)).or_default();
            if on.last() != Some(&i) {
                on.push(i);
            }
        }
    }
    seen.into_iter()
        .filter(|(_, on)| on.len() >= need)
        .flat_map(|((pic, _), on)| on.into_iter().map(move |i| (i, pic)))
        .collect()
}

/// Where a page's two columns part and the top of them.
#[derive(Clone, Copy)]
struct Columns {
    mid: f32,
    top: f32,
}

fn columns_of(lines: &[Line]) -> Option<Columns> {
    let right = lines.iter().filter(|l| l.col == 2);
    let mid = right
        .clone()
        .filter_map(|l| l.frame.map(|f| f.0 - l.gap / 2.0))
        .next()?;
    let top = lines
        .iter()
        .filter(|l| l.col > 0)
        .map(|l| l.y - l.size)
        .fold(f32::MAX, f32::min);
    Some(Columns { mid, top })
}

/// Which part of a page a thing is in, in reading order: above its columns
/// (or anywhere on a page without them), the first column, the second, or
/// below them.
fn band_of(cols: Option<Columns>, x0: f32, x1: f32, y: f32) -> u8 {
    let Some(c) = cols else { return 0 };
    if y < c.top - 2.0 {
        0
    } else if x1 <= c.mid + 1.0 {
        1
    } else if x0 >= c.mid - 1.0 {
        2
    } else {
        3
    }
}

/// How far across the page a table, picture or line reaches.
fn item_x(item: &Item) -> (f32, f32) {
    match item {
        Item::Table(t) => (
            t.xs.first().copied().unwrap_or(0.0),
            t.xs.last().copied().unwrap_or(0.0),
        ),
        Item::Picture { x0, x1, .. } | Item::Rule { x0, x1, .. } => (*x0, *x1),
        Item::Text(e) => (e.geo().x0, e.geo().x1),
        Item::Floats { .. } => (0.0, 0.0),
    }
}

/// The paragraphs in reading order, with each table, picture and line put
/// before the first paragraph of its part of its page that starts below its
/// top.
fn merge(
    elems: Vec<Elem>,
    others: Vec<(usize, u8, f32, Item)>,
    columns: &[Option<Columns>],
) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::with_capacity(elems.len() + others.len());
    let mut rest = others.into_iter().peekable();
    for e in elems {
        let g = e.geo();
        let (page, top) = (g.page, g.y - g.size);
        let cols = columns.get(page).copied().flatten();
        // Text across a page of columns is above them or below them.
        let band = match (g.col, cols) {
            (0, Some(c)) if top >= c.top - 2.0 => 3,
            (0, _) => 0,
            (c, _) => c,
        };
        while let Some((p, b, y, _)) = rest.peek() {
            if *p < page || (*p == page && (*b < band || (*b == band && *y < top)) && !g.solo) {
                if let Some((_, _, _, item)) = rest.next() {
                    out.push(item);
                }
            } else {
                break;
            }
        }
        out.push(Item::Text(e));
    }
    out.extend(rest.map(|(_, _, _, item)| item));
    out
}

/// A line just below a paragraph or heading, across most of it, is that
/// paragraph's bottom border.
fn attach_rules(items: Vec<Item>) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::with_capacity(items.len());
    for item in items {
        if let Item::Rule {
            page,
            x0,
            x1,
            y,
            width,
            color,
            stripes,
        } = &item
        {
            if !stripes.is_empty() {
                out.push(item);
                continue;
            }
            if let Some(Item::Text(e)) = out.last_mut() {
                let (runs, g) = match e {
                    Elem::Heading(_, r, g) | Elem::Para(r, g) => (Some(r), Some(g)),
                    Elem::Item { .. } => (None, None),
                };
                if let (Some(runs), Some(g)) = (runs, g) {
                    // A line that goes on from the end of the text, at its
                    // height: a tab struck through, which draws its line
                    // halfway up the text as the page does.
                    let beside = g.last_page == *page
                        && g.lines == 1
                        && g.rule_beside.is_none()
                        && *y <= g.last_y + 0.2 * g.last_size
                        && *y >= g.last_y - g.last_size
                        && *x0 >= g.last_x1 - 1.0
                        && *x0 - g.last_x1 <= 4.0 * g.last_size
                        && *width <= 2.0;
                    if beside {
                        let look = runs.last().map(|r| r.1).unwrap_or_default();
                        let plain = layout::Look {
                            color: *color,
                            style: Style::default(),
                            link: 0,
                            shade: None,
                            ..look
                        };
                        // A line that starts a space or more after the text:
                        // a plain tab to where it starts.
                        let apart = *x0 - g.last_x1 > 0.4 * g.last_size;
                        if apart {
                            layout::push_text(runs, "\t", plain);
                        }
                        let struck = layout::Look {
                            style: Style::STRIKE,
                            ..plain
                        };
                        layout::push_text(runs, "\t", struck);
                        g.rule_beside = Some((apart.then_some(*x0), *x1));
                        continue;
                    }
                    let below = *y - g.last_y;
                    if g.last_page == *page
                        && g.rule_below.is_none()
                        && below > 0.0
                        && below <= 1.2 * g.last_size + 6.0
                        && *x0 <= g.x0 + 2.0 * g.size
                        && *x1 >= g.last_x1.max(g.x1) - 1.0
                    {
                        g.rule_below = Some((*y, *width, *color));
                        continue;
                    }
                }
            }
        }
        out.push(item);
    }
    out
}

/// The text of a table row's cells, for telling a header that repeats.
fn row_text(row: &[CellItem]) -> String {
    let mut out = String::new();
    for c in row {
        for e in &c.elems {
            let runs = match e {
                Elem::Para(r, _) | Elem::Heading(_, r, _) | Elem::Item { runs: r, .. } => r,
            };
            for (t, _) in runs {
                out.push_str(t.trim());
            }
        }
        out.push('|');
    }
    out
}

/// A table that ends one page and one that starts the next, with the same
/// columns, are one table broken by the page; the header row the second
/// repeats is left out.
fn join_tables(items: Vec<Item>, pages: &[Page]) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::with_capacity(items.len());
    for item in items {
        if let (Item::Table(b), Some(Item::Table(a))) = (&item, out.last()) {
            let same_cols = a.xs.len() == b.xs.len()
                && a.xs.iter().zip(&b.xs).all(|(x, y)| (x - y).abs() <= 3.0);
            let low = pages
                .get(a.last_page)
                .is_some_and(|p| a.bottom > 0.6 * p.height);
            let high = pages.get(b.page).is_some_and(|p| b.top < 0.4 * p.height);
            if same_cols && b.page == a.last_page + 1 && low && high {
                if let (Item::Table(mut b), Some(Item::Table(a))) = (item, out.last_mut()) {
                    let mut skip = 0;
                    if let (Some(ra), Some(rb)) = (a.rows.first(), b.rows.first()) {
                        if (a.head_rows > 0 || b.head_rows > 0) && row_text(ra) == row_text(rb) {
                            skip = 1;
                            a.head_rows = a.head_rows.max(1);
                        }
                    }
                    a.rows.extend(b.rows.drain(..).skip(skip));
                    a.row_tops.extend(b.row_tops.drain(..).skip(skip));
                    a.heights.extend(b.heights.drain(..).skip(skip));
                    a.last_page = b.page;
                    a.bottom = b.bottom;
                }
                continue;
            }
        }
        out.push(item);
    }
    out
}

/// A grid's table, its cells' text read into paragraphs.
fn grid_table(
    grid: region::Grid,
    cells: Vec<Vec<Line>>,
    page: usize,
    body: &Body,
) -> Option<TableItem> {
    let nr = grid.ys.len().checked_sub(1)?;
    if cells.iter().all(Vec::is_empty) {
        // A box with nothing in it is a drawing, not a table.
        return None;
    }
    // The space between a cell's left and its text, as most cells have it.
    let mut pads: Vec<f32> = grid
        .cells
        .iter()
        .zip(&cells)
        .filter_map(|(c, lines)| {
            lines
                .iter()
                .map(|l| l.x0)
                .min_by(f32::total_cmp)
                .map(|x| x - grid.xs[c.col])
        })
        .filter(|p| *p >= 0.0)
        .collect();
    pads.sort_by(f32::total_cmp);
    let pad = pads.first().copied().unwrap_or(5.4).clamp(0.0, 12.0);
    let mut rows: Vec<Vec<CellItem>> = (0..nr).map(|_| Vec::new()).collect();
    let mut first_bold = 0usize;
    let mut first_count = 0usize;
    for (c, lines) in grid.cells.iter().zip(cells) {
        if c.row == 0 {
            first_count += 1;
            if !lines.is_empty() && lines.iter().all(|l| l.bold_all) {
                first_bold += 1;
            }
        }
        let left = grid.xs[c.col] + pad;
        let right = grid.xs[(c.col + c.cols).min(grid.xs.len() - 1)] - pad;
        rows[c.row].push(CellItem {
            col: c.col,
            cols: c.cols,
            rows: c.rows,
            elems: cell_elems(lines, page, body, left, right),
            pitch: None,
            top: c.top,
            bottom: c.bottom,
            left: c.left,
            right: c.right,
            shade: c.shade,
            flush_right: false,
        });
    }
    for row in &mut rows {
        row.sort_by_key(|c| c.col);
    }
    let head = usize::from(first_count > 0 && first_bold == first_count && nr > 1);
    Some(TableItem {
        page,
        last_page: page,
        top: grid.ys[0],
        bottom: grid.ys[nr],
        row_tops: grid.ys[..nr].to_vec(),
        heights: grid.ys.windows(2).map(|w| w[1] - w[0]).collect(),
        xs: grid.xs,
        rows,
        head_rows: head,
        pad,
    })
}

/// A table of text's item: a row a line or more, its lines as cell borders.
fn text_table(t: region::TextTable, page: usize, _body: &Body) -> TableItem {
    let n = t.rows.len();
    let ncols = t.xs.len().saturating_sub(1);
    let mut rows = Vec::with_capacity(n);
    // How far above its baseline a row starts: from the line above the first
    // row when there is one, else a line's height.
    let first = &t.rows[0];
    let above = t.rule_ys[0]
        .map(|y| first.y - y)
        .filter(|a| *a > 0.5 * first.size && *a < 3.0 * first.size)
        .unwrap_or(1.05 * first.size);
    let tops: Vec<f32> = t
        .rows
        .iter()
        .enumerate()
        .map(|(r, row)| t.rule_ys[r].filter(|y| *y < row.y).unwrap_or(row.y - above))
        .collect();
    let mut heights: Vec<f32> = (0..n)
        .map(|r| match tops.get(r + 1) {
            Some(next) => next - tops[r],
            None => {
                let row = &t.rows[r];
                let lines = row.cells.iter().map(|c| c.3).max().unwrap_or(1).max(1) as f32;
                let natural = above + 0.3 * row.size + (lines - 1.0) * 1.2 * row.size;
                t.rule_ys[n]
                    .filter(|y| *y > row.y)
                    .map_or(natural, |y| y - tops[r])
            }
        })
        .collect();
    for h in &mut heights {
        *h = h.max(1.0);
    }
    for (r, row) in t.rows.iter().enumerate() {
        let mut cells = Vec::with_capacity(ncols);
        for (c, (runs, x0, x1, nl)) in row.cells.iter().enumerate() {
            let elems = if runs.is_empty() {
                Vec::new()
            } else {
                vec![cell_para(
                    runs.clone(),
                    page,
                    row.y,
                    row.size,
                    *x0,
                    *x1,
                    *nl,
                )]
            };
            cells.push(CellItem {
                col: c,
                cols: 1,
                rows: 1,
                elems,
                pitch: None,
                top: if r == 0 { t.rules[0] } else { None },
                bottom: t.rules[r + 1],
                left: None,
                right: None,
                shade: None,
                flush_right: false,
            });
        }
        rows.push(cells);
    }
    let inner = (1..n).filter(|&r| t.rules[r].is_some()).count();
    let bold_head = t.rows.first().is_some_and(|r| {
        r.cells.iter().all(|c| {
            c.0.iter()
                .all(|(_, l): &(String, Look)| l.style.contains(Style::BOLD))
        })
    }) && t.rows.get(1).is_some_and(|r| {
        !r.cells
            .iter()
            .all(|c| c.0.iter().all(|(_, l)| l.style.contains(Style::BOLD)))
    });
    let head = usize::from(n > 1 && ((t.rules[1].is_some() && inner < n - 1) || bold_head));
    let top = tops.first().copied().unwrap_or(0.0);
    let bottom = top + heights.iter().sum::<f32>();
    TableItem {
        page,
        last_page: page,
        top,
        bottom,
        xs: t.xs,
        row_tops: tops,
        heights,
        rows,
        head_rows: head,
        pad: t.pad,
    }
}

/// Whether `text` is only a page number: `7`, `Page 7`, `7 of 9`, `- 7 -`, `vii`.
fn is_page_number(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    let t = t
        .trim_matches(|c: char| c == '-' || c == '\u{2013}' || c == '\u{2014}' || c == ' ')
        .to_owned();
    let t = t
        .strip_prefix("page ")
        .or_else(|| t.strip_prefix("p. "))
        .or_else(|| t.strip_prefix("p."))
        .unwrap_or(&t)
        .trim();
    let number = |s: &str, most: usize| {
        !s.is_empty() && s.len() <= most && s.chars().all(|c| c.is_ascii_digit())
    };
    // Three digits: a four-digit number alone is as likely a year.
    if number(t, 3) {
        return true;
    }
    for sep in [" of ", "/", " / "] {
        if let Some((a, b)) = t.split_once(sep) {
            if number(a.trim(), 4) && number(b.trim(), 4) {
                return true;
            }
        }
    }
    is_roman(t)
}

/// Whether `t` is a roman numeral from i to lx in lowercase.
fn is_roman(t: &str) -> bool {
    const DIGITS: [(u32, &str); 7] = [
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    (1..=60u32).any(|mut n| {
        let mut roman = String::new();
        for (value, glyph) in DIGITS {
            while n >= value {
                roman.push_str(glyph);
                n -= value;
            }
        }
        roman == t
    })
}

/// A line's text with each number made `#`, so the same header on every page
/// (with a page number in it, of one digit or of three) is one key.
fn running_key(line: &Line) -> String {
    let mut out = String::new();
    for c in line.text().chars() {
        if c.is_ascii_digit() {
            if !out.ends_with('#') {
                out.push('#');
            }
        } else {
            out.push(c);
        }
    }
    out.to_lowercase().trim().to_owned()
}

/// The numbers of a line's text, in order: each run of digits, as a number
/// when it has six digits or fewer. At most `MAX_RUNNING_NUMBERS`.
fn numbers_of(text: &str) -> Vec<Option<i64>> {
    text.split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .take(MAX_RUNNING_NUMBERS)
        .map(|s| (s.len() <= 6).then(|| s.parse().ok()).flatten())
        .collect()
}

/// The most numbers of a header or footer line looked at for a page number.
const MAX_RUNNING_NUMBERS: usize = 16;
/// The most kinds of header and footer lines looked at.
const MAX_RUNNING_GROUPS: usize = 64;

/// Takes running headers and footers and page numbers out of `by_page`: lines
/// in the top or bottom 8 % of a page whose text repeats on enough pages, and
/// lines there that are only a page number. Gives the lines taken, by page.
fn drop_running(pages: &[Page], by_page: &mut [Vec<Line>]) -> Vec<Vec<Line>> {
    let band =
        |page: &Page, line: &Line| line.y < 0.08 * page.height || line.y > 0.92 * page.height;
    let mut seen: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, lines) in by_page.iter().enumerate() {
        let mut keys: Vec<String> = lines
            .iter()
            .filter(|l| band(&pages[i], l))
            .map(running_key)
            .collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            seen.entry(key).or_default().push(i);
        }
    }
    // A running header may be one text on the odd pages and another on the
    // even ones, or change with each chapter, so three pages are enough.
    let need = match pages.len() {
        0 | 1 => usize::MAX,
        2 => 2,
        _ => 3,
    };
    let mut taken: Vec<Vec<Line>> = Vec::with_capacity(by_page.len());
    for (i, lines) in by_page.iter_mut().enumerate() {
        let (keep, drop): (Vec<Line>, Vec<Line>) =
            std::mem::take(lines).into_iter().partition(|l| {
                if !band(&pages[i], l) {
                    return true;
                }
                if is_page_number(&l.text()) {
                    return false;
                }
                seen.get(&running_key(l)).is_none_or(|p| p.len() < need)
            });
        *lines = keep;
        taken.push(drop);
    }
    taken
}

/// Lines of the same key at the top (`true`) or bottom of the pages, with
/// the page each is on.
type RunningGroup<'a> = (bool, String, Vec<(usize, &'a Line)>);

/// The header and footer that the lines taken from the top and bottom of the
/// pages make, for a text set between `left` and `right`: the lines that are
/// on three pages or more (both, in a document of two), with a number that
/// counts the pages made the page number.
fn running_of(
    pages: &[Page],
    taken: &[Vec<Line>],
    left: f32,
    right: f32,
    ctx: &build::Ctx<'_>,
) -> Option<Running> {
    let need = match pages.len() {
        0 | 1 => return None,
        2 => 2,
        _ => 3,
    };
    // The lines by where they are and what they say.
    let mut groups: Vec<RunningGroup> = Vec::new();
    let mut index: HashMap<(bool, String), usize> = HashMap::new();
    for (i, lines) in taken.iter().enumerate() {
        let Some(page) = pages.get(i) else { break };
        for l in lines {
            let key = (l.y < 0.5 * page.height, running_key(l));
            let g = *index.entry(key.clone()).or_insert_with(|| {
                groups.push((key.0, key.1, Vec::new()));
                groups.len() - 1
            });
            groups[g].2.push((i, l));
        }
    }
    // A line that changes with each chapter is no one header: a line is the
    // header or footer only when it is on two pages in five or more.
    let most = need.max((2 * pages.len()).div_ceil(5));
    groups.retain(|(_, _, at)| {
        let mut on: Vec<usize> = at.iter().map(|(i, _)| *i).collect();
        on.dedup();
        on.len() >= most
    });
    // Each kind is on its own pages; only the kinds on the most pages count.
    groups.sort_by_key(|g| std::cmp::Reverse(g.2.len()));
    groups.truncate(MAX_RUNNING_GROUPS);
    let on_pages: Vec<std::collections::HashSet<usize>> = groups
        .iter()
        .map(|(_, _, at)| at.iter().map(|(p, _)| *p).collect())
        .collect();
    // Of lines in the same place that are never on the same page, as a
    // chapter's title on odd pages and the book's on even ones, the one on
    // the most pages.
    let mut kept: Vec<usize> = Vec::new();
    for g in 0..groups.len() {
        let (top, _, at) = &groups[g];
        let (y, size) = (at[0].1.y, at[0].1.size);
        let rival = kept.iter().any(|&k| {
            let (ktop, _, kat) = &groups[k];
            ktop == top
                && (kat[0].1.y - y).abs() <= 0.5 * size
                && on_pages[k].is_disjoint(&on_pages[g])
        });
        if !rival {
            kept.push(g);
        }
    }
    if kept.is_empty() {
        return None;
    }
    let first_page_plain = !kept
        .iter()
        .any(|&g| groups[g].2.iter().any(|(p, _)| *p == 0));
    let width = (right - left).max(1.0);
    let mid = (left + right) / 2.0;
    let mut header: Vec<(f32, RunningLine)> = Vec::new();
    let mut footer: Vec<(f32, RunningLine)> = Vec::new();
    let (mut top_y, mut bottom_y) = (f32::MAX, f32::MIN);
    let mut first_number: Option<u32> = None;
    for &g in &kept {
        let (top, _, at) = &groups[g];
        let (p, line) = at[0];
        let height = pages.get(p).map_or(792.0, |pg| pg.height);
        // Which of the line's numbers count the pages: the same distance from
        // the page's own number on every page it is on. Each line's numbers
        // are read once.
        let all: Vec<(usize, Vec<Option<i64>>)> = at
            .iter()
            .map(|(page, l)| (*page, numbers_of(&l.text())))
            .collect();
        let first = numbers_of(&line.text());
        let offsets: Vec<Option<i64>> = (0..first.len())
            .map(|k| {
                let mut offset = None;
                all.iter()
                    .all(|(page, nums)| {
                        let Some(Some(v)) = nums.get(k) else {
                            return false;
                        };
                        let d = v - *page as i64;
                        *offset.get_or_insert(d) == d
                    })
                    .then_some(offset)
                    .flatten()
            })
            .collect();
        // Numbers that start again after the first pages, as a book's do
        // after its front matter, can't be one count: the line is left out.
        if offsets.iter().flatten().any(|d| *d < 0 || *d > 1_000) {
            continue;
        }
        if let Some(d) = offsets.iter().flatten().next() {
            first_number.get_or_insert(*d as u32);
        }
        let counts: Vec<bool> = offsets.iter().map(Option::is_some).collect();
        if *top {
            top_y = top_y.min(line.y - 0.8 * line.size);
        } else {
            bottom_y = bottom_y.max(line.y + 0.25 * line.size - height);
        }
        // The line's pieces, each set at the left, the middle or the right.
        let text = line.text();
        let parts: Vec<&str> = text.split('\t').collect();
        let places: Vec<(f32, f32, usize)> = if parts.len() == line.pieces.len() {
            line.pieces.clone()
        } else {
            vec![(line.x0, line.x1, line.chars)]
        };
        let parts: Vec<String> = if parts.len() == places.len() {
            parts.iter().map(|s| (*s).to_owned()).collect()
        } else {
            vec![text.replace('\t', " ")]
        };
        let mut out = RunningLine {
            look: line.runs.first().map(|(_, l)| ctx.run_look(l)),
            style: line.runs.first().map_or(Style::empty(), |(_, l)| {
                let mut s = Style::empty();
                for k in [Style::BOLD, Style::ITALIC] {
                    if l.style.contains(k) {
                        s.insert(k);
                    }
                }
                s
            }),
            ..RunningLine::default()
        };
        let mut number = 0usize;
        for (part, (x0, x1, chars)) in parts.iter().zip(places) {
            // The ink of a piece starts no further left than its characters
            // reach back from its right.
            let x0 = x0.max(x1 - chars as f32 * 0.65 * line.size);
            let centre = (x0 + x1) / 2.0;
            let slot = if x0 - left <= 0.1 * width {
                Align::Left
            } else if (centre - mid).abs() <= 0.1 * width {
                Align::Center
            } else if right - x1 <= 0.1 * width {
                Align::Right
            } else if centre < mid {
                Align::Left
            } else {
                Align::Right
            };
            let bits = match slot {
                Align::Center => &mut out.center,
                Align::Right => &mut out.right,
                _ => &mut out.left,
            };
            if !bits.is_empty() {
                bits.push(RunningBit::Text(" ".to_owned()));
            }
            let part = part.trim();
            let mut text = String::new();
            let mut digits = String::new();
            let flush = |text: &mut String, bits: &mut Vec<RunningBit>| {
                if !text.is_empty() {
                    bits.push(RunningBit::Text(std::mem::take(text)));
                }
            };
            for ch in part.chars().chain(std::iter::once('\0')) {
                if ch.is_ascii_digit() {
                    digits.push(ch);
                    continue;
                }
                if !digits.is_empty() {
                    if number < MAX_RUNNING_NUMBERS && counts.get(number).copied().unwrap_or(false)
                    {
                        flush(&mut text, bits);
                        bits.push(RunningBit::PageNumber);
                    } else {
                        text.push_str(&digits);
                    }
                    digits.clear();
                    number += 1;
                }
                if ch != '\0' {
                    text.push(ch);
                }
            }
            flush(&mut text, bits);
        }
        let y = line.y;
        if *top {
            header.push((y, out));
        } else {
            footer.push((y, out));
        }
    }
    header.sort_by(|a, b| a.0.total_cmp(&b.0));
    footer.sort_by(|a, b| a.0.total_cmp(&b.0));
    if header.is_empty() && footer.is_empty() {
        return None;
    }
    Some(Running {
        header: header.into_iter().map(|(_, l)| l).collect(),
        footer: footer.into_iter().map(|(_, l)| l).collect(),
        header_pt: if top_y == f32::MAX {
            36.0
        } else {
            top_y.max(0.0)
        },
        footer_pt: if bottom_y == f32::MIN {
            36.0
        } else {
            (-bottom_y).max(0.0)
        },
        first_page_plain,
        first_number: first_number.unwrap_or(1),
    })
}

/// The characters of a PDF with where they are, for looking at what the
/// reader sees.
#[doc(hidden)]
pub fn dump(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let Ok(doc) = lopdf::Document::load_mem(bytes) else {
        return String::new();
    };
    let mut c = Collector::new(&doc, &|| false);
    let _ = pdf_extract::output_doc(&doc, &mut c);
    let mut out = String::new();
    for (n, p) in c.pages.iter().enumerate() {
        let _ = writeln!(
            out,
            "== page {n} {}x{} turned {} rules {} fills {} pictures {}",
            p.width,
            p.height,
            p.turned,
            p.rules.len(),
            p.fills.len(),
            p.pictures.len()
        );
        for r in &p.rules {
            let _ = writeln!(
                out,
                "  rule {:.1},{:.1}..{:.1},{:.1} #{:06x}",
                r.x0, r.y0, r.x1, r.y1, r.color
            );
        }
        for pic in &p.pictures {
            let _ = writeln!(
                out,
                "  picture {} {:.1},{:.1}..{:.1},{:.1}",
                pic.picture, pic.x0, pic.y0, pic.x1, pic.y1
            );
        }
        for f in &p.fills {
            let _ = writeln!(
                out,
                "  fill {:.1},{:.1}..{:.1},{:.1} #{:06x}",
                f.x0, f.y0, f.x1, f.y1, f.color
            );
        }
        let all: Vec<usize> = (0..p.glyphs.len()).collect();
        for l in layout::lines_of(p, n, &all) {
            let _ = writeln!(
                out,
                "[y={:.1} x={:.1}..{:.1} s={:.1} row={} prose={} bold={} pieces={:?}] {:?}",
                l.y,
                l.x0,
                l.x1,
                l.size,
                l.row,
                l.prose_row,
                l.bold_all,
                l.pieces,
                l.runs
                    .iter()
                    .map(|(t, l)| (
                        t.as_str(),
                        c.fonts
                            .get(usize::from(l.font))
                            .and_then(|f| f.family.as_deref()),
                        l.size,
                        format!("{:06x}", l.color)
                    ))
                    .collect::<Vec<_>>()
            );
        }
    }
    out
}

/// A document of pages drawn as pictures, one page each and filling it: a
/// scanned PDF, whose pages have no text to read. Each page is its picture's
/// bytes and type and its width and height in points.
pub fn pages_as_pictures(pages: Vec<(&'static str, Vec<u8>, f32, f32)>) -> Result<Document> {
    let mut media = Media::default();
    let mut blocks = Vec::with_capacity(pages.len());
    let size = pages.first().map_or((612.0, 792.0), |p| (p.2, p.3));
    for (n, (mime, bytes, w, h)) in pages.into_iter().enumerate() {
        let id = media.add(mime, bytes, &format!("page{}", n + 1));
        let look = crate::model::BlockLook {
            space_before_pt: Some(0.0),
            space_after_pt: Some(0.0),
            line_times: Some(1.0),
            page_break_before: n > 0,
            ..crate::model::BlockLook::default()
        };
        blocks.push(crate::model::Block::Styled {
            look: Box::new(look),
            block: Box::new(crate::model::Block::Paragraph {
                content: vec![crate::model::Inline::Image {
                    media: id,
                    alt: String::new(),
                    width_pt: Some(w),
                    height_pt: Some(h),
                }],
                align: crate::model::Align::Left,
            }),
        });
    }
    let doc = Document {
        blocks,
        media,
        page: Some(crate::model::PageSetup {
            width_pt: size.0,
            height_pt: size.1,
            margins_pt: [0.0; 4],
        }),
        ..Document::default()
    };
    super::check_limits_full(
        &doc,
        MAX_BLOCKS,
        MAX_TABLE_CELLS,
        MAX_MEDIA_BYTES,
        MAX_IMAGE_REFERENCE_BYTES,
        &|| false,
    )?;
    Ok(doc)
}
