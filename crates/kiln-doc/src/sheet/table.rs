//! A workbook as a document of tables, for HTML and PDF.

use crate::book::{Cell as SheetCell, Value, Workbook};
use crate::error::{Error, Result};
use crate::limits::MAX_TABLE_CELLS;
use crate::model::{Align, Block, Cell, Document, Inline, Style, Table};

/// Turns a workbook into a document: for each sheet a level-2 heading with
/// the sheet's name and one table. The first row is the table's header row
/// (`head_rows` is 1), every row is as wide as the sheet's widest, numbers are
/// right-aligned, and a page break separates one sheet from the next. A sheet
/// with no cells is a heading only.
///
/// The width of a sheet is the table's column count, which
/// [`column_count`] reads back, so that the PDF writer can decide on landscape
/// pages and on bands of columns. Every cell is laid out, so a caller should
/// first compare [`Workbook::cell_count`] with its own cap. A workbook whose
/// padded tables would hold more than [`MAX_TABLE_CELLS`] cells is `TooLarge`.
pub fn to_document(book: &Workbook) -> Result<Document> {
    // Short rows are padded to the widest, so the table holds rows times
    // width cells, which can be far more than the sheet's own cells.
    let padded = book.sheets.iter().fold(0u64, |total, sheet| {
        let width = sheet.rows.iter().map(Vec::len).max().unwrap_or(0) as u64;
        total.saturating_add(width.saturating_mul(sheet.rows.len() as u64))
    });
    if padded > MAX_TABLE_CELLS as u64 {
        return Err(Error::TooLarge(
            "the sheets are too large to lay out as tables",
        ));
    }
    let mut doc = Document::default();
    for (n, sheet) in book.sheets.iter().enumerate() {
        if n > 0 {
            doc.blocks.push(Block::PageBreak);
        }
        let name = if sheet.name.is_empty() {
            format!("Sheet {}", n + 1)
        } else {
            sheet.name.clone()
        };
        doc.blocks.push(Block::Heading {
            level: 2,
            content: vec![plain(name)],
            id: None,
        });
        let width = sheet.rows.iter().map(Vec::len).max().unwrap_or(0);
        if width == 0 {
            continue;
        }
        let rows = sheet
            .rows
            .iter()
            .map(|row| {
                (0..width)
                    .map(|c| row.get(c).map_or_else(Cell::default, cell_of))
                    .collect()
            })
            .collect();
        doc.blocks.push(Block::Table(Table {
            look: None,
            caption: Vec::new(),
            head_rows: 1,
            rows,
            widths: Vec::new(),
        }));
    }
    Ok(doc)
}

fn plain(text: String) -> Inline {
    Inline::Text {
        text,
        style: Style::empty(),
    }
}

fn cell_of(cell: &SheetCell) -> Cell {
    let shown = cell.shown();
    if shown.is_empty() {
        return Cell::default();
    }
    let align = if matches!(cell.value, Value::Number(_)) {
        Align::Right
    } else {
        Align::Left
    };
    Cell {
        blocks: vec![Block::Paragraph {
            content: vec![plain(shown)],
            align: Align::Left,
        }],
        align,
        ..Default::default()
    }
}

/// The number of columns of a table: the widest row, counting spans.
pub fn column_count(table: &Table) -> usize {
    table
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|c| c.col_span.max(1) as usize)
                .sum::<usize>()
        })
        .max()
        .unwrap_or(0)
}
