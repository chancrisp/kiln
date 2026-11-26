//! What the run of the text can't follow, set where it is on the page: a page
//! of three columns or more, as a key of terms in small print is, set as a
//! box of text for each column, and a stamp drawn across a page.

use super::build::{FloatItem, FramePara};
use super::collect::Page;
use super::layout::{self, Line, Runs};
use crate::model::{Align, BlockLook, TabLeader, TabStop};

/// The fewest columns that a page set in boxes has: two the run of the text
/// follows.
const MIN_COLUMNS: usize = 3;
/// The most: more is a table.
const MAX_COLUMNS: usize = 8;
/// The fewest characters a page set in boxes has.
const MIN_CHARS: usize = 600;
/// The fewest lines of running text each of its columns has.
const MIN_PROSE_LINES: usize = 8;
/// The fewest characters that make a line of running text.
const PROSE_CHARS: usize = 16;
/// The most paragraphs set in one column's box.
const MAX_PARAS: usize = 2_000;
/// How far below its line a character's lowest part goes, as a share of its
/// size.
const DESCENT: f32 = 0.22;

/// The left and right of each column of a page set in three columns or more
/// of running text, side by side with nothing across them, or `None`.
pub(super) fn columns(page: &Page) -> Option<Vec<(f32, f32)>> {
    let mut spans: Vec<(f32, f32, f32)> = page
        .glyphs
        .iter()
        .filter(|g| !g.turned && !g.hidden && !page.text_of(g).trim().is_empty())
        .map(|g| (g.x, g.x + g.advance.max(0.0), g.size))
        .filter(|s| s.0.is_finite() && s.1.is_finite())
        .collect();
    if spans.len() < MIN_CHARS {
        return None;
    }
    let mut sizes: Vec<f32> = spans.iter().map(|s| s.2).collect();
    sizes.sort_by(f32::total_cmp);
    let size = sizes[sizes.len() / 2].max(1.0);
    // A gap down the page as wide as a few spaces, that no character
    // crosses, parts two columns.
    let gutter = (0.8 * size).max(6.0);
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cols: Vec<(f32, f32, usize)> = Vec::new();
    for (x0, x1, _) in spans {
        match cols.last_mut() {
            Some(c) if x0 < c.1 + gutter => {
                c.1 = c.1.max(x1);
                c.2 += 1;
            }
            _ => {
                if cols.len() > MAX_COLUMNS {
                    return None;
                }
                cols.push((x0, x1, 1));
            }
        }
    }
    if !(MIN_COLUMNS..=MAX_COLUMNS).contains(&cols.len()) {
        return None;
    }
    // Each column is running text: lines long enough, and enough of them.
    for &(c0, c1, _) in &cols {
        let idx = in_column(page, c0, c1);
        let lines = layout::lines_of(page, 0, &idx);
        let prose = lines.iter().filter(|l| l.chars >= PROSE_CHARS).count();
        if prose < MIN_PROSE_LINES {
            return None;
        }
    }
    Some(cols.into_iter().map(|(a, b, _)| (a, b)).collect())
}

/// The characters of a page in the column from `c0` to `c1`.
fn in_column(page: &Page, c0: f32, c1: f32) -> Vec<usize> {
    page.glyphs
        .iter()
        .enumerate()
        .filter(|(_, g)| {
            let cx = g.x + g.advance / 2.0;
            !g.turned && !g.hidden && cx >= c0 - 0.5 && cx <= c1 + 0.5
        })
        .map(|(i, _)| i)
        .collect()
}

/// A box for each column of a page set in them, holding its lines where
/// they are: a paragraph's lines kept as they break, each line at its
/// baseline.
pub(super) fn frames(page: &Page, index: usize, cols: &[(f32, f32)]) -> Vec<FloatItem> {
    let mut out = Vec::new();
    for &(c0, c1) in cols {
        let idx = in_column(page, c0, c1);
        let mut lines = layout::lines_of(page, index, &idx);
        super::columns::sort_rows(&mut lines);
        let lines = super::same_baseline(lines);
        if let Some(f) = frame(&lines, c0, c1) {
            out.push(f);
        }
    }
    out
}

/// The paragraphs of a column's lines, in a box from `c0` to `c1`.
fn frame(lines: &[Line], c0: f32, c1: f32) -> Option<FloatItem> {
    let first = lines.first()?;
    let right = lines.iter().map(|l| l.x1).fold(c0, f32::max);
    let width = (c1 - c0).max(1.0);
    // The usual distance between lines that follow on, for each size.
    let usual = |size: f32| -> f32 {
        let mut steps: Vec<f32> = lines
            .windows(2)
            .filter(|w| (w[0].size - size).abs() <= 0.3 && (w[1].size - size).abs() <= 0.3)
            .map(|w| w[1].y - w[0].y)
            .filter(|d| *d >= 0.8 * size && *d <= 1.5 * size)
            .collect();
        steps.sort_by(f32::total_cmp);
        steps.get(steps.len() / 2).copied().unwrap_or(1.15 * size)
    };
    // Lines that follow on in one paragraph: not rows of a table, one size,
    // close, the one before running to the column's right (or the first
    // line of the paragraph), each after the second lined up with it.
    let mut groups: Vec<Vec<&Line>> = Vec::new();
    for line in lines {
        let joins = groups.last().is_some_and(|g| {
            let prev = g[g.len() - 1];
            let step = line.y - prev.y;
            !prev.row
                && !line.row
                && (prev.size - line.size).abs() <= 0.3
                && step >= 0.8 * line.size
                && step <= 1.45 * line.size
                && prev.x1 >= right - 0.12 * width
                && (g.len() < 2 || (line.x0 - g[1].x0).abs() <= 1.5)
        });
        // Past the most paragraphs, the rest go on in the last.
        if joins || groups.len() >= MAX_PARAS {
            if let Some(g) = groups.last_mut() {
                g.push(line);
            }
        } else {
            groups.push(vec![line]);
        }
    }
    let mut paras = Vec::with_capacity(groups.len());
    // The last baseline set and the descent below it.
    let mut last: Option<(f32, f32)> = None;
    let line_pt = |g: &[&Line]| -> f32 {
        let mut steps: Vec<f32> = g.windows(2).map(|w| w[1].y - w[0].y).collect();
        steps.sort_by(f32::total_cmp);
        steps
            .get(steps.len() / 2)
            .copied()
            .unwrap_or_else(|| usual(g[0].size))
            .max(1.0)
    };
    let top = first.y - (line_pt(&[first]) - DESCENT * first.size);
    for g in &groups {
        let (head, tail) = (g[0], g[g.len() - 1]);
        let pitch = line_pt(g);
        let descent = DESCENT * head.size;
        let before = match last {
            Some((y, d)) => head.y - pitch + descent - y - d,
            None => 0.0,
        };
        last = Some((tail.y, DESCENT * tail.size));
        let centred = g
            .iter()
            .all(|l| ((l.x0 + l.x1) / 2.0 - (c0 + right) / 2.0).abs() <= 2.0 && l.x0 > c0 + 8.0);
        let justified = g.len() >= 2 && g[..g.len() - 1].iter().all(|l| l.x1 >= right - 1.5);
        let flush_right = !justified
            && g.iter()
                .all(|l| l.x1 >= right - 1.5 && l.x0 > c0 + 0.3 * width);
        let align = if justified {
            Align::Justify
        } else if centred {
            Align::Center
        } else if flush_right {
            Align::Right
        } else {
            Align::Left
        };
        let mut look = BlockLook {
            space_before_pt: Some(before.max(0.0)),
            space_after_pt: Some(0.0),
            line_pt: Some(pitch),
            ..BlockLook::default()
        };
        if align == Align::Left || align == Align::Justify {
            let rest = g.get(1).map_or(head.x0, |l| l.x0);
            look.indent_left_pt = Some((rest - c0).max(0.0));
            look.first_line_pt = Some(head.x0 - rest);
        }
        // A row's pieces start at tab stops.
        if g.len() == 1 && head.pieces.len() > 1 {
            look.tabs = head.pieces[1..]
                .iter()
                .map(|p| TabStop {
                    pos_pt: (p.0 - c0).max(0.0),
                    align: Align::Left,
                    leader: TabLeader::None,
                })
                .collect();
        }
        paras.push(FramePara {
            lines: g.iter().map(|l| l.runs.clone()).collect::<Vec<Runs>>(),
            look,
            align,
        });
    }
    let bottom = last.map_or(first.y, |(y, d)| y + d);
    Some(FloatItem::Text {
        x0: c0,
        y0: top,
        width: width + (0.01 * width).max(2.0),
        height: (bottom - top).max(1.0),
        turn: 0.0,
        paras,
    })
}

/// A line of characters drawn turned across the page, as a stamp: a box
/// turned as they are, holding their text, or `None` for characters that
/// are not one straight line slanted across the page.
pub(super) fn stamp(page: &Page, index: usize, turned: &[usize]) -> Option<FloatItem> {
    if turned.len() < 3 {
        return None;
    }
    let glyphs: Vec<_> = turned.iter().filter_map(|&i| page.glyphs.get(i)).collect();
    let (a, b) = (glyphs.first()?, glyphs.last()?);
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length = dx.hypot(dy);
    if !(length.is_finite() && length > 1.0) {
        return None;
    }
    let angle = dy.atan2(dx).to_degrees();
    let slant = angle.rem_euclid(90.0);
    if !(10.0..=80.0).contains(&slant) {
        return None;
    }
    let (ux, uy) = (dx / length, dy / length);
    // The size: how far each character goes on to the next, against how
    // wide it is for its size.
    let mut ratios: Vec<f32> = glyphs
        .windows(2)
        .filter(|w| w[0].size > 0.0 && w[0].advance > 0.05 * w[0].size)
        .map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y) / (w[0].advance / w[0].size))
        .filter(|r| r.is_finite())
        .collect();
    ratios.sort_by(f32::total_cmp);
    let size = ratios.get(ratios.len() / 4).copied()?.clamp(2.0, 400.0);
    // One straight line.
    if glyphs
        .iter()
        .any(|g| ((g.x - a.x) * uy - (g.y - a.y) * ux).abs() > 0.4 * size)
    {
        return None;
    }
    let line = super::join_turned(layout::lines_of(page, index, turned))?;
    let tenths = (size * 10.0).round().clamp(1.0, f32::from(u16::MAX)) as u16;
    // The text, a space where one is drawn or where the gap is as wide.
    let mut words = String::new();
    let mut space = false;
    let mut prev: Option<&super::collect::Glyph> = None;
    for g in &glyphs {
        let t = page.text_of(g);
        if t.trim().is_empty() {
            space = true;
            continue;
        }
        if let Some(p) = prev {
            let gap = (g.x - p.x).hypot(g.y - p.y) - p.advance / p.size.max(0.1) * size;
            if space || gap > 0.2 * size {
                words.push(' ');
            }
        }
        words.push_str(t);
        prev = Some(g);
        space = false;
    }
    let mut look = line.runs.first()?.1;
    look.size = tenths;
    let runs: Runs = vec![(words, look)];
    let last_w = b.advance / b.size.max(0.1) * size;
    let text_len = length + last_w;
    let (w, h, pitch) = (text_len, 1.3 * size, 1.2 * size);
    // The box's middle: halfway along the text, above its baseline.
    let up = pitch - DESCENT * size - h / 2.0;
    let (cx, cy) = (
        a.x + ux * text_len / 2.0 + uy * up,
        a.y + uy * text_len / 2.0 - ux * up,
    );
    Some(FloatItem::Text {
        x0: cx - w / 2.0,
        y0: cy - h / 2.0,
        width: w,
        height: h,
        turn: angle,
        paras: vec![FramePara {
            lines: vec![runs],
            look: BlockLook {
                space_before_pt: Some(0.0),
                space_after_pt: Some(0.0),
                line_pt: Some(pitch),
                ..BlockLook::default()
            },
            align: Align::Center,
        }],
    })
}
