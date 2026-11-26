//! Tables: the ones drawn as a grid of lines, and the ones whose text stands
//! in columns, with or without lines between their rows.

use super::collect::{Fill, Page, Rule};
use super::layout::{Line, Look, Runs};

/// Lines this close, in points, are on one edge.
const SAME_EDGE: f32 = 2.0;
/// Lines this close, in points, touch.
const TOUCH: f32 = 1.5;
/// Most lines looked at for grids on one page.
const MAX_GRID_RULES: usize = 3_000;
/// Most rows and columns of one grid.
const MAX_GRID_SIDE: usize = 200;

/// A line along a side of a cell: its width in points and colour.
pub(super) type Edge = Option<(f32, u32)>;

/// A cell of a grid: where it starts, how far it spans, and its sides.
#[derive(Debug, Clone)]
pub(super) struct GridCell {
    pub row: usize,
    pub col: usize,
    pub rows: usize,
    pub cols: usize,
    pub top: Edge,
    pub bottom: Edge,
    pub left: Edge,
    pub right: Edge,
    pub shade: Option<u32>,
}

/// A table drawn as a grid of lines.
#[derive(Debug, Clone)]
pub(super) struct Grid {
    /// The column edges, left to right, and the row edges, top to bottom.
    pub xs: Vec<f32>,
    pub ys: Vec<f32>,
    pub cells: Vec<GridCell>,
    /// For each row and column, the cell that covers it.
    pub at: Vec<Vec<usize>>,
}

impl Grid {
    /// The cell the point is in.
    pub fn cell_at(&self, x: f32, y: f32) -> Option<usize> {
        let c = self.xs.windows(2).position(|w| x >= w[0] && x < w[1])?;
        let r = self.ys.windows(2).position(|w| y >= w[0] && y < w[1])?;
        Some(self.at[r][c])
    }
}

/// Sorted values with those within `SAME_EDGE` of the one before made one.
fn cluster(mut v: Vec<f32>) -> Vec<f32> {
    v.sort_by(f32::total_cmp);
    let mut out: Vec<f32> = Vec::new();
    let mut group: Vec<f32> = Vec::new();
    for x in v {
        if group.last().is_some_and(|l| x - l > SAME_EDGE) {
            out.push(group.iter().sum::<f32>() / group.len() as f32);
            group.clear();
        }
        group.push(x);
    }
    if !group.is_empty() {
        out.push(group.iter().sum::<f32>() / group.len() as f32);
    }
    out
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

/// Whether a colour is white or nearly.
pub(super) fn whiteish(c: u32) -> bool {
    (c >> 16) & 0xFF >= 0xF4 && (c >> 8) & 0xFF >= 0xF4 && c & 0xFF >= 0xF4
}

/// The grids drawn on `page` from the lines not `used`, which it marks used.
pub(super) fn grids(page: &Page, used: &mut [bool]) -> Vec<Grid> {
    let rules = &page.rules;
    let h: Vec<usize> = (0..rules.len())
        .filter(|&i| !used[i] && rules[i].horizontal())
        .take(MAX_GRID_RULES)
        .collect();
    let v: Vec<usize> = (0..rules.len())
        .filter(|&i| !used[i] && !rules[i].horizontal())
        .take(MAX_GRID_RULES)
        .collect();
    if h.len() < 2 || v.len() < 2 {
        return Vec::new();
    }
    let all: Vec<usize> = h.iter().chain(&v).copied().collect();
    let mut parent: Vec<usize> = (0..all.len()).collect();
    let touch = |a: &Rule, b: &Rule| {
        a.x0 - TOUCH <= b.x1 && b.x0 - TOUCH <= a.x1 && a.y0 - TOUCH <= b.y1 && b.y0 - TOUCH <= a.y1
    };
    for (hi, &a) in h.iter().enumerate() {
        for (vi, &b) in v.iter().enumerate() {
            if touch(&rules[a], &rules[b]) {
                let (x, y) = (find(&mut parent, hi), find(&mut parent, h.len() + vi));
                parent[x] = y;
            }
        }
    }
    let mut groups: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    for (k, &rule) in all.iter().enumerate() {
        let root = find(&mut parent, k);
        groups.entry(root).or_default().push(rule);
    }
    let mut out = Vec::new();
    for members in groups.into_values() {
        let hs: Vec<&Rule> = members
            .iter()
            .map(|&i| &rules[i])
            .filter(|r| r.horizontal())
            .collect();
        let vs: Vec<&Rule> = members
            .iter()
            .map(|&i| &rules[i])
            .filter(|r| !r.horizontal())
            .collect();
        if hs.len() < 2 || vs.len() < 2 {
            continue;
        }
        let mut xv: Vec<f32> = vs.iter().map(|r| (r.x0 + r.x1) / 2.0).collect();
        let mut yv: Vec<f32> = hs.iter().map(|r| (r.y0 + r.y1) / 2.0).collect();
        // Lines that run past the outermost crossing ones make the outer edges.
        xv.push(hs.iter().map(|r| r.x0).fold(f32::MAX, f32::min));
        xv.push(hs.iter().map(|r| r.x1).fold(f32::MIN, f32::max));
        yv.push(vs.iter().map(|r| r.y0).fold(f32::MAX, f32::min));
        yv.push(vs.iter().map(|r| r.y1).fold(f32::MIN, f32::max));
        let xs = cluster(xv);
        let ys = cluster(yv);
        if xs.len() < 2 || ys.len() < 2 || xs.len() > MAX_GRID_SIDE || ys.len() > MAX_GRID_SIDE {
            continue;
        }
        let (nc, nr) = (xs.len() - 1, ys.len() - 1);
        // Whether a line runs along most of a stretch.
        let along_v = |x: f32, a: f32, b: f32| -> Option<&Rule> {
            vs.iter().copied().find(|r| {
                ((r.x0 + r.x1) / 2.0 - x).abs() <= SAME_EDGE
                    && r.y1.min(b) - r.y0.max(a) >= 0.5 * (b - a)
            })
        };
        let along_h = |y: f32, a: f32, b: f32| -> Option<&Rule> {
            hs.iter().copied().find(|r| {
                ((r.y0 + r.y1) / 2.0 - y).abs() <= SAME_EDGE
                    && r.x1.min(b) - r.x0.max(a) >= 0.5 * (b - a)
            })
        };
        let mut at = vec![vec![usize::MAX; nc]; nr];
        let mut cells = Vec::new();
        for r in 0..nr {
            for c in 0..nc {
                if at[r][c] != usize::MAX {
                    continue;
                }
                let mut cs = 1;
                while c + cs < nc
                    && at[r][c + cs] == usize::MAX
                    && along_v(xs[c + cs], ys[r], ys[r + 1]).is_none()
                {
                    cs += 1;
                }
                let mut rs = 1;
                while r + rs < nr
                    && (c..c + cs).all(|k| at[r + rs][k] == usize::MAX)
                    && along_h(ys[r + rs], xs[c], xs[c + cs]).is_none()
                {
                    rs += 1;
                }
                let id = cells.len();
                for row in at.iter_mut().skip(r).take(rs) {
                    for slot in row.iter_mut().skip(c).take(cs) {
                        *slot = id;
                    }
                }
                let edge = |rule: Option<&Rule>| rule.map(|r| (r.width(), r.color));
                let (x0, x1, y0, y1) = (xs[c], xs[c + cs], ys[r], ys[r + rs]);
                cells.push(GridCell {
                    row: r,
                    col: c,
                    rows: rs,
                    cols: cs,
                    top: edge(along_h(y0, x0, x1)),
                    bottom: edge(along_h(y1, x0, x1)),
                    left: edge(along_v(x0, y0, y1)),
                    right: edge(along_v(x1, y0, y1)),
                    shade: shade(&page.fills, x0, y0, x1, y1),
                });
            }
        }
        for &i in &members {
            used[i] = true;
        }
        out.push(Grid { xs, ys, cells, at });
    }
    out
}

/// The colour that fills most of a box, when one does.
pub(super) fn shade(fills: &[Fill], x0: f32, y0: f32, x1: f32, y1: f32) -> Option<u32> {
    let area = (x1 - x0) * (y1 - y0);
    if area <= 0.0 {
        return None;
    }
    fills
        .iter()
        .rev()
        .find(|f| {
            let w = f.x1.min(x1) - f.x0.max(x0);
            let h = f.y1.min(y1) - f.y0.max(y0);
            w > 0.0 && h > 0.0 && w * h >= 0.6 * area && (f.x1 - f.x0) * (f.y1 - f.y0) <= 4.0 * area
        })
        .map(|f| f.color)
        .filter(|c| !whiteish(*c))
}

/// A table whose text stands in columns: the lines it takes, its columns'
/// edges, its rows of cells (each the runs of its text) and its lines.
pub(super) struct TextTable {
    /// The first and one past the last line of the page's lines it takes.
    pub start: usize,
    pub end: usize,
    /// The column edges, left to right.
    pub xs: Vec<f32>,
    pub rows: Vec<TextRow>,
    /// The lines between rows: above row `i` at `i`, below the last at `rows.len()`.
    pub rules: Vec<Edge>,
    /// Where each of those lines is drawn, top-down.
    pub rule_ys: Vec<Option<f32>>,
    /// The padding between a column's edge and its text.
    pub pad: f32,
}

/// A row of a table of text: its first baseline and size, and each column's
/// text, left and right, and number of lines.
pub(super) struct TextRow {
    pub y: f32,
    pub size: f32,
    pub cells: Vec<(Runs, f32, f32, usize)>,
}

/// The pieces of a line's runs, split at its tabs.
fn split_runs(runs: &Runs) -> Vec<Runs> {
    let mut out: Vec<Runs> = vec![Vec::new()];
    for (t, l) in runs {
        let mut first = true;
        for part in t.split('\t') {
            if !first {
                out.push(Vec::new());
            }
            first = false;
            let part = part.trim_matches(' ');
            if !part.is_empty() {
                if let Some(last) = out.last_mut() {
                    super::layout::push_text(last, part, *l);
                }
            }
        }
    }
    out
}

/// The tables on one page whose text stands in columns, among its lines in
/// order. `rules` are the page's lines not used by a grid or an underline;
/// those that a table takes are marked in `used`.
/// A line whose narrower gaps stand where a table's columns start, as a row
/// of that table: its pieces are its cells, a tab between each.
fn as_row(line: &Line, starts: &[f32]) -> Option<Line> {
    if line.cells.len() < 2 || line.cells.len() > starts.len() + 1 {
        return None;
    }
    let lined_up = line.cells[1..]
        .iter()
        .all(|c| starts.iter().any(|s| (c.0 - s).abs() <= 2.0));
    if !lined_up {
        return None;
    }
    let parts = super::columns::split_at(
        &line.runs,
        &line.cells.iter().map(|c| c.3).collect::<Vec<_>>(),
    );
    let mut runs: Runs = Vec::new();
    for (k, part) in parts.iter().enumerate() {
        if k > 0 {
            let look = runs.last().map(|r| r.1).unwrap_or_default();
            super::layout::push_text(&mut runs, "	", look);
        }
        for (t, l) in part {
            super::layout::push_text(&mut runs, t, *l);
        }
    }
    Some(Line {
        runs,
        row: true,
        pieces: line.cells.iter().map(|c| (c.0, c.1, c.2)).collect(),
        ..line.clone()
    })
}

pub(super) fn text_tables(
    lines: &[Line],
    rules: &[Rule],
    used: &mut [bool],
    right: f32,
) -> Vec<TextTable> {
    let mut lines: Vec<std::borrow::Cow<'_, Line>> =
        lines.iter().map(std::borrow::Cow::Borrowed).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].pieces.len() < 2 || !lines[i].row {
            i += 1;
            continue;
        }
        // The rows that follow, while their pieces stand in the same columns.
        let mut members: Vec<usize> = vec![i];
        let mut k = i + 1;
        while k < lines.len() {
            let (a, b) = (&lines[*members.last().unwrap_or(&i)], &lines[k]);
            if b.page != a.page || b.y <= a.y || b.y - a.y > 3.0 * a.size.max(b.size) {
                break;
            }
            let starts: Vec<f32> = lines[i].pieces[1..].iter().map(|p| p.0).collect();
            if b.pieces.len() >= 2 && b.row {
                members.push(k);
            } else if (b.x0 - lines[i].x0).abs() <= 2.0 && as_row(b, &starts).is_some() {
                // A row whose cells stand closer than the table's other rows.
                if let Some(row) = as_row(b, &starts) {
                    lines[k] = std::borrow::Cow::Owned(row);
                }
                members.push(k);
            } else if b.pieces.len() == 1 && b.x0 > lines[i].x0 + 2.0 * b.size {
                // A cell's text that wraps: a line that starts in a column after the first.
                members.push(k);
            } else {
                break;
            }
            k += 1;
        }
        let rows_n = members
            .iter()
            .filter(|&&m| lines[m].pieces.len() >= 2)
            .count();
        // The columns: the pieces' spans, where they overlap one column.
        let mut spans: Vec<(f32, f32)> = members
            .iter()
            .flat_map(|&m| lines[m].pieces.iter().map(|p| (p.0, p.1)))
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut cols: Vec<(f32, f32)> = Vec::new();
        for (a, b) in spans {
            match cols.last_mut() {
                Some(c) if a <= c.1 + 1.0 => c.1 = c.1.max(b),
                _ => cols.push((a, b)),
            }
        }
        let col_of =
            |x0: f32, x1: f32| cols.iter().position(|c| x0 >= c.0 - 0.5 && x1 <= c.1 + 0.5);
        // Each row's pieces fall in distinct columns.
        let consistent = members.iter().all(|&m| {
            let mut seen: Vec<usize> = Vec::new();
            lines[m].pieces.iter().all(|p| match col_of(p.0, p.1) {
                Some(c) if !seen.contains(&c) => {
                    seen.push(c);
                    true
                }
                _ => false,
            })
        });
        // Columns of long text on most of a page are columns of text, not a table.
        let prose = cols.len() >= 2 && rows_n >= 6 && {
            let mut long = 0;
            for c in 0..cols.len() {
                let mut sizes: Vec<usize> = members
                    .iter()
                    .flat_map(|&m| lines[m].pieces.iter())
                    .filter(|p| col_of(p.0, p.1) == Some(c))
                    .map(|p| p.2)
                    .collect();
                sizes.sort_unstable();
                if sizes.get(sizes.len() / 2).is_some_and(|&n| n >= 25) {
                    long += 1;
                }
            }
            long >= 2
        };
        // Rows whose pieces share no column are lines beside each other,
        // such as a page's number over the head of a column, not a table.
        let shared = (0..cols.len()).any(|c| {
            members
                .iter()
                .filter(|&&m| lines[m].pieces.iter().any(|p| col_of(p.0, p.1) == Some(c)))
                .take(2)
                .count()
                >= 2
        });
        if rows_n < 2 || cols.len() < 2 || !consistent || prose || !shared {
            i += 1;
            continue;
        }
        let size = lines[i].size;
        // A table in a column of a page of columns reaches that column's right.
        let right = lines[i].frame.map_or(right, |f| f.1);
        let first_x = cols[0].0;
        let last_x = cols[cols.len() - 1].1;
        // The lines across the table: above it, between its rows, below it.
        let top = lines[i].y - 2.5 * size;
        let bottom = lines[*members.last().unwrap_or(&i)].y + 2.0 * size;
        let across: Vec<usize> = (0..rules.len())
            .filter(|&r| {
                let rule = &rules[r];
                !used[r]
                    && rule.horizontal()
                    && rule.y0 >= top
                    && rule.y1 <= bottom
                    && rule.x0 <= first_x + 2.0
                    && rule.x1 >= last_x - 2.0
            })
            .collect();
        let (left, right_edge) = match across.first() {
            Some(&r) => (rules[r].x0.min(first_x), rules[r].x1.max(last_x)),
            None => (first_x - 5.4, last_x.max(right) + 5.4),
        };
        // Cells are padded no more than half the narrowest gap between two
        // columns, so that text that reaches the next column still fits.
        let narrowest = cols
            .windows(2)
            .map(|w| w[1].0 - w[0].1)
            .fold(f32::MAX, f32::min);
        let pad = (first_x - left)
            .clamp(0.0, 12.0)
            .min((narrowest / 2.0).max(0.0));
        let mut xs = vec![left];
        for c in cols.iter().skip(1) {
            xs.push(c.0 - pad);
        }
        xs.push(right_edge.max(last_x + pad));
        // Rows, with the lines that wrap joined to their cell.
        let mut rows: Vec<TextRow> = Vec::new();
        for &m in &members {
            let line = &lines[m];
            let parts = split_runs(&line.runs);
            if line.pieces.len() >= 2 || rows.is_empty() {
                let mut cells: Vec<(Runs, f32, f32, usize)> =
                    cols.iter().map(|c| (Vec::new(), c.0, c.0, 0)).collect();
                for (p, runs) in line.pieces.iter().zip(parts) {
                    if let Some(c) = col_of(p.0, p.1) {
                        cells[c] = (runs, p.0, p.1, 1);
                    }
                }
                rows.push(TextRow {
                    y: line.y,
                    size: line.size,
                    cells,
                });
            } else if let (Some(c), Some(row)) =
                (col_of(line.pieces[0].0, line.pieces[0].1), rows.last_mut())
            {
                let slot = &mut row.cells[c];
                slot.2 = slot.2.max(line.pieces[0].1);
                slot.3 += 1;
                let cell = &mut slot.0;
                if !cell.is_empty() {
                    let l: Look = cell.last().map(|r| r.1).unwrap_or_default();
                    super::layout::push_text(cell, " ", l);
                }
                for (t, l) in parts.into_iter().flatten() {
                    super::layout::push_text(cell, &t, l);
                }
            }
        }
        // Each line across goes above the first row whose baseline is below it.
        let mut edges: Vec<Edge> = vec![None; rows.len() + 1];
        let mut rule_ys: Vec<Option<f32>> = vec![None; rows.len() + 1];
        for &r in &across {
            let y = (rules[r].y0 + rules[r].y1) / 2.0;
            let at = rows
                .iter()
                .position(|row| row.y - 0.8 * row.size > y)
                .unwrap_or(rows.len());
            edges[at] = Some((rules[r].width(), rules[r].color));
            rule_ys[at] = Some(y);
            used[r] = true;
        }
        out.push(TextTable {
            start: i,
            end: members.last().map_or(i + 1, |m| m + 1),
            xs,
            rows,
            rules: edges,
            rule_ys,
            pad,
        });
        i = members.last().map_or(i + 1, |m| m + 1);
    }
    out
}
