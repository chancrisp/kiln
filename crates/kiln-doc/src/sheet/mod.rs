//! Spreadsheet readers and writers: XLSX, ODS and CSV, and legacy XLS for
//! reading, and the conversion of a workbook into a document of tables.

#[cfg(test)]
mod caps_tests;
pub mod csv;
pub mod ods;
mod ods_write;
pub mod table;
pub mod xls;
pub mod xlsx;

use quick_xml::events::{BytesRef, BytesStart, Event};

use crate::book::Workbook;
use crate::error::{Error, Result};
use crate::limits::{MAX_SHEET_CELLS, MAX_SHEET_TEXT_BYTES};

/// How many cells, or other items, pass between two polls of `cancel`.
const POLL_EVERY: u64 = 4_096;

/// The first bytes of an OLE compound file, which holds an encrypted
/// Office Open XML package and every legacy XLS file.
pub(crate) const OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// Counts the cells that are read, refuses the file past
/// [`MAX_SHEET_CELLS`], and polls `cancel` every 4,096 cells or events.
pub(crate) struct Meter<'a> {
    cells: u64,
    ticks: u64,
    text: u64,
    max_cells: u64,
    max_text: u64,
    cancel: &'a dyn Fn() -> bool,
}

impl<'a> Meter<'a> {
    pub(crate) fn new(cancel: &'a dyn Fn() -> bool) -> Meter<'a> {
        Meter::with_caps(cancel, MAX_SHEET_CELLS, MAX_SHEET_TEXT_BYTES)
    }

    /// A meter with its own caps, for tests that cannot afford the real ones.
    pub(crate) fn with_caps(
        cancel: &'a dyn Fn() -> bool,
        max_cells: u64,
        max_text: u64,
    ) -> Meter<'a> {
        Meter {
            cells: 0,
            ticks: 0,
            text: 0,
            max_cells,
            max_text,
            cancel,
        }
    }

    /// The cell cap.
    pub(crate) fn max_cells(&self) -> u64 {
        self.max_cells
    }

    /// Charges `n` bytes of text that are about to be stored or cloned.
    pub(crate) fn add_text(&mut self, n: u64) -> Result<()> {
        self.text = self.text.saturating_add(n);
        if self.text > self.max_text {
            return Err(Error::TooLarge("the sheets hold too much text"));
        }
        Ok(())
    }

    /// Counts `n` more cells that are about to be stored.
    pub(crate) fn add(&mut self, n: u64) -> Result<()> {
        let before = self.cells;
        self.cells = self.cells.saturating_add(n);
        if self.cells > self.max_cells {
            return Err(Error::TooLarge("the sheet holds too many cells"));
        }
        if before / POLL_EVERY != self.cells / POLL_EVERY {
            self.poll()?;
        }
        Ok(())
    }

    /// Counts one more item that costs no cells.
    pub(crate) fn tick(&mut self) -> Result<()> {
        self.ticks += 1;
        if self.ticks % POLL_EVERY == 0 {
            self.poll()?;
        }
        Ok(())
    }

    pub(crate) fn poll(&self) -> Result<()> {
        if (self.cancel)() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Reads a workbook from the bytes of a file of the type `ext`: `xlsx`,
/// `ods`, `csv` or `xls`.
pub fn read(bytes: &[u8], ext: &str, cancel: &dyn Fn() -> bool) -> Result<Workbook> {
    match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "xlsx" | "xlsm" => xlsx::read(bytes, cancel),
        "ods" => ods::read(bytes, cancel),
        "csv" => csv::read(bytes, cancel),
        "xls" => xls::read(bytes, cancel),
        other => Err(Error::Unsupported(format!("reading .{other} workbooks"))),
    }
}

/// Writes a workbook as one file of the type `ext`, which is `xlsx` or `ods`.
/// CSV takes one file per sheet and is written by [`csv::write`].
pub fn write(book: &Workbook, ext: &str) -> Result<Vec<u8>> {
    match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "xlsx" => xlsx::write(book),
        "ods" => Ok(ods::write(book)),
        other => Err(Error::Unsupported(format!("writing .{other} workbooks"))),
    }
}

/// The sheet names that a writer uses: no character that Excel forbids, at
/// most 31 characters, no apostrophe at either end, never empty, and no two
/// names equal when case is ignored.
pub(crate) fn sheet_names(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out = Vec::new();
    for raw in names {
        let cleaned: String = raw
            .chars()
            .filter(|c| !matches!(c, '[' | ']' | ':' | '*' | '?' | '/' | '\\') && !c.is_control())
            .collect();
        let mut base: String = cleaned.trim_matches('\'').chars().take(31).collect();
        if base.trim().is_empty() {
            base = format!("Sheet{}", out.len() + 1);
        }
        let mut name = base.clone();
        let mut n = 2;
        while !used.insert(name.to_lowercase()) {
            let suffix = format!(" ({n})");
            let keep = 31 - suffix.chars().count();
            name = format!("{}{suffix}", base.chars().take(keep).collect::<String>());
            n += 1;
        }
        out.push(name);
    }
    out
}

// ---- helpers for the streaming XML readers ------------------------------------

pub(crate) fn damaged(e: impl std::fmt::Display) -> Error {
    Error::Damaged(e.to_string())
}

/// The value of attribute `name` of `e`, unescaped. A `name` without a colon
/// matches the local part of a prefixed attribute too.
pub(crate) fn attr(e: &BytesStart<'_>, name: &str) -> Option<String> {
    for a in e.attributes().with_checks(false).flatten() {
        let key = a.key;
        let hit =
            key.as_ref() == name || (!name.contains(':') && key.local_name().as_ref() == name);
        if hit {
            return a
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .ok()
                .map(|v| v.into_owned());
        }
    }
    None
}

/// Appends the text of a text, CDATA or entity-reference event to `out`.
/// It returns false for any other event.
pub(crate) fn push_text(event: &Event<'_>, out: &mut String) -> bool {
    match event {
        Event::Text(t) => {
            out.push_str(t);
        }
        Event::CData(c) => {
            out.push_str(c);
        }
        Event::GeneralRef(r) => push_ref(r, out),
        _ => return false,
    }
    true
}

fn push_ref(r: &BytesRef<'_>, out: &mut String) {
    if let Ok(Some(c)) = r.resolve_char_ref() {
        out.push(c);
        return;
    }
    match r.as_ref() {
        "amp" => out.push('&'),
        "lt" => out.push('<'),
        "gt" => out.push('>'),
        "quot" => out.push('"'),
        "apos" => out.push('\''),
        _ => {}
    }
}

/// The error for a document type declaration, which sheets never carry.
pub(crate) fn doctype_refused() -> Error {
    Error::Damaged("the XML holds a document type declaration".into())
}

/// Removes empty cells from the end of every row, and empty rows from the end
/// of the sheet, and unset widths from the end of the width list.
pub(crate) fn trim(rows: &mut Vec<Vec<crate::book::Cell>>, widths: &mut Vec<Option<f32>>) {
    for row in rows.iter_mut() {
        while row
            .last()
            .is_some_and(|c| c.value == crate::book::Value::Empty)
        {
            row.pop();
        }
    }
    while rows.last().is_some_and(Vec::is_empty) {
        rows.pop();
    }
    while widths.last().is_some_and(Option::is_none) {
        widths.pop();
    }
}
