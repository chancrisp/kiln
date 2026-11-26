//! Pages set in two columns: where the gap between them is, and the lines
//! of each column in reading order, whether the file draws the columns one
//! after the other or a row of both at a time.

use super::layout::{push_text, Line, Runs};

/// Fewest pieces of text each column must have.
const MIN_PIECES: usize = 4;
/// Fewest lines each column drawn one after the other must have to be taken
/// for columns whatever its lines are.
const MIN_TALL: usize = 10;
/// A piece shorter than this many characters does not count for a column.
const MIN_CHARS: usize = 8;
/// A gap between lines of a column this many times their usual distance
/// parts the column from lines above or below it that are not part of it.
const APART: f32 = 3.5;
/// Most rows a few lines above or below a column, apart from it, may have to
/// be read as across the page rather than as the column's.
const MAX_APART_ROWS: usize = 4;

/// Sorts lines top to bottom, and the lines of each row, on one baseline,
/// left to right.
pub(super) fn sort_rows(lines: &mut [Line]) {
    lines.sort_by(|a, b| a.y.total_cmp(&b.y));
    let mut start = 0;
    while start < lines.len() {
        let y = lines[start].y;
        let tol = 0.3 * lines[start].size.max(1.0);
        let mut end = start + 1;
        while end < lines.len() && lines[end].y - y <= tol {
            end += 1;
        }
        lines[start..end].sort_by(|a, b| a.x0.total_cmp(&b.x0));
        start = end;
    }
}

/// Which lines of a column are its first few rows, each drawn after every
/// line below them: `at` is where in the file each line is drawn.
fn drawn_late(lines: &[Line], at: &[usize]) -> Vec<bool> {
    let mut late = vec![false; lines.len()];
    let mut order: Vec<usize> = (0..lines.len()).collect();
    order.sort_by(|&a, &b| lines[a].y.total_cmp(&lines[b].y));
    // The rows, top to bottom: lines on one baseline are one.
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut row_y = f32::MIN;
    for &k in &order {
        let l = &lines[k];
        if rows.is_empty() || l.y - row_y > 0.3 * l.size.max(1.0) {
            rows.push(Vec::new());
            row_y = l.y;
        }
        if let Some(r) = rows.last_mut() {
            r.push(k);
        }
    }
    // The last drawn of each row and the rows below it.
    let mut below = vec![0usize; rows.len() + 1];
    for r in (0..rows.len()).rev() {
        let most = rows[r].iter().map(|&k| at[k]).max().unwrap_or(0);
        below[r] = below[r + 1].max(most);
    }
    // The most top rows, all drawn after everything below them.
    let mut first = usize::MAX;
    let mut take = 0;
    for k in 1..=MAX_APART_ROWS.min(rows.len().saturating_sub(1)) {
        first = first.min(rows[k - 1].iter().map(|&j| at[j]).min().unwrap_or(0));
        if first > below[k] {
            take = k;
        }
    }
    for row in &rows[..take] {
        for &k in row {
            late[k] = true;
        }
    }
    late
}

/// Where the body of a column starts and ends, top-down: its lines without a
/// few rows at its top or bottom set apart from it by a wide gap that no
/// picture fills, as a page's heading or a note at its foot.
fn body(lines: &[Line], pictures: &[(f32, f32, f32, f32)]) -> Option<(f32, f32)> {
    let mut ys: Vec<(f32, f32)> = lines.iter().map(|l| (l.y, l.size)).collect();
    ys.sort_by(|a, b| a.0.total_cmp(&b.0));
    // The rows: lines on one baseline are one.
    let mut rows: Vec<(f32, f32)> = Vec::new();
    for (y, s) in ys {
        match rows.last() {
            Some(&(ry, _)) if y - ry <= 0.3 * s.max(1.0) => {}
            _ => rows.push((y, s)),
        }
    }
    if rows.is_empty() {
        return None;
    }
    let mut gaps: Vec<f32> = rows.windows(2).map(|w| w[1].0 - w[0].0).collect();
    gaps.sort_by(f32::total_cmp);
    let pitch = gaps
        .get(gaps.len() / 2)
        .copied()
        .unwrap_or(rows[0].1)
        .max(1.0);
    let (x0, x1) = (
        lines.iter().map(|l| l.x0).fold(f32::MAX, f32::min),
        lines.iter().map(|l| l.x1).fold(f32::MIN, f32::max),
    );
    // The runs of rows with no wide empty gap between them.
    let mut runs: Vec<(usize, usize)> = vec![(0, 1)];
    for k in 1..rows.len() {
        let (a, b) = (rows[k - 1].0, rows[k].0);
        // A picture in the column that reaches from the line above the gap
        // to the line below, as a figure does, fills it.
        let filled = pictures
            .iter()
            .any(|p| p.0 < x1 && p.2 > x0 && p.1 <= a + 2.0 * pitch && p.3 >= b - 2.0 * pitch);
        if b - a > APART * pitch && !filled {
            runs.push((k, k + 1));
        } else if let Some(r) = runs.last_mut() {
            r.1 = k + 1;
        }
    }
    let (mut first, mut last) = (0, runs.len() - 1);
    while first < last && runs[first].1 - runs[first].0 <= MAX_APART_ROWS {
        first += 1;
    }
    while last > first && runs[last].1 - runs[last].0 <= MAX_APART_ROWS {
        last -= 1;
    }
    Some((rows[runs[first].0].0, rows[runs[last].1 - 1].0))
}

/// Splits a line at its tabs into the runs of each piece.
pub(super) fn split_at(runs: &Runs, starts: &[usize]) -> Vec<Runs> {
    let mut out: Vec<Runs> = vec![Vec::new(); starts.len().max(1)];
    let mut at = 0usize;
    for (t, l) in runs {
        for (k, ch) in t.char_indices() {
            let byte = at + k;
            let piece = starts.iter().rposition(|&s| s <= byte).unwrap_or(0);
            let mut buf = [0u8; 4];
            push_text(&mut out[piece], ch.encode_utf8(&mut buf), *l);
        }
        at += t.len();
    }
    for runs in &mut out {
        // The tab and spaces at a piece's ends are not its text.
        while let Some((t, _)) = runs.last_mut() {
            let trimmed = t.trim_end_matches(['\t', ' ']).len();
            if trimmed == t.len() {
                break;
            }
            t.truncate(trimmed);
            if t.is_empty() {
                runs.pop();
            }
        }
        while let Some((t, _)) = runs.first_mut() {
            let trimmed = t.trim_start_matches(['\t', ' ']);
            if trimmed.len() == t.len() {
                break;
            }
            *t = trimmed.to_owned();
            if t.is_empty() {
                runs.remove(0);
            }
        }
    }
    out
}

/// The part of `line` made of the pieces `range`.
fn part(line: &Line, parts: &[Runs], range: std::ops::Range<usize>) -> Option<Line> {
    let mut runs: Runs = Vec::new();
    for k in range.clone() {
        if !runs.is_empty() {
            let look = runs.last().map(|r| r.1).unwrap_or_default();
            push_text(&mut runs, "\t", look);
        }
        for (t, l) in &parts[k] {
            push_text(&mut runs, t, *l);
        }
    }
    let pieces: Vec<(f32, f32, usize)> = line.pieces[range.clone()].to_vec();
    let x0 = pieces.first()?.0;
    let x1 = pieces.last()?.1;
    let chars = pieces.iter().map(|p| p.2).sum();
    let mut starts = Vec::new();
    let mut at = 0;
    for (i, k) in range.enumerate() {
        starts.push(at);
        at += parts[k].iter().map(|(t, _)| t.len()).sum::<usize>() + usize::from(i > 0);
    }
    Some(Line {
        x0,
        x1,
        second_x: if line.second_x >= x0 && line.second_x <= x1 {
            line.second_x
        } else {
            x0
        },
        first_word: line.first_word.min(x1 - x0),
        runs,
        chars,
        bold_all: line.bold_all,
        row: pieces.len() > 1,
        prose_row: false,
        pieces: pieces.clone(),
        starts,
        cells: pieces.iter().map(|p| (p.0, p.1, p.2, 0)).collect(),
        ..line.clone()
    })
}

/// Where the gap of a page of two columns is, from its pieces of text: the
/// right of the left column and the left of the right one.
fn gutter(lines: &[Line], width: f32) -> Option<(f32, f32)> {
    let pieces: Vec<(f32, f32)> = lines
        .iter()
        .flat_map(|l| l.pieces.iter())
        .filter(|p| p.2 >= MIN_CHARS)
        .map(|p| (p.0, p.1))
        .collect();
    // A few lines may run across: a title above the columns, a note below.
    let most_across = (pieces.len() / 10).max(2);
    let mut best: Option<(usize, usize, f32)> = None;
    // A point at a time across the middle of the page, in at most 600 steps.
    let step = (0.4 * width / 600.0).max(1.0);
    let mut x = 0.3 * width;
    while x <= 0.7 * width {
        let crossing = pieces
            .iter()
            .filter(|p| p.0 < x - 1.0 && p.1 > x + 1.0)
            .count();
        if crossing <= most_across {
            let left = pieces.iter().filter(|p| p.1 <= x).count();
            let right = pieces.iter().filter(|p| p.0 >= x).count();
            let score = left.min(right);
            if score >= MIN_PIECES
                && best.is_none_or(|(c, s, _)| crossing < c || (crossing == c && score > s))
            {
                best = Some((crossing, score, x));
            }
        }
        x += step;
    }
    let (_, _, x) = best?;
    // The edges most pieces keep to: a stray piece or two in the gap, as a
    // note beside a signature, does not move them.
    let mut lefts: Vec<f32> = pieces.iter().filter(|p| p.1 <= x).map(|p| p.1).collect();
    let mut rights: Vec<f32> = pieces.iter().filter(|p| p.0 >= x).map(|p| p.0).collect();
    lefts.sort_by(f32::total_cmp);
    rights.sort_by(f32::total_cmp);
    let left = *lefts.get(lefts.len().checked_sub(1 + lefts.len() / 20)?)?;
    let right = *rights.get(rights.len() / 20)?;
    (right - left >= 6.0).then_some((left, right))
}

/// The lines of a page that only fills the left column of a page of columns,
/// as the page before set: they are in that column.
pub(super) fn carry(lines: &mut [Line], frame: (f32, f32), gap: f32) -> bool {
    let fits = lines.len() >= 3
        && lines
            .iter()
            .all(|l| l.x0 >= frame.0 - 2.0 && l.x1 <= frame.1 + 2.0);
    if fits {
        for l in lines.iter_mut() {
            l.frame = Some(frame);
            l.col = 1;
            l.gap = gap;
        }
    }
    fits
}

/// The lines of a page in reading order when it is set in two columns, each
/// line in a column knowing its column; `None` when it is not.
pub(super) fn split(
    lines: &[Line],
    width: f32,
    pictures: &[(f32, f32, f32, f32)],
) -> Option<Vec<Line>> {
    let (gl, gr) = gutter(lines, width)?;
    let mid = (gl + gr) / 2.0;
    // Each line, or each part of a line drawn across both columns.
    let mut left: Vec<Line> = Vec::new();
    let mut right: Vec<Line> = Vec::new();
    let mut across: Vec<Line> = Vec::new();
    // Where in the file each line of a column is drawn.
    let (mut left_at, mut right_at): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
    for (at, line) in lines.iter().enumerate() {
        let cut = line.pieces.iter().position(|p| p.0 >= mid);
        match cut {
            Some(0) => {
                right.push(line.clone());
                right_at.push(at);
            }
            None if line.x1 <= mid => {
                left.push(line.clone());
                left_at.push(at);
            }
            None => across.push(line.clone()),
            Some(k) if line.pieces[k - 1].1 <= mid => {
                let parts = split_at(&line.runs, &line.starts);
                if parts.len() != line.pieces.len() {
                    return None;
                }
                left.push(part(line, &parts, 0..k)?);
                right.push(part(line, &parts, k..line.pieces.len())?);
                left_at.push(at);
                right_at.push(at);
            }
            Some(_) => across.push(line.clone()),
        }
    }
    if left.len() < MIN_PIECES || right.len() < MIN_PIECES {
        return None;
    }
    // A few rows at a column's top that the file draws after the column's
    // last line are a heading above the columns, drawn apart from them.
    for (side, at) in [(&mut left, &left_at), (&mut right, &right_at)] {
        let late = drawn_late(side, at);
        if late.iter().any(|l| *l) {
            let mut k = 0;
            let (out, keep): (Vec<Line>, Vec<Line>) =
                std::mem::take(side).into_iter().partition(|_| {
                    k += 1;
                    late[k - 1]
                });
            *side = keep;
            across.extend(out);
        }
    }
    if left.len() < MIN_PIECES || right.len() < MIN_PIECES {
        return None;
    }
    // A few rows above or below the columns, apart from them, run across the
    // page: a heading of labels and values, a note at the foot.
    let (lt, lb) = body(&left, pictures)?;
    let (rt, rb) = body(&right, pictures)?;
    let (body_top, body_bottom) = (lt.min(rt), lb.max(rb));
    let outside = |l: &Line| l.y < body_top - 0.5 * l.size || l.y > body_bottom + 0.5 * l.size;
    for side in [&mut left, &mut right] {
        let (out, keep): (Vec<Line>, Vec<Line>) =
            std::mem::take(side).into_iter().partition(outside);
        *side = keep;
        across.extend(out);
    }
    if left.len() < MIN_PIECES || right.len() < MIN_PIECES {
        return None;
    }
    // Columns of text are lines of prose; a column of short labels beside
    // their values is a table, read row by row.
    let typical = |v: &[Line]| {
        let mut n: Vec<usize> = v.iter().map(|l| l.chars).collect();
        n.sort_unstable();
        n[n.len() / 2]
    };
    // Tall columns the file draws one after the other are columns, whatever
    // their lines are.
    let mut side: Vec<bool> = Vec::new();
    for line in lines {
        let right_side = line.pieces.first().is_some_and(|p| p.0 >= mid);
        let left_side = line.x1 <= mid;
        if right_side != left_side && side.last() != Some(&right_side) {
            side.push(right_side);
        }
    }
    let drawn_apart = side.len() <= 2 && left.len() >= MIN_TALL && right.len() >= MIN_TALL;
    if !drawn_apart && (typical(&left) < 25 || typical(&right) < 25) {
        return None;
    }
    // The columns stand between the lines that run across the page: those
    // above them and below them, and none in between. Below the end of the
    // shorter column is below them.
    let top = left
        .iter()
        .chain(&right)
        .map(|l| l.y)
        .fold(f32::MAX, f32::min);
    let bottom = left
        .iter()
        .map(|l| l.y)
        .fold(f32::MIN, f32::max)
        .min(right.iter().map(|l| l.y).fold(f32::MIN, f32::max));
    if across.iter().any(|l| l.y > top && l.y < bottom) {
        return None;
    }
    let (lx, rx) = (
        left.iter().map(|l| l.x0).fold(f32::MAX, f32::min),
        right.iter().map(|l| l.x1).fold(f32::MIN, f32::max),
    );
    let gap = gr - gl;
    sort_rows(&mut left);
    sort_rows(&mut right);
    for l in &mut left {
        l.frame = Some((lx, gl));
        l.col = 1;
        l.gap = gap;
    }
    for l in &mut right {
        l.frame = Some((gr, rx));
        l.col = 2;
        l.gap = gap;
    }
    // Lines on the left above where the right column starts, apart from the
    // rest of the left column by a gap, are above both.
    let right_top = right.iter().map(|l| l.y).fold(f32::MAX, f32::min);
    let above_n = left
        .iter()
        .take_while(|l| l.y < right_top - 0.8 * l.size)
        .count();
    let apart = above_n > 0
        && left.get(above_n).is_none_or(|next| {
            let last = &left[above_n - 1];
            next.y - last.y > 1.6 * last.size.max(next.size)
        });
    let (higher, left): (Vec<Line>, Vec<Line>) = if apart {
        let mut left = left;
        let rest = left.split_off(above_n);
        (left, rest)
    } else {
        (Vec::new(), left)
    };
    for mut l in higher {
        l.frame = None;
        l.col = 0;
        l.gap = 0.0;
        across.push(l);
    }
    let top = left
        .iter()
        .chain(&right)
        .map(|l| l.y)
        .fold(f32::MAX, f32::min);
    sort_rows(&mut across);
    let (above, below): (Vec<Line>, Vec<Line>) = across.into_iter().partition(|l| l.y <= top);
    let mut out = above;
    out.extend(left);
    out.extend(right);
    out.extend(below);
    Some(out)
}
