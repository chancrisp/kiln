//! Tables: placing cells on a grid, splitting a wide table into bands of
//! columns, a long one into pieces of rows, and writing each as a Typst table.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::ops::Range;

use super::markup::{table_size, Gen, Space, MAX_NEST};
use crate::limits::{MAX_PDF_CELLS, MAX_SHEET_COLUMNS, PDF_BAND_COLUMNS};
use crate::model::{Align, Cell, Table};
use crate::write::plain_blocks;

/// Rows in one Typst table. A longer table is written as several, one after
/// another, because Typst lays out a very long table far more slowly than the
/// same rows in pieces.
const CHUNK_ROWS: usize = 500;
/// The most characters of a column that set its width. A longer text wraps.
const MAX_COLUMN_CHARS: usize = 40;
/// The fewest characters that a column is wide enough for.
const MIN_COLUMN_CHARS: usize = 3;

/// Cells that spans may cover, in all, before the spans are dropped.
const SPAN_BUDGET: usize = 4 * MAX_PDF_CELLS as usize;

/// A cell on the grid.
struct Placed<'a> {
    row: usize,
    col: usize,
    col_span: usize,
    row_span: usize,
    cell: &'a Cell,
}

/// A table with each cell at its row and column.
struct Grid<'a> {
    rows: usize,
    cols: usize,
    head: usize,
    placed: Vec<Placed<'a>>,
}

/// Places the cells as a browser would: each row's cells go left to right
/// into the columns that no span from above covers. A span is cut to fit the
/// grid, the header and the cells beside it.
fn place(t: &Table) -> Grid<'_> {
    let rows = t.rows.len();
    let head = t.head_rows.min(rows);
    let mut covered: HashSet<(usize, usize)> = HashSet::new();
    let mut budget = SPAN_BUDGET;
    let mut placed = Vec::new();
    let mut cols = 0;
    for (row, cells) in t.rows.iter().enumerate() {
        let mut col = 0;
        for cell in cells {
            while covered.contains(&(row, col)) {
                col += 1;
            }
            let mut col_span = (cell.col_span.max(1) as usize).min(MAX_SHEET_COLUMNS);
            let rows_left = if row < head { head - row } else { rows - row };
            let mut row_span = (cell.row_span.max(1) as usize).min(rows_left);
            if col_span * row_span > 1 {
                let cost = col_span * row_span;
                if cost > budget {
                    col_span = 1;
                    row_span = 1;
                } else {
                    budget -= cost;
                }
            }
            if let Some(j) = (1..col_span).find(|j| covered.contains(&(row, col + j))) {
                col_span = j;
            }
            if let Some(k) =
                (1..row_span).find(|k| (0..col_span).any(|j| covered.contains(&(row + k, col + j))))
            {
                row_span = k;
            }
            for k in 0..row_span {
                for j in 0..col_span {
                    covered.insert((row + k, col + j));
                }
            }
            placed.push(Placed {
                row,
                col,
                col_span,
                row_span,
                cell,
            });
            col += col_span;
            cols = cols.max(col);
        }
    }
    Grid {
        rows,
        cols,
        head,
        placed,
    }
}

/// The source columns of each band: at most [`PDF_BAND_COLUMNS`], and every
/// band after the first starts with column 1.
fn bands(cols: usize) -> Vec<Vec<usize>> {
    if cols <= PDF_BAND_COLUMNS {
        return vec![(0..cols).collect()];
    }
    let mut out = vec![(0..PDF_BAND_COLUMNS).collect::<Vec<_>>()];
    let mut next = PDF_BAND_COLUMNS;
    while next < cols {
        let end = (next + PDF_BAND_COLUMNS - 1).min(cols);
        let mut band = vec![0];
        band.extend(next..end);
        out.push(band);
        next = end;
    }
    out
}

/// What one position of a band holds.
#[derive(Clone, Copy)]
enum Slot {
    /// Nothing: an empty cell is written.
    Hole,
    /// Covered by a cell that starts elsewhere.
    Covered,
    /// The start of the cell with this index in the band's list.
    Start(u32),
}

/// A cell as a band shows it.
struct Shown<'a> {
    col: usize,
    col_span: usize,
    row_span: usize,
    cell: &'a Cell,
}

/// The alignment of a column or a cell, in the three kinds that Typst takes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Start,
    Center,
    End,
}

impl Side {
    fn of(align: Align) -> Side {
        match align {
            Align::Left | Align::Justify => Side::Start,
            Align::Center => Side::Center,
            Align::Right => Side::End,
        }
    }

    /// The side as one cell names it. A cell's own `align` must be a real
    /// side: `auto` would hand the cell back to its column.
    fn of_cell(self) -> &'static str {
        match self {
            Side::Start => "start",
            other => other.typst(),
        }
    }

    /// The side as the table's per-column list names it, where `auto` means
    /// the text's own start.
    fn typst(self) -> &'static str {
        match self {
            Side::Start => "auto",
            Side::Center => "center",
            Side::End => "right",
        }
    }
}

/// What the rows of one band are written from.
struct Layout<'a, 'b> {
    slots: &'a [Slot],
    shown: &'a [Shown<'b>],
    width: usize,
    sides: &'a [Side],
    space: Space,
}

impl Gen<'_> {
    /// Writes a table, as one run of Typst tables for each band of columns.
    pub(super) fn table(&mut self, t: &Table, space: Space, out: &mut String) {
        if space.depth >= MAX_NEST {
            // See MAX_NEST: the cells are written one after another.
            for cell in t.rows.iter().flatten() {
                self.blocks(&cell.blocks, space, out);
            }
            return;
        }
        let grid = place(t);
        if grid.rows == 0 || grid.cols == 0 {
            return;
        }
        // The grid, not the rows' own cells, decides how many cells Typst
        // lays out: spans can make it wider than its widest row.
        self.laid = self
            .laid
            .saturating_add((grid.rows as u64).saturating_mul(grid.cols as u64));
        if self.laid > MAX_PDF_CELLS {
            self.too_large = true;
            return;
        }
        if !t.caption.is_empty() {
            let caption = self.inlines(&t.caption, space);
            if !caption.is_empty() {
                let _ = write!(out, "#align(center)[#emph[{caption}]]\n\n");
            }
        }
        let widths = (t.widths.len() == grid.cols
            && t.widths.iter().all(|w| w.is_finite() && *w > 0.0))
        .then_some(&t.widths);
        let all = bands(grid.cols);
        for (n, band) in all.iter().enumerate() {
            if n > 0 {
                out.push_str("#v(1em)\n");
            }
            let widths = if all.len() == 1 { widths } else { None };
            self.band(&grid, band, widths.map(Vec::as_slice), space, out);
        }
        out.push('\n');
    }

    fn band(
        &mut self,
        grid: &Grid<'_>,
        band: &[usize],
        widths: Option<&[f32]>,
        space: Space,
        out: &mut String,
    ) {
        let width = band.len();
        let mut index = vec![usize::MAX; grid.cols];
        for (j, &c) in band.iter().enumerate() {
            index[c] = j;
        }
        // Each cell that touches the band, cut to the band. A cell that
        // covers columns of the band that are not next to one another keeps
        // only the first run of them.
        let mut shown: Vec<Shown<'_>> = Vec::new();
        let mut slots = vec![Slot::Hole; grid.rows * width];
        for p in &grid.placed {
            let first =
                (p.col..p.col + p.col_span).find(|c| *c < grid.cols && index[*c] != usize::MAX);
            let Some(first) = first else {
                continue;
            };
            let j0 = index[first];
            let mut run = 1;
            while first + run < p.col + p.col_span
                && first + run < grid.cols
                && index[first + run] == j0 + run
            {
                run += 1;
            }
            let id = shown.len() as u32;
            shown.push(Shown {
                col: j0,
                col_span: run,
                row_span: p.row_span,
                cell: p.cell,
            });
            for k in 0..p.row_span {
                for j in 0..run {
                    let at = (p.row + k) * width + j0 + j;
                    slots[at] = if k == 0 && j == 0 {
                        Slot::Start(id)
                    } else {
                        Slot::Covered
                    };
                }
            }
        }

        // The width of each column comes from its longest text, and its side
        // from the side that most of its cells sit on. Both are worked out
        // here, so Typst never has to measure the cells to fit the columns.
        let size = table_size(width);
        let small = size < 10.99;
        let inset_pt = if small { 3.0 } else { 5.0 };
        let mut chars = vec![MIN_COLUMN_CHARS; width];
        let mut votes = vec![[0usize; 3]; width];
        for s in shown.iter().filter(|s| s.col_span == 1) {
            let n = plain_blocks(&s.cell.blocks).chars().count();
            chars[s.col] = chars[s.col].max(n.min(MAX_COLUMN_CHARS));
            votes[s.col][Side::of(s.cell.align) as usize] += 1;
        }
        let sides: Vec<Side> = votes
            .iter()
            .map(|v| {
                let best = (0..3)
                    .max_by_key(|&i| (v[i], usize::from(i == 0)))
                    .unwrap_or(0);
                [Side::Start, Side::Center, Side::End][best]
            })
            .collect();
        let columns = match widths {
            Some(w) => {
                let total: f32 = w.iter().sum();
                w.iter()
                    .map(|v| format!("{:.4}fr", v / total))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
            None => {
                let mut pts: Vec<f32> = chars
                    .iter()
                    .map(|&n| n as f32 * size * 0.52 + 2.0 * inset_pt)
                    .collect();
                let total: f32 = pts.iter().sum();
                if total > space.width {
                    let scale = space.width / total;
                    pts.iter_mut().for_each(|p| *p *= scale);
                }
                pts.iter()
                    .map(|p| format!("{p:.1}pt"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        };
        let aligns = sides
            .iter()
            .map(|s| s.typst())
            .collect::<Vec<_>>()
            .join(", ");
        let layout = Layout {
            slots: &slots,
            shown: &shown,
            width,
            sides: &sides,
            space: Space {
                width: (space.width / width as f32).max(24.0),
                depth: space.depth + 1,
                ..space
            },
        };

        // The body is written in pieces of about CHUNK_ROWS rows, each its
        // own table with the same columns and the header again. A piece must
        // not cut a row span in two, so it runs on to the first row where no
        // span from above is still open.
        let mut open = vec![0i64; grid.rows + 2];
        for p in grid.placed.iter().filter(|p| p.row_span > 1) {
            open[p.row + 1] += 1;
            open[p.row + p.row_span] -= 1;
        }
        let mut running = 0;
        let spanned: Vec<bool> = open
            .iter()
            .map(|d| {
                running += d;
                running > 0
            })
            .collect();
        let mut pieces = Vec::new();
        let mut start = grid.head;
        while start < grid.rows {
            let mut end = (start + CHUNK_ROWS).min(grid.rows);
            while end < grid.rows && spanned[end] {
                end += 1;
            }
            pieces.push((start, end));
            start = end;
        }
        if pieces.is_empty() {
            pieces.push((grid.head, grid.head));
        }

        if small {
            let _ = writeln!(out, "#[#set text(size: {size:.1}pt)");
        }
        for (from, to) in pieces {
            let _ = writeln!(
                out,
                "#table(columns: ({columns},), align: ({aligns},), inset: {inset_pt}pt,"
            );
            if grid.head > 0 {
                out.push_str("table.header(repeat: true,\n");
                self.rows(&layout, 0..grid.head, out);
                out.push_str("),\n");
            }
            self.rows(&layout, from..to, out);
            out.push_str(")\n");
        }
        if small {
            out.push_str("]\n");
        }
    }

    fn rows(&mut self, l: &Layout<'_, '_>, rows: Range<usize>, out: &mut String) {
        for row in rows {
            for j in 0..l.width {
                match l.slots[row * l.width + j] {
                    Slot::Covered => {}
                    Slot::Hole => out.push_str("[],\n"),
                    Slot::Start(id) => {
                        let s = &l.shown[id as usize];
                        self.cell(s, l.sides[j], l.space, out);
                    }
                }
            }
        }
    }

    /// Writes one cell. It is a bare `[..]` unless it spans or sits on a
    /// different side from its column.
    fn cell(&mut self, s: &Shown<'_>, column: Side, space: Space, out: &mut String) {
        let mut body = String::new();
        self.blocks(&s.cell.blocks, space, &mut body);
        let mut args = Vec::new();
        if s.col_span > 1 {
            args.push(format!("colspan: {}", s.col_span));
        }
        if s.row_span > 1 {
            args.push(format!("rowspan: {}", s.row_span));
        }
        let side = Side::of(s.cell.align);
        if side != column {
            args.push(format!("align: {}", side.of_cell()));
        }
        let body = body.trim_end();
        if args.is_empty() {
            let _ = writeln!(out, "[{body}],");
        } else {
            let _ = writeln!(out, "table.cell({})[{body}],", args.join(", "));
        }
    }
}
