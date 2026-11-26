//! Tables: rows from `\trowd` to `\row`, with merges and header rows.

use std::collections::HashMap;
use std::mem::take;

use super::Rtf;
use crate::error::Result;
use crate::model::{Align, Block, Cell, Inline, Table};
use crate::read::flow::Flow;

/// Where a cell sits in a merge.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Merge {
    #[default]
    No,
    First,
    Cont,
}

/// One cell of a row definition.
#[derive(Debug, Default, Clone, Copy)]
struct CellDef {
    across: Merge,
    down: Merge,
}

/// A row being read.
#[derive(Default)]
pub(super) struct RowAcc {
    defs: Vec<CellDef>,
    /// The right edge of each defined cell, in twips.
    bounds: Vec<i32>,
    /// The merge flags that the next `\cellx` takes.
    pending: CellDef,
    left: i32,
    header: bool,
    cells: Vec<(Vec<Block>, Align)>,
    /// How many of this row's cells the cell cap has counted.
    counted: usize,
    /// The paragraphs of the cell being read.
    pub(super) cell: Flow,
}

/// A table being read.
#[derive(Default)]
pub(super) struct TableAcc {
    rows: Vec<Vec<Cell>>,
    /// Each row's left edge and cell edges.
    grids: Vec<(i32, Vec<i32>)>,
    head_rows: usize,
    head_open: bool,
    /// For each grid column where a cell merges down: its row, its index in
    /// that row, and the last row that continued it.
    merges: HashMap<usize, (usize, usize, usize)>,
}

/// A container of blocks: the body or a note.
#[derive(Default)]
pub(super) struct Ctx {
    pub(super) flow: Flow,
    /// The paragraph being read.
    pub(super) inlines: Vec<Inline>,
    pub(super) table: Option<TableAcc>,
    pub(super) row: Option<RowAcc>,
}

/// A cell that is horizontally merged, before it becomes a model cell.
struct Unit {
    blocks: Vec<Block>,
    align: Align,
    span: u32,
    down: Merge,
}

impl Rtf<'_> {
    /// Opens a row if none is open.
    pub(super) fn ensure_row(&mut self) {
        let ctx = self.ctx();
        if ctx.row.is_none() {
            ctx.row = Some(RowAcc::default());
        }
    }

    /// The words of a row definition.
    pub(super) fn row_word(&mut self, name: &str, p: Option<i32>) -> Result<()> {
        self.ensure_row();
        let Some(row) = self.ctx().row.as_mut() else {
            return Ok(());
        };
        match name {
            "trowd" => {
                row.defs.clear();
                row.bounds.clear();
                row.pending = CellDef::default();
                row.left = 0;
            }
            "trhdr" => row.header = true,
            "trleft" => row.left = p.unwrap_or(0),
            "clmgf" => row.pending.across = Merge::First,
            "clmrg" => row.pending.across = Merge::Cont,
            "clvmgf" => row.pending.down = Merge::First,
            "clvmrg" => row.pending.down = Merge::Cont,
            "cellx" => {
                let def = take(&mut row.pending);
                row.defs.push(def);
                row.bounds.push(p.unwrap_or(0));
                // A defined cell counts even if no `\cell` ever fills it.
                let n = row.defs.len();
                return self.count_cells_to(n);
            }
            _ => {}
        }
        Ok(())
    }

    /// Counts the open row's cells against the cap, up to `n` of them.
    fn count_cells_to(&mut self, n: usize) -> Result<()> {
        loop {
            let Some(row) = self.ctx().row.as_mut() else {
                return Ok(());
            };
            if row.counted >= n {
                return Ok(());
            }
            row.counted += 1;
            self.count_cell()?;
        }
    }

    /// `\cell`: the paragraph ends and the cell is done.
    pub(super) fn end_cell(&mut self) -> Result<()> {
        self.end_open(true)?;
        let n = self.ctx().row.as_ref().map_or(0, |r| r.cells.len() + 1);
        self.count_cells_to(n)?;
        let Some(row) = self.ctx().row.as_mut() else {
            return Ok(());
        };
        let mut blocks = take(&mut row.cell).finish();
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
        row.cells.push((blocks, align));
        Ok(())
    }

    /// `\row`: a paragraph or cell that is still open ends, and the row goes
    /// into the table.
    pub(super) fn end_row(&mut self) -> Result<()> {
        self.flush_run();
        let ctx = self.ctx();
        let open = !ctx.inlines.is_empty()
            || ctx.row.as_ref().is_some_and(|r| {
                !(r.cell.blocks.is_empty() && r.cell.lists.is_empty() && r.cell.caption.is_none())
            });
        if open {
            self.end_cell()?;
        }
        self.gs_mut().intbl = false;
        if let Some(row) = self.ctx().row.take() {
            self.finish_row(row)?;
        }
        Ok(())
    }

    fn finish_row(&mut self, row: RowAcc) -> Result<()> {
        if row.defs.is_empty() && row.cells.is_empty() {
            return Ok(());
        }
        // Cells that were defined and never filled are cells too.
        let n = row.defs.len().max(row.cells.len());
        let missing = n.saturating_sub(row.counted);
        for _ in 0..missing {
            self.count_cell()?;
        }
        let table = self.ctx().table.get_or_insert_with(|| TableAcc {
            head_open: true,
            ..TableAcc::default()
        });
        let ridx = table.rows.len();
        let n = row.defs.len().max(row.cells.len());
        let mut cells = row.cells.into_iter();
        let mut units: Vec<Unit> = Vec::new();
        for i in 0..n {
            let def = row.defs.get(i).copied().unwrap_or_default();
            let (blocks, align) = cells.next().unwrap_or_default();
            if def.across == Merge::Cont {
                if let Some(last) = units.last_mut() {
                    last.span += 1;
                    last.blocks.extend(blocks);
                    continue;
                }
            }
            units.push(Unit {
                blocks,
                align,
                span: 1,
                down: def.down,
            });
        }
        let mut out: Vec<Cell> = Vec::new();
        let mut col = 0usize;
        for unit in units {
            let span = unit.span.min(63) as usize;
            if unit.down == Merge::Cont {
                if let Some(entry) = table.merges.get_mut(&col) {
                    let (r, i, _) = *entry;
                    entry.2 = ridx;
                    if let Some(cell) = table.rows.get_mut(r).and_then(|row| row.get_mut(i)) {
                        cell.row_span += 1;
                        col += span;
                        continue;
                    }
                }
            }
            out.push(Cell {
                blocks: unit.blocks,
                col_span: unit.span.min(63),
                row_span: 1,
                align: unit.align,
            });
            if unit.down == Merge::First {
                table.merges.insert(col, (ridx, out.len() - 1, ridx));
            } else {
                table.merges.remove(&col);
            }
            col += span;
        }
        table.merges.retain(|_, (_, _, last)| *last == ridx);
        if row.header && table.head_open && table.head_rows == ridx {
            table.head_rows += 1;
        } else {
            table.head_open = false;
        }
        table.grids.push((row.left, row.bounds));
        table.rows.push(out);
        Ok(())
    }

    /// Ends the table that is open, if there is one.
    pub(super) fn close_table(&mut self) -> Result<()> {
        if self.ctx().row.is_some() {
            self.end_row()?;
        }
        let Some(table) = self.ctx().table.take() else {
            return Ok(());
        };
        if table.rows.is_empty() {
            return Ok(());
        }
        self.count_block()?;
        let widths = table.widths();
        let model = Table {
            look: None,
            caption: Vec::new(),
            head_rows: table.head_rows,
            rows: table.rows,
            widths,
        };
        self.ctx().flow.push_table(model);
        Ok(())
    }
}

impl TableAcc {
    /// The column widths as fractions, when the rows share one grid and the
    /// columns are not all the same width.
    fn widths(&self) -> Vec<f32> {
        let mut edges: Vec<i32> = Vec::new();
        for (left, bounds) in &self.grids {
            edges.push(*left);
            edges.extend(bounds);
        }
        edges.sort_unstable();
        edges.dedup();
        let widths: Vec<i64> = edges
            .windows(2)
            .map(|w| i64::from(w[1]) - i64::from(w[0]))
            .collect();
        let widest = self.grids.iter().map(|(_, b)| b.len()).max().unwrap_or(0);
        if widths.len() < 2 || widths.len() != widest || widths.iter().any(|w| *w <= 0) {
            return Vec::new();
        }
        if widths.iter().all(|w| (*w - widths[0]).abs() <= 4) {
            return Vec::new();
        }
        let total: i64 = widths.iter().sum();
        widths.iter().map(|w| *w as f32 / total as f32).collect()
    }
}
